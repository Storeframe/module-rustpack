//! What one deployed JS file is, read with a real parser and its tokens: one top-level `define(...)`
//! (after directives such as `'use strict'`), a UMD wrapper or helper declarations around exactly one
//! `define`, or anything else; its dependencies, `defaults` child components and template names.

use oxc_allocator::Allocator;
use oxc_ast::ast::{Argument, ArrayExpressionElement, ArrowFunctionBody, BindingPattern, CallExpression, Expression, ObjectPropertyKind, Statement, UnaryOperator};
use oxc_parser::config::TokensParserConfig;
use oxc_parser::{Kind, Parser, Token};
use oxc_span::{GetSpan, SourceType};

/// The file's shape for bundling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shape {
    /// One anonymous top-level `define(`; the id goes in at byte `insert_at` (after the `(`).
    Anonymous { insert_at: usize, strict: bool },
    /// One top-level `define('<name>', ...)`: the file names its own module.
    Named(String),
    /// Exactly one `define(...)`, run when the file runs, inside a UMD wrapper (`helpers` false) or
    /// after top-level helper declarations (`helpers` true; the file is wrapped so they stay in its
    /// scope). `insert_at`: where the id goes; `None` when the file names itself (`name`).
    Wrapped { helpers: bool, insert_at: Option<usize>, name: Option<String>, strict: bool },
    /// Anything else: several defines, other top-level code, non-AMD.
    Other,
    /// The parser rejected the file.
    Unparsable,
}

/// Dependencies and shape of one file.
#[derive(Debug, Clone)]
pub struct JsInfo {
    pub shape: Shape,
    /// Raw dependency names (not normalized) from `define` arrays, `CommonJS` sugar and top-level
    /// `require([...])` calls.
    pub deps: Vec<String>,
    /// The file starts with a `'use strict'` directive.
    pub strict: bool,
    /// `component: '…'` values (child components named in JS `defaults`), as written.
    pub children: Vec<String>,
    /// String literals that may name a template (`text!` resources), as written.
    pub strings: Vec<String>,
}

fn is_ident(e: &Expression<'_>, name: &str) -> bool {
    matches!(e.without_parentheses(), Expression::Identifier(i) if i.name.as_str() == name)
}

fn array_strings(e: &Expression<'_>, out: &mut Vec<String>) {
    if let Expression::ArrayExpression(a) = e.without_parentheses() {
        for el in &a.elements {
            if let ArrayExpressionElement::StringLiteral(s) = el
                && let Some(v) = s.value.as_str()
            {
                out.push(v.to_string());
            }
        }
    }
}

/// `RequireJS`'s `CommonJS` sugar: `require('x')` calls in the factory source (comments removed),
/// used only when `define` has no dependency array and the factory takes parameters.
pub fn cjs_requires(factory_src: &str) -> Vec<String> {
    let src = strip_comments(factory_src);
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(p) = src[i..].find("require") {
        let at = i + p;
        i = at + 7;
        if at > 0 && (b[at - 1] == b'.' || b[at - 1].is_ascii_alphanumeric() || b[at - 1] == b'_' || b[at - 1] == b'$') {
            continue;
        }
        let rest = src[i..].trim_start();
        let Some(rest) = rest.strip_prefix('(') else { continue };
        let rest = rest.trim_start();
        let Some(q) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') else { continue };
        let body = &rest[1..];
        if let Some(end) = body.find(q) {
            let name = &body[..end];
            if !name.is_empty() && !name.contains(char::is_whitespace) {
                let close = body[end + 1..].trim_start();
                if close.starts_with(')') {
                    out.push(name.to_string());
                }
            }
        }
    }
    out
}

