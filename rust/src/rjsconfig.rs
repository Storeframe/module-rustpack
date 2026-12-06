//! The merged `requirejs-config.js` Magento deploys: a series of
//! `(function(){var config={...};require.config(config);})()` blocks. Parsed with a real JS parser
//! and merged the way `RequireJS` 2.3 `configure()` merges each call.
//! Config built by assignment is read too. Every branch (`if`, `&&`, `?:`, `try`) counts as possible:
//! what it sets is added, a switch it turns off stays on, its `paths` keys go to `branch_paths`.

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, AssignmentOperator, AssignmentTarget, BindingPattern, Expression, ObjectPropertyKind, PropertyKey, Statement, UnaryOperator,
};
use oxc_parser::Parser;
use oxc_span::SourceType;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// The parts of the merged config that decide names and bundling.
#[derive(Debug, Default, Clone)]
pub struct RjsConfig {
    /// `map`: parent prefix (or `*`) → id prefix → replacement.
    pub map: BTreeMap<String, BTreeMap<String, String>>,
    /// `paths`: id prefix → path (first entry of a fallback array).
    pub paths: BTreeMap<String, String>,
    /// `shim`: id → dependencies.
    pub shim: BTreeMap<String, Vec<String>>,
    /// `config.mixins`: target → mixin modules switched on (`true`).
    pub mixins: BTreeMap<String, Vec<String>>,
    /// Global `deps` of every `require.config()` call and top-level `require([...])` calls.
    pub deps: Vec<String>,
    /// `bundles`: bundle id → ids it holds.
    pub bundles: BTreeMap<String, Vec<String>>,
    /// Number of `require.config()` calls applied.
    pub calls: usize,
    /// Keys of `config.text` (the `text` plugin's module config, e.g. `headers`, `onXhr`).
    pub text_config: Vec<String>,
    /// `paths` keys set inside a branch: on a page that does not take the branch the id has another file.
    pub branch_paths: BTreeSet<String>,
}

/// Converts a literal JS value to JSON; anything computed becomes `null`.
fn to_value(e: &Expression<'_>) -> Value {
    match e.without_parentheses() {
        Expression::StringLiteral(s) => s.value.as_str().map_or(Value::Null, |v| Value::String(v.to_string())),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() && t.quasis.len() == 1 => Value::String(t.quasis[0].value.raw.as_str().to_string()),
        Expression::BooleanLiteral(b) => Value::Bool(b.value),
        Expression::NumericLiteral(n) => serde_json::Number::from_f64(n.value).map_or(Value::Null, Value::Number),
        Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => match &u.argument {
            Expression::NumericLiteral(n) => Value::Bool(n.value == 0.0),
            _ => Value::Null,
        },
        Expression::ArrayExpression(a) => Value::Array(
            a.elements
                .iter()
                .map(|el| match el {
                    ArrayExpressionElement::SpreadElement(_) | ArrayExpressionElement::Elision(_) => Value::Null,
                    other => other.as_expression().map_or(Value::Null, to_value),
                })
                .collect(),
        ),
        Expression::ObjectExpression(o) => {
            let mut m = Map::new();
            for p in &o.properties {
                if let ObjectPropertyKind::ObjectProperty(p) = p
                    && let Some(k) = key_name(&p.key)
                {
                    m.insert(k, to_value(&p.value));
                }
            }
            Value::Object(m)
        }
        _ => Value::Null,
    }
}

fn key_name(k: &PropertyKey<'_>) -> Option<String> {
    match k {
        PropertyKey::StaticIdentifier(i) => Some(i.name.as_str().to_string()),
        PropertyKey::StringLiteral(s) => s.value.as_str().map(str::to_string),
        _ => None,
    }
}

