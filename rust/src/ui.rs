//! UI component XML: the files of one component name merged across modules and the theme
//! chain, and `Magento_Ui` `definition.xml` (plus any module's `ui_component/etc/definition.xml`).

use crate::layout::XmlCache;
use crate::shop::Shop;
use crate::xml::Element;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Definitions by element name (`input`, `column`, `insertListing` …).
#[derive(Debug, Default)]
pub struct Definitions {
    pub by_name: HashMap<String, Element>,
}

impl Definitions {
    pub fn load(shop: &Shop, cache: &mut XmlCache) -> Definitions {
        let mut d = Definitions::default();
        for m in &shop.modules {
            for sub in ["base", "adminhtml", "frontend"] {
                let f = m.dir.join("view").join(sub).join("ui_component/etc/definition.xml");
                if let Some(doc) = cache.get(&f) {
                    for e in &doc.children {
                        d.by_name.insert(e.name.clone(), e.clone());
                    }
                }
            }
        }
        d
    }
}

/// Every folder that may hold UI component files for one area and theme chain, in merge order
/// (module order, then the theme chain), each listed once: asking the file system for every
/// component in every folder costs one lookup per module and component.
#[derive(Debug, Default)]
pub struct ComponentDirs {
    /// Folder → the names in it; `None` when the folder exists but cannot be listed.
    dirs: Vec<(PathBuf, Option<HashSet<String>>)>,
}

impl ComponentDirs {
    pub fn new(shop: &Shop, area: &str, chain: &[(String, PathBuf)]) -> ComponentDirs {
        let mut dirs = Vec::new();
        let mut add = |dir: PathBuf| match std::fs::read_dir(&dir) {
            Ok(rd) => {
                let names = rd.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
                dirs.push((dir, Some(names)));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => dirs.push((dir, None)),
        };
        for m in &shop.modules {
            for sub in ["base", area] {
                add(m.dir.join("view").join(sub).join("ui_component"));
            }
        }
        for (_, tdir) in chain {
            for m in &shop.modules {
                add(tdir.join(&m.name).join("ui_component"));
            }
        }
        ComponentDirs { dirs }
    }

    /// The files of UI component `name`, in merge order.
    pub fn files(&self, name: &str) -> Vec<PathBuf> {
        let file = format!("{name}.xml");
        self.dirs.iter().filter(|(_, names)| names.as_ref().is_none_or(|n| n.contains(&file))).map(|(dir, _)| dir.join(&file)).filter(|p: &PathBuf| p.is_file()).collect()
    }
}

/// Names of other components an `insertListing`/`insertForm` element loads (`ns`).
pub fn inserted(e: &Element) -> Vec<String> {
    let mut out = Vec::new();
    e.walk(&mut |c| {
        let is_ns = c.name == "ns" || (c.name == "item" && c.attr("name") == Some("ns"));
        if is_ns && !c.text().is_empty() {
            out.push(c.text().to_string());
        }
    });
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