fn strip_comments(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < b.len() {
        let c = b[i];
        if let Some(q) = quote {
            if c == b'\\' && i + 1 < b.len() {
                // the backslash and the whole character after it, which may be several bytes long
                let end = i + 1 + s[i + 1..].chars().next().map_or(1, char::len_utf8);
                out.push_str(&s[i..end]);
                i = end;
                continue;
            }
            if c == q {
                quote = None;
            }
        } else if c == b'"' || c == b'\'' || c == b'`' {
            quote = Some(c);
        } else if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i += 2;
            continue;
        }
        let ch_len = s[i..].chars().next().map_or(1, char::len_utf8);
        out.push_str(&s[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// Dependencies of one `define(...)` call.
fn define_deps(c: &CallExpression<'_>, src: &str, out: &mut Vec<String>) {
    let args: Vec<&Expression<'_>> = c.arguments.iter().filter_map(Argument::as_expression).collect();
    let rest = match args.first() {
        Some(Expression::StringLiteral(_)) => &args[1..],
        _ => &args[..],
    };
    let mut has_array = false;
    for a in rest {
        if matches!(a.without_parentheses(), Expression::ArrayExpression(_)) {
            array_strings(a, out);
            has_array = true;
            break;
        }
    }
    if !has_array && let Some(f) = rest.last() {
        let (params, span) = match f.without_parentheses() {
            Expression::FunctionExpression(f) => (f.params.items.len(), f.span),
            Expression::ArrowFunctionExpression(f) => (f.params.items.len(), f.span),
            _ => (0, f.span()),
        };
        if params > 0 {
            out.extend(cjs_requires(&src[span.start as usize..span.end as usize]));
        }
    }
}

/// Finds `define(...)` calls in top-level code and in the wrapper functions of UMD/IIFE code
/// (`depth` limits how far into wrapper bodies it looks; factory arguments are not entered).
fn find_defines<'a, 'b>(stmts: &'b [Statement<'a>], depth: u8, found: &mut Vec<&'b CallExpression<'a>>, top_requires: &mut Vec<String>) {
    for s in stmts {
        match s {
            Statement::ExpressionStatement(es) => expr_defines(&es.expression, depth, found, top_requires),
            Statement::IfStatement(i) => {
                expr_defines(&i.test, depth, found, top_requires);
                find_defines(std::slice::from_ref(&i.consequent), depth, found, top_requires);
                if let Some(a) = &i.alternate {
                    find_defines(std::slice::from_ref(a), depth, found, top_requires);
                }
            }
            Statement::BlockStatement(b) => find_defines(&b.body, depth, found, top_requires),
            Statement::ReturnStatement(r) => {
                if let Some(a) = &r.argument {
                    expr_defines(a, depth, found, top_requires);
                }
            }
            _ => {}
        }
    }
}

fn expr_defines<'a, 'b>(e: &'b Expression<'a>, depth: u8, found: &mut Vec<&'b CallExpression<'a>>, top_requires: &mut Vec<String>) {
    match e.without_parentheses() {
        Expression::CallExpression(c) => {
            if is_ident(&c.callee, "define") {
                found.push(c);
                return;
            }
            if depth == 0 && (is_ident(&c.callee, "require") || is_ident(&c.callee, "requirejs")) {
                if let Some(a) = c.arguments.first().and_then(Argument::as_expression) {
                    array_strings(a, top_requires);
                }
                return;
            }
            if depth < 2 {
                match c.callee.without_parentheses() {
                    Expression::FunctionExpression(f) => {
                        if let Some(b) = &f.body {
                            find_defines(&b.statements, depth + 1, found, top_requires);
                        }
                    }
                    Expression::ArrowFunctionExpression(f) => {
                        if let ArrowFunctionBody::FunctionBody(b) = &f.body {
                            find_defines(&b.statements, depth + 1, found, top_requires);
                        }
                    }
                    _ => {}
                }
            }
        }
        Expression::UnaryExpression(u) => expr_defines(&u.argument, depth, found, top_requires),
        Expression::LogicalExpression(l) => {
            expr_defines(&l.left, depth, found, top_requires);
            expr_defines(&l.right, depth, found, top_requires);
        }
        Expression::ConditionalExpression(c) => {
            expr_defines(&c.consequent, depth, found, top_requires);
            expr_defines(&c.alternate, depth, found, top_requires);
        }
        Expression::SequenceExpression(s) => {
            for x in &s.expressions {
                expr_defines(x, depth, found, top_requires);
            }
        }
        Expression::AssignmentExpression(a) => expr_defines(&a.right, depth, found, top_requires),
        _ => {}
    }
}

/// One global `define(` call found in the token stream: the callee's start and the byte after `(`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DefineTok {
    callee: u32,
    after_paren: usize,
}

/// What the token stream shows, beyond the AST.
#[derive(Debug, Default)]
struct Tokens {
    /// Calls of the global `define` (not `x.define(`, not a method named `define`).
    defines: Vec<DefineTok>,
    /// The file declares a `define` of its own (function, variable, class or method).
    own_define: bool,
    /// `component: '<string>'` values.
    children: Vec<String>,
    /// String literals that can name a template (path-like, no escapes).
    strings: Vec<String>,
}

fn template_like(s: &str) -> bool {
    s.len() <= 200
        && s.contains('/')
        && !s.contains("..")
        && !s.ends_with(".js")
        && s.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b'-'))
}

