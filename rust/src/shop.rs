//! The shop as Magento sees it before boot: enabled modules and their folders, themes and their
//! parents, and where a PHP class lives. Read from `app/etc/config.php`, the `registration.php`
//! files Composer loads and those under `app/code` and `app/design`, and Composer's PSR-4 map.

use crate::error::Error;
use crate::lex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// One enabled module.
#[derive(Debug, Clone)]
pub struct Module {
    pub name: String,
    pub dir: PathBuf,
}

/// One theme with its parent (as `Vendor/theme`).
#[derive(Debug, Clone)]
pub struct Theme {
    pub dir: PathBuf,
    pub parent: Option<String>,
}

/// The shop's code layout.
#[derive(Debug)]
pub struct Shop {
    pub root: PathBuf,
    /// Enabled modules in `config.php` order.
    pub modules: Vec<Module>,
    /// Themes by `<area>/<Vendor>/<theme>`.
    pub themes: HashMap<String, Theme>,
    /// PHP namespace prefix → folders (module folders first, then Composer's PSR-4 map).
    psr4: Vec<(String, Vec<PathBuf>)>,
    /// `class_file` answers already given: the scan asks for the same class many times, and every
    /// answer costs a file lookup per matching prefix.
    class_files: std::sync::Mutex<HashMap<String, Option<PathBuf>>>,
}

fn read(path: &Path) -> Result<String, Error> {
    std::fs::read_to_string(path).map_err(|e| Error::input(path, e))
}

/// Reads a file that may be missing; an unreadable file counts as missing. Bytes that are not UTF-8
/// are read as U+FFFD, so the rest of the file still counts.
pub fn read_opt(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
}

fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).map(|rd| rd.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default();
    v.sort();
    v
}

impl Shop {
    /// Loads the module and theme registry of the release at `root`.
    pub fn load(root: &Path) -> Result<Shop, Error> {
        let _t = crate::timing::span(crate::timing::Phase::Discover);
        let enabled = lex::enabled_modules(&read(&root.join("app/etc/config.php"))?);
        if enabled.is_empty() {
            return Err(Error::Input("app/etc/config.php: no enabled modules".into()));
        }
        let mut reg_files: Vec<PathBuf> = Vec::new();
        if let Some(src) = read_opt(&root.join("vendor/composer/autoload_files.php")) {
            reg_files.extend(lex::composer_registration_files(&src).into_iter().map(|r| root.join(r)));
        }
        for v in subdirs(&root.join("app/code")) {
            for m in subdirs(&v) {
                reg_files.push(m.join("registration.php"));
            }
        }
        for area in subdirs(&root.join("app/design")) {
            for v in subdirs(&area) {
                for t in subdirs(&v) {
                    reg_files.push(t.join("registration.php"));
                }
            }
        }
        let mut module_dirs: HashMap<String, PathBuf> = HashMap::new();
        let mut theme_dirs: HashMap<String, PathBuf> = HashMap::new();
        for f in &reg_files {
            let Some(src) = read_opt(f) else { continue };
            let Some(dir) = f.parent() else { continue };
            for r in lex::registrations(&src) {
                let d = match &r.subdir {
                    Some(s) => dir.join(s),
                    None => dir.to_path_buf(),
                };
                match r.kind.as_str() {
                    "MODULE" => {
                        module_dirs.entry(r.name).or_insert(d);
                    }
                    "THEME" => {
                        theme_dirs.entry(r.name).or_insert(d);
                    }
                    _ => {}
                }
            }
        }
        let modules: Vec<Module> = enabled.into_iter().filter_map(|n| module_dirs.get(&n).map(|d| Module { name: n.clone(), dir: d.clone() })).collect();
        let mut themes = HashMap::new();
        for (name, dir) in theme_dirs {
            let parent = read_opt(&dir.join("theme.xml"))
                .and_then(|x| crate::xml::parse(&x).ok().and_then(|el| el.children_named("parent").next().map(|p| p.text().to_string())).filter(|p| !p.is_empty()));
            themes.insert(name, Theme { dir, parent });
        }
        let mut psr4: Vec<(String, Vec<PathBuf>)> = modules.iter().map(|m| (format!("{}\\", m.name.replacen('_', "\\", 1)), vec![m.dir.clone()])).collect();
        if let Some(src) = read_opt(&root.join("vendor/composer/autoload_psr4.php")) {
            for (p, dirs) in lex::composer_psr4(&src) {
                psr4.push((p, dirs.into_iter().map(|d| root.join(d)).collect()));
            }
        }
        psr4.sort_by_key(|(p, _)| std::cmp::Reverse(p.len()));
        Ok(Shop { root: root.to_path_buf(), modules, themes, psr4, class_files: std::sync::Mutex::default() })
    }

    /// The theme chain of `<area>/<Vendor>/<theme>`, parent first.
    pub fn theme_chain(&self, area: &str, theme: &str) -> Result<Vec<(String, PathBuf)>, Error> {
        let mut chain = Vec::new();
        let mut cur = Some(theme.to_string());
        while let Some(t) = cur.take() {
            let key = format!("{area}/{t}");
            let th = self.themes.get(&key).ok_or_else(|| Error::Input(format!("theme {key} is not registered")))?;
            if chain.iter().any(|(n, _)| n == &t) || chain.len() > 16 {
                return Err(Error::Input(format!("theme {key}: parent loop")));
            }
            chain.push((t, th.dir.clone()));
            cur.clone_from(&th.parent);
        }
        chain.reverse();
        Ok(chain)
    }

    /// The module folder of `Vendor_Module`, when enabled.
    pub fn module_dir(&self, name: &str) -> Option<&Path> {
        self.modules.iter().find(|m| m.name == name).map(|m| m.dir.as_path())
    }

    /// The file of a PHP class through the PSR-4 prefixes.
    pub fn class_file(&self, class: &str) -> Option<PathBuf> {
        let class = class.trim_start_matches('\\');
        if let Some(known) = self.class_files.lock().ok().and_then(|m| m.get(class).cloned()) {
            return known;
        }
        let found = self.find_class_file(class);
        if let Ok(mut m) = self.class_files.lock() {
            m.insert(class.to_string(), found.clone());
        }
        found
    }

    fn find_class_file(&self, class: &str) -> Option<PathBuf> {
        for (prefix, dirs) in &self.psr4 {
            if let Some(rest) = class.strip_prefix(prefix.as_str()) {
                for d in dirs {
                    let f = d.join(format!("{}.php", rest.replace('\\', "/")));
                    if f.is_file() {
                        return Some(f);
                    }
                }
            }
        }
        None
    }
}

/// `Vendor_Module` of a class name (`Vendor\Module\...`).
pub fn class_module(class: &str) -> Option<String> {
    let mut it = class.trim_start_matches('\\').split('\\');
    match (it.next(), it.next()) {
        (Some(v), Some(m)) if !v.is_empty() && !m.is_empty() => Some(format!("{v}_{m}")),
        _ => None,
    }
}