/// `RequireJS` `mixin(target, source, force=true, deepStringMixin=true)`. With `possible` (the
/// source comes from a branch) nothing that was there is lost: `true` stays `true` and a list grows.
fn deep_mix(target: &mut Map<String, Value>, source: &Map<String, Value>, possible: bool) {
    for (k, v) in source {
        match v {
            Value::Object(src) => {
                let slot = target.entry(k.clone()).or_insert_with(|| Value::Object(Map::new()));
                if !slot.is_object() {
                    *slot = Value::Object(Map::new());
                }
                if let Value::Object(t) = slot {
                    deep_mix(t, src, possible);
                }
            }
            other => {
                if possible {
                    match (target.get_mut(k), other) {
                        (Some(Value::Bool(true)), Value::Bool(false)) => continue,
                        (Some(Value::Array(have)), Value::Array(more)) => {
                            have.extend(more.iter().cloned());
                            continue;
                        }
                        _ => {}
                    }
                }
                target.insert(k.clone(), other.clone());
            }
        }
    }
}

/// Sets `value` at `keys` below `root`, as the assignment `root.k1.k2 = value` does; inside a branch
/// (`possible`) the value is added to what is there instead of replacing it.
fn assign(root: &mut Value, keys: &[String], value: Value, possible: bool) {
    let Some((first, rest)) = keys.split_first() else {
        match (root, value) {
            (Value::Object(have), Value::Object(more)) if possible => deep_mix(have, &more, true),
            (Value::Array(have), Value::Array(more)) if possible => have.extend(more),
            (Value::Bool(true), Value::Bool(false)) if possible => {}
            (slot, value) => *slot = value,
        }
        return;
    };
    if !root.is_object() {
        *root = Value::Object(Map::new());
    }
    if let Value::Object(m) = root {
        assign(m.entry(first.clone()).or_insert(Value::Null), rest, value, possible);
    }
}

/// The `paths` keys an assignment of `value` at `keys` of a config object sets.
fn paths_keys(keys: &[String], value: &Value) -> Vec<String> {
    let of = |v: &Value| v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
    match keys {
        [] => value.get("paths").map(of).unwrap_or_default(),
        [k] if k == "paths" => of(value),
        [k, id, ..] if k == "paths" => vec![id.clone()],
        _ => Vec::new(),
    }
}

#[derive(Default)]
struct Merged {
    deep: Map<String, Value>,
    shim: Map<String, Value>,
    deps: Vec<String>,
    calls: usize,
    branch_paths: BTreeSet<String>,
}

impl Merged {
    /// One `require.config()` call. `in_branch`: the call is inside a branch; `possible`: that, or
    /// a branch wrote to the object it passes (the `paths` entries of such writes are recorded
    /// where they happen).
    fn configure(&mut self, cfg: &Value, in_branch: bool, possible: bool) {
        let Value::Object(cfg) = cfg else { return };
        self.calls += 1;
        if in_branch && let Some(Value::Object(p)) = cfg.get("paths") {
            self.branch_paths.extend(p.keys().cloned());
        }
        for (k, v) in cfg {
            match k.as_str() {
                "paths" | "bundles" | "config" | "map" => {
                    if let Value::Object(src) = v {
                        let slot = self.deep.entry(k.clone()).or_insert_with(|| Value::Object(Map::new()));
                        if let Value::Object(t) = slot {
                            deep_mix(t, src, possible);
                        }
                    }
                }
                "shim" => {
                    if let Value::Object(src) = v {
                        for (id, s) in src {
                            self.shim.insert(id.clone(), s.clone());
                        }
                    }
                }
                "deps" => self.deps.extend(strings(v)),
                _ => {}
            }
        }
    }
}

fn strings(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        Value::String(s) => vec![s.clone()],
        _ => Vec::new(),
    }
}

fn is_require(e: &Expression<'_>) -> bool {
    matches!(e.without_parentheses(), Expression::Identifier(i) if i.name.as_str() == "require" || i.name.as_str() == "requirejs")
}

/// The variable and keys a member chain names: `config.map['*']` → (`config`, [`map`, `*`]).
fn member_path(e: &Expression<'_>) -> Option<(String, Vec<String>)> {
    match e.without_parentheses() {
        Expression::Identifier(i) => Some((i.name.as_str().to_string(), Vec::new())),
        Expression::StaticMemberExpression(m) => {
            let (root, mut keys) = member_path(&m.object)?;
            keys.push(m.property.name.as_str().to_string());
            Some((root, keys))
        }
        Expression::ComputedMemberExpression(m) => {
            let (root, mut keys) = member_path(&m.object)?;
            keys.push(to_value(&m.expression).as_str()?.to_string());
            Some((root, keys))
        }
        _ => None,
    }
}