fn scan_tokens(src: &str, toks: &[Token]) -> Tokens {
    let mut t = Tokens::default();
    let text = |k: &Token| &src[k.start() as usize..k.end() as usize];
    let str_value = |k: &Token| {
        let raw = text(k);
        (raw.len() >= 2 && !raw.contains('\\')).then(|| &raw[1..raw.len() - 1])
    };
    for (i, k) in toks.iter().enumerate() {
        match k.kind() {
            Kind::Ident if text(k) == "define" && !k.escaped() => {
                let prev = i.checked_sub(1).map(|p| toks[p].kind());
                if matches!(prev, Some(Kind::Dot | Kind::QuestionDot)) {
                    continue;
                }
                if binds(toks, i) {
                    t.own_define = true;
                    continue;
                }
                if toks.get(i + 1).map(Token::kind) != Some(Kind::LParen) {
                    continue;
                }
                let mut depth = 0usize;
                let mut close = None;
                for (j, x) in toks.iter().enumerate().skip(i + 1) {
                    match x.kind() {
                        Kind::LParen => depth += 1,
                        Kind::RParen => {
                            depth -= 1;
                            if depth == 0 {
                                close = Some(j);
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                let Some(close) = close else {
                    t.own_define = true;
                    continue;
                };
                if toks.get(close + 1).map(Token::kind) == Some(Kind::LCurly) {
                    // `define(…) {` is a method of that name
                    t.own_define = true;
                    continue;
                }
                t.defines.push(DefineTok { callee: k.start(), after_paren: toks[i + 1].end() as usize });
            }
            Kind::Str => {
                if let Some(v) = str_value(k) {
                    if template_like(v) {
                        t.strings.push(v.to_string());
                    }
                    if v == "component" {
                        push_child(src, toks, i, &mut t.children);
                    }
                }
            }
            Kind::Ident if text(k) == "component" => push_child(src, toks, i, &mut t.children),
            _ => {}
        }
    }
    t.strings.sort();
    t.strings.dedup();
    t
}

/// True when the `define` name at token `i` is declared there (function, class, a variable of a
/// `var`/`let`/`const` list, a parameter, a `catch` binding), so the file's `define` is its own.
/// A token walk over brackets stands in for scope data, which the parser alone does not give.
fn binds(toks: &[Token], i: usize) -> bool {
    let kind = |j: usize| toks.get(j).map(Token::kind);
    let prev = i.checked_sub(1).and_then(kind);
    if matches!(prev, Some(Kind::Function | Kind::Var | Kind::Let | Kind::Const | Kind::Class)) || kind(i + 1) == Some(Kind::Arrow) {
        return true;
    }
    if !matches!(prev, Some(Kind::Comma | Kind::LParen | Kind::LBrack | Kind::LCurly)) {
        return false;
    }
    let mut depth = 0usize;
    for j in (0..i).rev() {
        match toks[j].kind() {
            Kind::RParen | Kind::RBrack | Kind::RCurly => depth += 1,
            Kind::LParen | Kind::LBrack | Kind::LCurly if depth > 0 => depth -= 1,
            Kind::LParen => return params(toks, j),
            // a destructuring pattern: `var {define}`, `var [a, define]`, nested ones, `function({define})`
            Kind::LBrack | Kind::LCurly => match j.checked_sub(1).and_then(kind) {
                Some(Kind::Var | Kind::Let | Kind::Const) => return true,
                Some(Kind::LParen) => return params(toks, j - 1),
                Some(Kind::Comma | Kind::LBrack | Kind::LCurly | Kind::Colon) => {}
                _ => return false,
            },
            Kind::Var | Kind::Let | Kind::Const if depth == 0 => return true,
            Kind::Semicolon if depth == 0 => return false,
            _ => {}
        }
    }
    false
}

/// True when the `(` at token `open` starts a parameter list: after `function` (named or not) or
/// `catch`, before `=>`, or a method `name(…) {`.
fn params(toks: &[Token], open: usize) -> bool {
    let kind = |j: usize| toks.get(j).map(Token::kind);
    let before = open.checked_sub(1).and_then(kind);
    if matches!(before, Some(Kind::Function | Kind::Catch)) || (before == Some(Kind::Ident) && open.checked_sub(2).and_then(kind) == Some(Kind::Function)) {
        return true;
    }
    let mut depth = 0usize;
    for (j, x) in toks.iter().enumerate().skip(open) {
        match x.kind() {
            Kind::LParen => depth += 1,
            Kind::RParen => {
                depth -= 1;
                if depth == 0 {
                    return kind(j + 1) == Some(Kind::Arrow) || (kind(j + 1) == Some(Kind::LCurly) && matches!(before, Some(Kind::Ident | Kind::Str | Kind::RBrack)));
                }
            }
            _ => {}
        }
    }
    false
}

/// `component: '<value>'` at token `i` (the key).
fn push_child(src: &str, toks: &[Token], i: usize, out: &mut Vec<String>) {
    if toks.get(i + 1).map(Token::kind) != Some(Kind::Colon) {
        return;
    }
    let Some(v) = toks.get(i + 2).filter(|v| v.kind() == Kind::Str) else { return };
    let raw = &src[v.start() as usize..v.end() as usize];
    if raw.len() >= 2 && !raw.contains('\\') {
        let val = &raw[1..raw.len() - 1];
        if !val.is_empty() && !val.contains("${") && !val.contains(char::is_whitespace) {
            out.push(val.to_string());
        }
    }
}

/// `define` calls reached while the file's top-level code runs: the top-level expression, the
/// bodies of functions it calls directly (UMD wrapper) and of function arguments passed to them
/// (the factory a wrapper calls), not functions defined there for later.
fn sync_defines<'a, 'b>(stmts: &'b [Statement<'a>], fn_depth: u8, out: &mut Vec<&'b CallExpression<'a>>) {
    for s in stmts {
        match s {
            Statement::ExpressionStatement(es) => sync_expr(&es.expression, fn_depth, out),
            Statement::IfStatement(i) => {
                sync_expr(&i.test, fn_depth, out);
                sync_defines(std::slice::from_ref(&i.consequent), fn_depth, out);
                if let Some(a) = &i.alternate {
                    sync_defines(std::slice::from_ref(a), fn_depth, out);
                }
            }
            Statement::BlockStatement(b) => sync_defines(&b.body, fn_depth, out),
            Statement::ReturnStatement(r) => {
                if let Some(a) = &r.argument {
                    sync_expr(a, fn_depth, out);
                }
            }
            Statement::VariableDeclaration(v) => {
                for d in &v.declarations {
                    if let Some(init) = &d.init {
                        sync_expr(init, fn_depth, out);
                    }
                }
            }
            _ => {}
        }
    }
}

fn fn_body<'a, 'b>(e: &'b Expression<'a>) -> Option<&'b [Statement<'a>]> {
    match e.without_parentheses() {
        Expression::FunctionExpression(f) => f.body.as_ref().map(|b| b.statements.as_slice()),
        Expression::ArrowFunctionExpression(f) => match &f.body {
            ArrowFunctionBody::FunctionBody(b) => Some(b.statements.as_slice()),
            _ => None,
        },
        _ => None,
    }
}

fn sync_expr<'a, 'b>(e: &'b Expression<'a>, fn_depth: u8, out: &mut Vec<&'b CallExpression<'a>>) {
    match e.without_parentheses() {
        Expression::CallExpression(c) => {
            if is_ident(&c.callee, "define") {
                out.push(c);
                return;
            }
            let Some(body) = fn_body(&c.callee) else {
                for a in c.arguments.iter().filter_map(Argument::as_expression) {
                    sync_expr(a, fn_depth, out);
                }
                return;
            };
            if fn_depth < 3 {
                sync_defines(body, fn_depth + 1, out);
                for a in c.arguments.iter().filter_map(Argument::as_expression) {
                    match fn_body(a) {
                        Some(b) => sync_defines(b, fn_depth + 1, out),
                        None => sync_expr(a, fn_depth, out),
                    }
                }
            }
        }
        Expression::UnaryExpression(u) => sync_expr(&u.argument, fn_depth, out),
        Expression::LogicalExpression(l) => {
            sync_expr(&l.left, fn_depth, out);
            sync_expr(&l.right, fn_depth, out);
        }
        Expression::ConditionalExpression(c) => {
            sync_expr(&c.test, fn_depth, out);
            sync_expr(&c.consequent, fn_depth, out);
            sync_expr(&c.alternate, fn_depth, out);
        }
        Expression::SequenceExpression(s) => {
            for x in &s.expressions {
                sync_expr(x, fn_depth, out);
            }
        }
        Expression::AssignmentExpression(a) => sync_expr(&a.right, fn_depth, out),
        _ => {}
    }
}

/// An initializer that runs nothing: functions (not called), literals, names, member reads and
/// operators, object and array literals of those.
fn pure(e: &Expression<'_>) -> bool {
    match e.without_parentheses() {
        Expression::FunctionExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::Identifier(_)
        | Expression::ThisExpression(_) => true,
        Expression::TemplateLiteral(t) => t.expressions.iter().all(pure),
        Expression::StaticMemberExpression(m) => pure(&m.object),
        Expression::ComputedMemberExpression(m) => pure(&m.object) && pure(&m.expression),
        Expression::LogicalExpression(l) => pure(&l.left) && pure(&l.right),
        Expression::BinaryExpression(b) => pure(&b.left) && pure(&b.right),
        Expression::ConditionalExpression(c) => pure(&c.test) && pure(&c.consequent) && pure(&c.alternate),
        Expression::UnaryExpression(u) => u.operator != UnaryOperator::Delete && pure(&u.argument),
        Expression::ArrayExpression(a) => a.elements.iter().all(|el| match el {
            ArrayExpressionElement::Elision(_) => true,
            ArrayExpressionElement::SpreadElement(s) => pure(&s.argument),
            other => other.as_expression().is_some_and(pure),
        }),
        Expression::ObjectExpression(o) => o.properties.iter().all(|p| match p {
            ObjectPropertyKind::ObjectProperty(p) => pure(&p.value) && (!p.computed || p.key.as_expression().is_some_and(pure)),
            ObjectPropertyKind::SpreadProperty(s) => pure(&s.argument),
        }),
        _ => false,
    }
}

/// A top-level helper declaration (Babel output): a function, or variables whose initializers run
/// nothing.
fn helper(s: &Statement<'_>) -> bool {
    match s {
        Statement::FunctionDeclaration(_) => true,
        Statement::VariableDeclaration(v) => v.declarations.iter().all(|d| matches!(d.id, BindingPattern::BindingIdentifier(_)) && d.init.as_ref().is_none_or(pure)),
        _ => false,
    }
}

/// Where the id goes into `define(` for a file-level define, or that the file names itself.
fn top_define(c: &CallExpression<'_>, src: &str) -> Shape {
    match c.arguments.first() {
        Some(Argument::StringLiteral(s)) => Shape::Named(s.value.as_str().unwrap_or_default().to_string()),
        _ => match src[c.callee.span().end as usize..].find('(') {
            Some(off) => Shape::Anonymous { insert_at: c.callee.span().end as usize + off + 1, strict: false },
            None => Shape::Other,
        },
    }
}

/// The define inside a wrapper: named, or anonymous in a form `RequireJS` reads as anonymous
/// (`define(f)`, `define([…], f)`); a computed name or an ambiguous two-argument call is not taken.
fn wrapped_define(c: &CallExpression<'_>, at: usize) -> Option<(Option<usize>, Option<String>)> {
    let args: Vec<&Argument<'_>> = c.arguments.iter().collect();
    match args.as_slice() {
        [Argument::StringLiteral(s), ..] => Some((None, Some(s.value.as_str().unwrap_or_default().to_string()))),
        [a] if a.as_expression().is_some() => Some((Some(at), None)),
        [Argument::ArrayExpression(_), b] if b.as_expression().is_some() => Some((Some(at), None)),
        _ => None,
    }
}

/// `analyze`, done once per distinct source text in this run: every locale folder of a theme and
/// most themes hold the same files, and a build looks at each source twice (for the graph, then
/// when it writes the bundle). The answer depends on the text alone.
pub fn analyzed(src: &str) -> std::sync::Arc<JsInfo> {
    analyzed_as(crate::bundle::sha256(src.as_bytes()), src)
}

/// `analyzed` for a caller that already has the sha256 of `src`.
pub fn analyzed_as(key: [u8; 32], src: &str) -> std::sync::Arc<JsInfo> {
    type Seen = std::sync::Mutex<std::collections::HashMap<[u8; 32], std::sync::Arc<JsInfo>>>;
    static SEEN: std::sync::LazyLock<Seen> = std::sync::LazyLock::new(Seen::default);
    if let Some(info) = SEEN.lock().ok().and_then(|m| m.get(&key).cloned()) {
        return info;
    }
    let info = std::sync::Arc::new(analyze(src));
    if let Ok(mut m) = SEEN.lock() {
        m.insert(key, info.clone());
    }
    info
}

/// Reads one file.
pub fn analyze(src: &str) -> JsInfo {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, SourceType::script()).with_config(TokensParserConfig).parse();
    if ret.fatal_error || ret.diagnostics.has_errors() {
        return JsInfo { shape: Shape::Unparsable, deps: Vec::new(), strict: false, children: Vec::new(), strings: Vec::new() };
    }
    let prog = &ret.program;
    let toks = scan_tokens(src, &ret.tokens);
    let strict = prog.directives.iter().any(|d| d.directive.as_str() == "use strict");
    let mut found = Vec::new();
    let mut deps = Vec::new();
    find_defines(&prog.body, 0, &mut found, &mut deps);
    let real: Vec<&Statement<'_>> = prog.body.iter().filter(|s| !matches!(s, Statement::EmptyStatement(_))).collect();
    let one = toks.defines.len() == 1 && !toks.own_define;
    let is_the_define = |c: &CallExpression<'_>| one && toks.defines[0].callee == c.callee.span().start;
    let top_call = |s: &Statement<'_>| -> Option<Shape> {
        let Statement::ExpressionStatement(es) = s else { return None };
        match es.expression.without_parentheses() {
            Expression::CallExpression(c) if is_ident(&c.callee, "define") => Some(top_define(c, src)),
            _ => None,
        }
    };
    let single = match real.as_slice() {
        [s] => top_call(s),
        _ => None,
    };
    let shape = match real.as_slice() {
        [_] if single.is_some() => match single {
            Some(Shape::Anonymous { insert_at, .. }) if one => Shape::Anonymous { insert_at, strict },
            Some(Shape::Named(n)) if one => Shape::Named(n),
            _ => Shape::Other,
        },
        [Statement::ExpressionStatement(es)] if one => {
            let mut calls = Vec::new();
            sync_expr(&es.expression, 0, &mut calls);
            match calls.as_slice() {
                [c] if is_the_define(c) => match wrapped_define(c, toks.defines[0].after_paren) {
                    Some((insert_at, name)) => {
                        found.push(c);
                        Shape::Wrapped { helpers: false, insert_at, name, strict }
                    }
                    None => Shape::Other,
                },
                _ => Shape::Other,
            }
        }
        [helpers @ .., last] if one && !helpers.is_empty() && helpers.iter().all(|s| helper(s)) => match (top_call(last), last) {
            (Some(Shape::Anonymous { insert_at, .. }), _) => Shape::Wrapped { helpers: true, insert_at: Some(insert_at), name: None, strict },
            (Some(Shape::Named(n)), _) => Shape::Wrapped { helpers: true, insert_at: None, name: Some(n), strict },
            _ => Shape::Other,
        },
        _ => Shape::Other,
    };
    found.sort_by_key(|c| c.span.start);
    found.dedup_by_key(|c| c.span.start);
    for c in &found {
        define_deps(c, src, &mut deps);
    }
    deps.retain(|d| !matches!(d.as_str(), "require" | "exports" | "module"));
    deps.sort();
    deps.dedup();
    JsInfo { shape, deps, strict, children: toks.children, strings: toks.strings }
}

