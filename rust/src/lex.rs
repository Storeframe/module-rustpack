//! Text scanners for PHP, `.phtml` and other non-JS sources. They do not parse the language: they
//! find quoted tokens that could be `RequireJS` ids, template names or class names. A caller keeps a
//! token only when it resolves to something real (a deployed module file, a template, a class).

/// Characters a `RequireJS` id, a `Vendor_Module::path` template name or a PHP class name can hold.
fn is_token_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'/' | b'-' | b'!' | b':' | b'\\' | b'$')
}

/// Every token that sits directly between two equal quotes (`'x'`, `"x"`, `` `x` `` or the HTML
/// escape `&quot;x&quot;`) and holds only token characters. Ids never contain spaces, so a stray
/// apostrophe in HTML text cannot swallow real tokens.
pub fn quoted_tokens(text: &str) -> Vec<&str> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let (q, open_len): (&[u8], usize) = match b[i] {
            b'\'' => (b"'", 1),
            b'"' => (b"\"", 1),
            b'`' => (b"`", 1),
            b'&' if b[i..].starts_with(b"&quot;") => (b"&quot;", 6),
            _ => {
                i += 1;
                continue;
            }
        };
        let start = i + open_len;
        let mut j = start;
        while j < b.len() && is_token_char(b[j]) {
            j += 1;
        }
        if j > start && b[j..].starts_with(q) {
            out.push(&text[start..j]);
            i = j + q.len();
        } else {
            i = start;
        }
    }
    out
}

/// PHP class names named in a PHP or phtml source: quoted names (`'Vendor\\Module\\Block'`, with
/// single or doubled backslashes) and `Name::class` references resolved against `use` statements
/// and the namespace.
pub fn php_class_refs(src: &str) -> Vec<String> {
    let info = PhpClass::parse(src);
    let mut out = Vec::new();
    for t in quoted_tokens(src) {
        if t.contains('\\') && !t.contains('/') && !t.contains(':') {
            let n = t.replace("\\\\", "\\");
            let n = n.trim_start_matches('\\');
            if n.split('\\').all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')) {
                out.push(n.to_string());
            }
        }
    }
    let b = src.as_bytes();
    let mut i = 0;
    while let Some(pos) = src[i..].find("::class") {
        let end = i + pos;
        let mut s = end;
        while s > 0 && (b[s - 1].is_ascii_alphanumeric() || b[s - 1] == b'_' || b[s - 1] == b'\\') {
            s -= 1;
        }
        if s < end {
            let name = &src[s..end];
            if name != "self" && name != "static" && name != "parent" {
                out.push(info.resolve(name));
            }
        }
        i = end + 7;
    }
    out
}

/// PHP string literals of a PHP source, with `'a' . 'b'` concatenations of literals joined, and
/// `Name::CONST` references (as `(class as written, constant)`). Comments are skipped; `"..."`
/// strings with `$` interpolation are kept as written.
pub fn php_strings(src: &str) -> (Vec<String>, Vec<(String, String)>) {
    let bytes = src.as_bytes();
    let mut strings: Vec<String> = Vec::new();
    let mut consts = Vec::new();
    let mut i = 0;
    // true when the last token was a literal followed by `.`, so the next literal joins it
    let mut join = false;
    let mut last_was_literal = false;
    while i < bytes.len() {
        let ch = bytes[i];
        match ch {
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'#' if bytes.get(i + 1) != Some(&b'[') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i += 2;
            }
            b'\'' | b'"' => {
                let q = ch;
                let mut pos = i + 1;
                let mut val = String::new();
                while pos < bytes.len() && bytes[pos] != q {
                    if bytes[pos] == b'\\' && pos + 1 < bytes.len() {
                        let n = bytes[pos + 1];
                        if n == q || n == b'\\' {
                            val.push(n as char);
                            pos += 2;
                            continue;
                        }
                    }
                    let len = src[pos..].chars().next().map_or(1, char::len_utf8);
                    val.push_str(&src[pos..pos + len]);
                    pos += len;
                }
                if join && last_was_literal {
                    if let Some(prev) = strings.last_mut() {
                        prev.push_str(&val);
                    }
                } else {
                    strings.push(val);
                }
                join = false;
                last_was_literal = true;
                i = pos + 1;
            }
            b'.' if last_was_literal && !bytes.get(i + 1).is_some_and(u8::is_ascii_digit) && bytes.get(i + 1) != Some(&b'=') => {
                join = true;
                i += 1;
            }
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b':' if bytes.get(i + 1) == Some(&b':') => {
                let mut start = i;
                while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_' || bytes[start - 1] == b'\\') {
                    start -= 1;
                }
                let mut end = i + 2;
                while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                    end += 1;
                }
                let class = &src[start..i];
                let name = &src[i + 2..end];
                let is_const = !name.is_empty() && name.bytes().all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == b'_') && bytes.get(end) != Some(&b'(');
                if !class.is_empty() && is_const && name != "class" {
                    consts.push((class.to_string(), name.to_string()));
                }
                join = false;
                last_was_literal = false;
                i = end.max(i + 2);
            }
            _ => {
                join = false;
                last_was_literal = false;
                i += 1;
            }
        }
    }
    (strings, consts)
}