fn target_path(t: &AssignmentTarget<'_>) -> Option<(String, Vec<String>)> {
    match t {
        AssignmentTarget::AssignmentTargetIdentifier(i) => Some((i.name.as_str().to_string(), Vec::new())),
        AssignmentTarget::StaticMemberExpression(m) => {
            let (root, mut keys) = member_path(&m.object)?;
            keys.push(m.property.name.as_str().to_string());
            Some((root, keys))
        }
        AssignmentTarget::ComputedMemberExpression(m) => {
            let (root, mut keys) = member_path(&m.object)?;
            keys.push(to_value(&m.expression).as_str()?.to_string());
            Some((root, keys))
        }
        _ => None,
    }
}

/// The variables of one function body.
#[derive(Default)]
struct Env {
    vars: HashMap<String, Value>,
    /// Variables a branch has written to: their value holds what only some pages set.
    branch: HashSet<String>,
}

impl Env {
    /// A literal, or the value of a variable of this function; and whether a branch wrote to it.
    fn value_of(&self, e: &Expression<'_>) -> (Value, bool) {
        match e.without_parentheses() {
            Expression::Identifier(id) => {
                let name = id.name.as_str();
                (self.vars.get(name).cloned().unwrap_or(Value::Null), self.branch.contains(name))
            }
            other => (to_value(other), false),
        }
    }

    /// Writes `value` at `keys` of variable `root`, when it is a variable of this function.
    fn write(&mut self, root: &str, keys: &[String], value: Value, branch: bool) -> bool {
        let Some(slot) = self.vars.get_mut(root) else { return false };
        assign(slot, keys, value, branch);
        if branch {
            self.branch.insert(root.to_string());
        }
        true
    }
}

/// `branch`: the statements are inside a branch that a page may or may not take.
fn visit_stmts(stmts: &[Statement<'_>], env: &mut Env, m: &mut Merged, branch: bool) {
    for s in stmts {
        match s {
            Statement::ExpressionStatement(es) => visit_expr(&es.expression, env, m, branch),
            Statement::VariableDeclaration(vd) => {
                for d in &vd.declarations {
                    if let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) {
                        let name = id.name.as_str().to_string();
                        let value = to_value(init);
                        if !(branch && env.write(&name, &[], value.clone(), true)) {
                            env.vars.insert(name, value);
                        }
                    }
                }
            }
            Statement::BlockStatement(b) => visit_stmts(&b.body, env, m, branch),
            Statement::IfStatement(i) => {
                visit_stmts(std::slice::from_ref(&i.consequent), env, m, true);
                if let Some(a) = &i.alternate {
                    visit_stmts(std::slice::from_ref(a), env, m, true);
                }
            }
            Statement::TryStatement(t) => {
                visit_stmts(&t.block.body, env, m, true);
                if let Some(h) = &t.handler {
                    visit_stmts(&h.body.body, env, m, true);
                }
                if let Some(f) = &t.finalizer {
                    visit_stmts(&f.body, env, m, branch);
                }
            }
            _ => {}
        }
    }
}