/// The module names of a finished bundle, in order, from its tokens: every call of the global `define`
/// must name its module with a string literal. Errors: no parse, a directive prologue, an anonymous or
/// computed-name define, a `define` of its own.
pub fn bundle_defines(src: &str) -> Result<Vec<String>, String> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, SourceType::script()).with_config(TokensParserConfig).parse();
    if ret.fatal_error || ret.diagnostics.has_errors() {
        return Err(format!("bundle does not parse: {}", ret.diagnostics.errors().next().map(ToString::to_string).unwrap_or_default()));
    }
    if !ret.program.directives.is_empty() {
        return Err("bundle starts with a directive prologue".into());
    }
    let toks = scan_tokens(src, &ret.tokens);
    if toks.own_define {
        return Err("bundle declares a define of its own".into());
    }
    let mut names = Vec::new();
    for d in &toks.defines {
        let lit = src[d.after_paren..].trim_start();
        let q = lit.chars().next().filter(|c| *c == '"' || *c == '\'');
        let name = q.and_then(|q| {
            let body = &lit[1..];
            let end = body.find(q)?;
            let after = body[end + 1..].trim_start();
            (after.starts_with(',') && !body[..end].contains('\\')).then(|| body[..end].to_string())
        });
        match name {
            Some(n) => names.push(n),
            None => return Err(format!("anonymous define at byte {}", d.callee)),
        }
    }
    Ok(names)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
