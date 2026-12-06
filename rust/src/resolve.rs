//! Module ids exactly as `RequireJS` 2.3 names them: relative ids against the parent, `map`
//! (per-parent first, then `*`), and `paths` to find the file. Magento's min resolver turns a URL
//! `X.js` into `X.min.js` (and `X.min.js` stays `X.min.js`).

use crate::rjsconfig::RjsConfig;
use std::collections::BTreeMap;

/// Names ids and finds their files for one merged config.
#[derive(Debug, Clone)]
pub struct Resolver {
    map: BTreeMap<String, BTreeMap<String, String>>,
    paths: BTreeMap<String, String>,
    /// Magento's `requirejs-min-resolver` is deployed (JS minify on).
    pub minify: bool,
}

/// `RequireJS` `trimDots`.
fn trim_dots(parts: &mut Vec<String>) {
    let mut i = 0;
    while i < parts.len() {
        if parts[i] == "." {
            parts.remove(i);
        } else if parts[i] == ".." {
            if i == 0 || (i == 1 && parts.get(2).is_some_and(|p| p == "..")) || parts[i - 1] == ".." {
                i += 1;
            } else {
                parts.remove(i);
                parts.remove(i - 1);
                i -= 1;
            }
        } else {
            i += 1;
        }
    }
}

/// An id `RequireJS` treats as a URL, never as a module name.
pub fn is_url(id: &str) -> bool {
    id.ends_with(".js") || id.starts_with('/') || id.contains(':') || id.contains('?')
}

impl Resolver {
    pub fn new(cfg: &RjsConfig, minify: bool) -> Resolver {
        Resolver { map: cfg.map.clone(), paths: cfg.paths.clone(), minify }
    }

    /// `RequireJS` `normalize(name, baseName, applyMap=true)` for a plain name (no plugin).
    fn normalize_plain(&self, name: &str, parent: Option<&str>) -> String {
        let base_parts: Option<Vec<&str>> = parent.map(|p| p.split('/').collect());
        let mut name = name.to_string();
        if name.starts_with('.')
            && let Some(bp) = &base_parts
        {
            let mut parts: Vec<String> = bp[..bp.len().saturating_sub(1)].iter().map(|s| (*s).to_string()).collect();
            parts.extend(name.split('/').map(str::to_string));
            trim_dots(&mut parts);
            name = parts.join("/");
        } else if name.contains("/.") || name.starts_with('.') {
            let mut parts: Vec<String> = name.split('/').map(str::to_string).collect();
            trim_dots(&mut parts);
            name = parts.join("/");
        }
        let star = self.map.get("*");
        if base_parts.is_none() && star.is_none() {
            return name;
        }
        let name_parts: Vec<&str> = name.split('/').collect();
        let mut found: Option<(&str, usize)> = None;
        let mut found_star: Option<(&str, usize)> = None;
        'outer: for i in (1..=name_parts.len()).rev() {
            let seg = name_parts[..i].join("/");
            if let Some(bp) = &base_parts {
                for j in (1..=bp.len()).rev() {
                    if let Some(table) = self.map.get(&bp[..j].join("/"))
                        && let Some(v) = table.get(&seg)
                    {
                        found = Some((v.as_str(), i));
                        break 'outer;
                    }
                }
            }
            if found_star.is_none()
                && let Some(v) = star.and_then(|s| s.get(&seg))
            {
                found_star = Some((v.as_str(), i));
            }
        }
        match found.or(found_star) {
            Some((v, i)) => {
                let mut out = vec![v.to_string()];
                out.extend(name_parts[i..].iter().map(|s| (*s).to_string()));
                out.join("/")
            }
            None => name,
        }
    }

    /// The id `RequireJS` registers for `name` required from module `parent`.
    pub fn normalize(&self, name: &str, parent: Option<&str>) -> String {
        match name.split_once('!') {
            Some((plugin, res)) => {
                let p = self.normalize_plain(plugin, parent);
                let r = if res.is_empty() { String::new() } else { self.normalize_plain(res, parent) };
                format!("{p}!{r}")
            }
            None => self.normalize_plain(name, parent),
        }
    }

    /// The longest `paths` key that `id` starts with (whole segments).
    pub fn paths_prefix(&self, id: &str) -> Option<(&str, &str)> {
        let parts: Vec<&str> = id.split('/').collect();
        for i in (1..=parts.len()).rev() {
            let k = parts[..i].join("/");
            if let Some((key, v)) = self.paths.get_key_value(&k) {
                return Some((key.as_str(), v.as_str()));
            }
        }
        None
    }

    /// True when `id` is exactly a `paths` key.
    pub fn is_paths_key(&self, id: &str) -> bool {
        self.paths.contains_key(id)
    }

    /// The path below the theme folder `RequireJS` fetches for plain id `id` (`nameToUrl`), or
    /// `None` when it is a URL or goes outside the static folder.
    pub fn file_of(&self, id: &str) -> Option<String> {
        if is_url(id) || id.contains('!') {
            return None;
        }
        let url = match self.paths_prefix(id) {
            Some((k, v)) => {
                if v.contains("://") || v.starts_with("//") || v.starts_with('/') {
                    return None;
                }
                format!("{v}{}", &id[k.len()..])
            }
            None => id.to_string(),
        };
        if url.split('/').any(|s| s == "..") {
            return None;
        }
        Some(if self.minify { format!("{}.min.js", url.strip_suffix(".min").unwrap_or(&url)) } else { format!("{url}.js") })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