fn visit_expr(e: &Expression<'_>, env: &mut Env, m: &mut Merged, branch: bool) {
    match e.without_parentheses() {
        Expression::UnaryExpression(u) => visit_expr(&u.argument, env, m, branch),
        Expression::SequenceExpression(s) => {
            for x in &s.expressions {
                visit_expr(x, env, m, branch);
            }
        }
        Expression::LogicalExpression(l) => {
            visit_expr(&l.left, env, m, branch);
            visit_expr(&l.right, env, m, true);
        }
        Expression::ConditionalExpression(c) => {
            visit_expr(&c.consequent, env, m, true);
            visit_expr(&c.alternate, env, m, true);
        }
        Expression::AssignmentExpression(a) if a.operator == AssignmentOperator::Assign => {
            let Some((root, keys)) = target_path(&a.left) else { return };
            let (value, _) = env.value_of(&a.right);
            let set = paths_keys(&keys, &value);
            if env.write(&root, &keys, value, branch) && branch {
                m.branch_paths.extend(set);
            }
        }
        Expression::CallExpression(c) => {
            let callee = c.callee.without_parentheses();
            match callee {
                Expression::FunctionExpression(f) => {
                    if let Some(body) = &f.body {
                        let mut inner = Env::default();
                        visit_stmts(&body.statements, &mut inner, m, branch);
                    }
                }
                Expression::StaticMemberExpression(sm) if is_require(&sm.object) && sm.property.name.as_str() == "config" => {
                    if let Some(arg) = c.arguments.first().and_then(Argument::as_expression) {
                        let (value, written_in_branch) = env.value_of(arg);
                        m.configure(&value, branch, branch || written_in_branch);
                    }
                }
                // `config.deps.push('a', 'b')` on a variable of this function
                Expression::StaticMemberExpression(sm) if sm.property.name.as_str() == "push" => {
                    let Some((root, keys)) = member_path(&sm.object) else { return };
                    let items: Vec<Value> = c.arguments.iter().filter_map(Argument::as_expression).map(to_value).collect();
                    if let Some(slot) = env.vars.get_mut(&root) {
                        assign(slot, &keys, Value::Array(items), true);
                    }
                }
                _ if is_require(callee) => {
                    if let Some(arg) = c.arguments.first().and_then(Argument::as_expression)
                        && matches!(arg.without_parentheses(), Expression::ArrayExpression(_))
                    {
                        m.deps.extend(strings(&to_value(arg)));
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
}

impl RjsConfig {
    /// Parses and merges the deployed `requirejs-config.js`.
    pub fn parse(src: &str) -> Result<RjsConfig, String> {
        let alloc = Allocator::default();
        let ret = Parser::new(&alloc, src, SourceType::script()).parse();
        if ret.fatal_error || ret.diagnostics.has_errors() {
            return Err(format!("requirejs-config does not parse ({} errors)", ret.diagnostics.errors().count()));
        }
        let mut m = Merged::default();
        let mut env = Env::default();
        visit_stmts(&ret.program.body, &mut env, &mut m, false);
        Ok(RjsConfig::from_merged(&m))
    }

    fn from_merged(m: &Merged) -> RjsConfig {
        let mut c = RjsConfig { calls: m.calls, deps: m.deps.clone(), branch_paths: m.branch_paths.clone(), ..RjsConfig::default() };
        let obj = |k: &str| m.deep.get(k).and_then(Value::as_object).cloned().unwrap_or_default();
        for (parent, table) in obj("map") {
            if let Value::Object(t) = table {
                let entries = t.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))).collect();
                c.map.insert(parent, entries);
            }
        }
        for (k, v) in obj("paths") {
            let p = match &v {
                Value::String(s) => Some(s.clone()),
                Value::Array(a) => a.first().and_then(Value::as_str).map(str::to_string),
                _ => None,
            };
            if let Some(p) = p {
                c.paths.insert(k, p);
            }
        }
        for (k, v) in obj("bundles") {
            c.bundles.insert(k, strings(&v));
        }
        for (k, v) in &m.shim {
            let deps = match v {
                Value::Array(_) => strings(v),
                Value::Object(o) => o.get("deps").map(strings).unwrap_or_default(),
                _ => Vec::new(),
            };
            c.shim.insert(k.clone(), deps);
        }
        if let Some(Value::Object(t)) = obj("config").get("text") {
            c.text_config = t.keys().cloned().collect();
        }
        if let Some(Value::Object(mx)) = obj("config").get("mixins") {
            for (target, mods) in mx {
                if let Value::Object(mods) = mods {
                    let on: Vec<String> = mods.iter().filter(|(_, v)| v.as_bool() == Some(true)).map(|(k, _)| k.clone()).collect();
                    c.mixins.insert(target.clone(), on);
                }
            }
        }
        c
    }

    /// Every id listed under `bundles` (keys and members).
    pub fn bundle_ids(&self) -> BTreeSet<String> {
        let mut s = BTreeSet::new();
        for (k, v) in &self.bundles {
            s.insert(k.clone());
            s.extend(v.iter().cloned());
        }
        s
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