/// The literal value of `const NAME = '...'` in a PHP class source.
pub fn php_const(src: &str, name: &str) -> Option<String> {
    let needle = format!("const {name}");
    let mut rest = src;
    while let Some(p) = rest.find(&needle) {
        let after = &rest[p + needle.len()..];
        let t = after.trim_start();
        if let Some(v) = t.strip_prefix('=') {
            let v = v.trim_start();
            let stmt = v[..v.find(';').unwrap_or(v.len())].trim();
            if let Some(class) = stmt.strip_suffix("::class") {
                return Some(PhpClass::parse(src).resolve(class.trim()));
            }
            let (strs, _) = php_strings(stmt);
            return strs.into_iter().next().filter(|_| stmt.starts_with('\'') || stmt.starts_with('"'));
        }
        rest = after;
    }
    None
}

/// Parameter type names of `__construct(...)`, resolved against the file's imports.
pub fn constructor_types(src: &str) -> Vec<String> {
    let Some(p) = src.find("function __construct") else { return Vec::new() };
    let after = &src[p..];
    let Some(open) = after.find('(') else { return Vec::new() };
    let mut depth = 0;
    let mut end = after.len();
    for (i, ch) in after[open..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    end = open + i;
                    break;
                }
            }
            _ => {}
        }
    }
    let info = PhpClass::parse(src);
    let mut out = Vec::new();
    for param in after[open + 1..end].split(',') {
        let words: Vec<&str> = param.split_whitespace().filter(|w| !matches!(*w, "private" | "protected" | "public" | "readonly")).collect();
        if let [ty, var, ..] = words.as_slice()
            && var.starts_with('$')
        {
            let ty = ty.trim_start_matches('?');
            if ty.chars().next().is_some_and(|c| c.is_ascii_uppercase() || c == '\\') && !ty.contains('|') {
                out.push(info.resolve(ty));
            }
        }
    }
    out
}

/// What a PHP class file says about itself: namespace, imports, parent class, `$_template` default.
#[derive(Debug, Default, Clone)]
pub struct PhpClass {
    pub namespace: String,
    pub uses: Vec<(String, String)>,
    pub extends: Option<String>,
    pub template: Option<String>,
}

fn ident_end(s: &str) -> usize {
    s.bytes().position(|c| !(c.is_ascii_alphanumeric() || c == b'_' || c == b'\\')).unwrap_or(s.len())
}

impl PhpClass {
    /// Reads the declarations with line-level scanning (no PHP parser).
    pub fn parse(src: &str) -> PhpClass {
        let mut c = PhpClass::default();
        for line in src.lines() {
            let l = line.trim();
            if let Some(rest) = l.strip_prefix("namespace ") {
                c.namespace = rest.trim_end_matches(';').trim().trim_start_matches('\\').to_string();
            } else if let Some(rest) = l.strip_prefix("use ") {
                if rest.contains('(') || rest.starts_with("function ") || rest.starts_with("const ") {
                    continue;
                }
                let rest = rest.trim_end_matches(';');
                for part in rest.split(',') {
                    let part = part.trim().trim_start_matches('\\');
                    let (full, alias) = match part.split_once(" as ") {
                        Some((f, a)) => (f.trim(), a.trim().to_string()),
                        None => (part, part.rsplit('\\').next().unwrap_or(part).to_string()),
                    };
                    if !full.is_empty() {
                        c.uses.push((alias, full.to_string()));
                    }
                }
            }
            if c.extends.is_none()
                && let Some(p) = l.find(" extends ")
                && (l.starts_with("class ") || l.contains(" class "))
            {
                let rest = &l[p + 9..];
                let name = &rest[..ident_end(rest)];
                if !name.is_empty() {
                    c.extends = Some(name.to_string());
                }
            }
            if c.template.is_none()
                && let Some(p) = l.find("$_template")
                && let Some(t) = quoted_tokens(&l[p..]).first()
            {
                c.template = Some((*t).to_string());
            }
        }
        if let Some(e) = c.extends.take() {
            c.extends = Some(c.resolve(&e));
        }
        c
    }

    /// The fully qualified name of a class name as written in this file.
    pub fn resolve(&self, name: &str) -> String {
        if let Some(abs) = name.strip_prefix('\\') {
            return abs.to_string();
        }
        let (first, rest) = match name.split_once('\\') {
            Some((f, r)) => (f, Some(r)),
            None => (name, None),
        };
        if let Some((_, full)) = self.uses.iter().find(|(a, _)| a == first) {
            return match rest {
                Some(r) => format!("{full}\\{r}"),
                None => full.clone(),
            };
        }
        if self.namespace.is_empty() { name.to_string() } else { format!("{}\\{name}", self.namespace) }
    }
}

/// Module names enabled in `app/etc/config.php`, in file order (Magento's sorted module list).
pub fn enabled_modules(config_php: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(start) = config_php.find("'modules'") else {
        return out;
    };
    for line in config_php[start..].lines().skip(1) {
        let l = line.trim();
        if l.starts_with(']') || l.starts_with(')') {
            break;
        }
        let toks = quoted_tokens(l);
        if let Some(name) = toks.first()
            && let Some((_, v)) = l.split_once("=>")
            && v.trim().trim_end_matches(',').trim() == "1"
        {
            out.push((*name).to_string());
        }
    }
    out
}

/// A `ComponentRegistrar::register(TYPE, 'name', __DIR__ [. '/sub'])` call.
#[derive(Debug, PartialEq, Eq)]
pub struct Registration {
    pub kind: String,
    pub name: String,
    pub subdir: Option<String>,
}

/// Reads the registrations of one `registration.php` file.
pub fn registrations(src: &str) -> Vec<Registration> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(p) = rest.find("ComponentRegistrar::register(") {
        let call = &rest[p + 29..];
        let end = call.find(");").unwrap_or(call.len());
        let args = &call[..end];
        let kind = ["MODULE", "THEME", "LIBRARY", "LANGUAGE", "SETUP"].into_iter().find(|k| args.contains(&format!("ComponentRegistrar::{k}"))).unwrap_or("").to_string();
        let toks = quoted_tokens(args);
        if let Some(name) = toks.first() {
            let subdir = args.split_once("__DIR__").and_then(|(_, after)| quoted_tokens(after).first().map(|s| s.trim_start_matches('/').to_string()));
            out.push(Registration { kind, name: (*name).to_string(), subdir });
        }
        rest = &call[end..];
    }
    out
}

/// The `(namespace prefix, [dirs])` entries of Composer's `autoload_psr4.php`.
pub fn composer_psr4(src: &str) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    for line in src.lines() {
        let l = line.trim();
        let Some((key, val)) = l.split_once("=> array(") else { continue };
        let Some(prefix) = quoted_tokens(key).first().map(|p| p.replace("\\\\", "\\")) else { continue };
        let mut dirs = Vec::new();
        for part in val.trim_end_matches("),").split(',') {
            let part = part.trim();
            let base = if part.starts_with("$vendorDir") {
                "vendor"
            } else if part.starts_with("$baseDir") {
                ""
            } else {
                continue;
            };
            if let Some(rel) = quoted_tokens(part).first() {
                let rel = rel.trim_start_matches('/');
                dirs.push(if base.is_empty() { rel.to_string() } else { format!("{base}/{rel}") });
            }
        }
        out.push((prefix, dirs));
    }
    out
}

/// `require` file names in Composer's `autoload_files.php` that end in `registration.php`.
pub fn composer_registration_files(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in src.lines() {
        if !line.contains("registration.php") {
            continue;
        }
        let base = if line.contains("$vendorDir") { "vendor" } else { "" };
        if let Some(rel) = quoted_tokens(line).into_iter().find(|t| t.ends_with("registration.php")) {
            let rel = rel.trim_start_matches('/');
            out.push(if base.is_empty() { rel.to_string() } else { format!("{base}/{rel}") });
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
