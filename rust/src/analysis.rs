//! One pass over a release for an area and theme: roots from the code (once), then per locale
//! the graph closure of core and of each page handle minus core.

use crate::error::Error;
use crate::features::Features;
use crate::graph::{self, Graph};
use crate::layout::{self, Declared, LayoutIndex, XmlCache};
use crate::scan::{Found, HandleScan, Scanner};
use crate::shop::Shop;
use crate::sysconfig;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The result for one page handle.
#[derive(Debug, Default)]
pub struct HandleResult {
    /// The handle and its `<update>` includes.
    pub includes: Vec<String>,
    pub roots: Found,
    /// Bundled ids (id → file), core removed.
    pub modules: BTreeMap<String, String>,
}

/// The result for one locale folder.
pub struct LocaleResult {
    pub locale: String,
    pub dir: PathBuf,
    pub graph: Graph,
    pub core_roots: Found,
    pub core: BTreeMap<String, String>,
    pub handles: BTreeMap<String, HandleResult>,
}

/// The whole analysis.
pub struct Analysis {
    pub shop: Shop,
    pub locales: Vec<LocaleResult>,
    pub missing_templates: usize,
    pub xml_errors: Vec<String>,
}

/// Options of one run.
pub struct Options<'o> {
    pub root: &'o Path,
    pub area: &'o str,
    pub theme: &'o str,
    pub locales: &'o [String],
    /// Only these page handles (all page handles when empty).
    pub handles: &'o [String],
    pub threads: usize,
    pub features: Features,
    /// Follow developer-mode links into source `web/` folders (`Graph::follow_dev_links`).
    pub dev_symlinks: bool,
}

/// Largest library (raw bytes) a handle bundle takes.
pub const HANDLE_LIBRARY_MAX: u64 = 64 * 1024;

/// The section a configuration-section key (`adminhtml_system_config_edit.<section>`) names.
pub fn section_of(key: &str) -> Option<&str> {
    key.strip_prefix(sysconfig::HANDLE)?.strip_prefix('.').filter(|s| sysconfig::plain_section(s))
}

/// `list` with a `<form handle>.<section>` key per configuration section when it holds the form
/// handle (Stores > Configuration is split per section: the observer adds the bundle of the
/// request's `section`).
fn with_sections(mut list: Vec<String>, sections: &[String]) -> Vec<String> {
    if list.iter().any(|h| h == sysconfig::HANDLE) {
        for s in sections {
            let k = format!("{}.{s}", sysconfig::HANDLE);
            if !list.contains(&k) {
                list.push(k);
            }
        }
    }
    list
}

/// The head asset a theme's pages load `RequireJS` with, as Magento's layout names it.
const REQUIREJS_ASSET: &str = "requirejs/require.js";
/// The layout block that prints the `RequireJS` start-up config.
const REQUIREJS_BLOCK: &str = "require.js";

/// Whether this theme's pages load `RequireJS`: the merged `default` layout declares the file in
/// the head and removes neither it nor the start-up block. No theme is named.
pub fn loads_requirejs(root: &Path, area: &str, theme: &str) -> Result<bool, Error> {
    let shop = Shop::load(root)?;
    let chain = shop.theme_chain(area, theme)?;
    let _t = crate::timing::span(crate::timing::Phase::Scan);
    let index = LayoutIndex::build(&shop, area, &chain, "layout");
    let mut cache = XmlCache::default();
    let handles = layout::handle_closure(&index, &mut cache, "default");
    let files: Vec<PathBuf> = handles.iter().flat_map(|h| index.files(h).to_vec()).collect();
    let mut d = Declared::default();
    d.collect(&mut cache, &files);
    Ok(d.head_assets.contains(REQUIREJS_ASSET) && !d.head_removed.contains(REQUIREJS_ASSET) && !d.blocks.get(REQUIREJS_BLOCK).is_some_and(|b| b.removed))
}

/// The `pub/static/<area>/<Vendor>/<theme>` folder.
pub fn static_theme_dir(root: &Path, area: &str, theme: &str) -> PathBuf {
    root.join("pub/static").join(area).join(theme)
}

impl Analysis {
    pub fn run(o: &Options<'_>) -> Result<Analysis, Error> {
        let shop = Shop::load(o.root)?;
        let chain = shop.theme_chain(o.area, o.theme)?;
        let sdir = static_theme_dir(o.root, o.area, o.theme);
        let locales: Vec<String> = if o.locales.is_empty() {
            let mut v: Vec<String> = std::fs::read_dir(&sdir)
                .map_err(|e| Error::input(&sdir, e))?
                .filter_map(Result::ok)
                .filter(|e| e.path().join("requirejs-config.min.js").is_file() || e.path().join("requirejs-config.js").is_file())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        } else {
            o.locales.to_vec()
        };
        if locales.is_empty() {
            return Err(Error::Input(format!("{}: no deployed locale", sdir.display())));
        }
        let mut graphs = Vec::new();
        for l in &locales {
            let dir = sdir.join(l);
            let mut g = Graph::load(&dir, o.threads).map_err(Error::Input)?;
            g.shapes = o.features.shapes;
            g.templates = o.features.template_pack;
            if o.dev_symlinks {
                g.follow_dev_links(o.root);
            }
            graphs.push((l.clone(), dir.clone(), g));
        }
        let (core_roots, handle_scans, missing_templates, xml_errors) = {
            let _t = crate::timing::span(crate::timing::Phase::Scan);
            let mut sc = Scanner::new(&shop, &graphs[0].2, o.area, chain);
            let core = sc.core();
            let list: Vec<String> = if o.handles.is_empty() { sc.page_handles() } else { o.handles.to_vec() };
            let list = with_sections(list, &sc.sysconfig_sections());
            let scans: Vec<_> = list
                .iter()
                .map(|h| match section_of(h) {
                    Some(s) => (h.clone(), HandleScan { handles: vec![h.clone()], found: sc.sysconfig(s) }),
                    None => (h.clone(), sc.handle(h)),
                })
                .collect();
            (core.found, scans, sc.missing_templates.len(), sc.cache.errors.iter().cloned().collect::<Vec<_>>())
        };
        // the closures of one locale folder depend on that folder alone: the folders are worked
        // on side by side, and the results keep the order of the locales
        let closed = crate::par::map(o.threads, &graphs, |(_, _, graph)| {
            let _t = crate::timing::span(crate::timing::Phase::Graph);
            let core_closure = graph.closure(core_roots.ids.keys());
            let mut core = graph::bundleable(&core_closure);
            if graph.shapes {
                // A library (`shapes`) goes into core only when the global `deps` reach it: core goes to
                // every page, and its other roots name what a page may run, not what it runs.
                let reached = graph.closure(graph.deps.iter());
                core.retain(|id, file| !graph.is_library(file) || reached.contains_key(id));
            }
            let mut handles: BTreeMap<String, HandleResult> = BTreeMap::new();
            // the configuration form's own handle first: a section bundle holds only what it adds
            let (plain, sections): (Vec<_>, Vec<_>) = handle_scans.iter().partition(|(h, _)| section_of(h).is_none());
            for (h, scan) in plain.into_iter().chain(sections) {
                let closure = graph.closure(scan.found.ids.keys());
                let form = section_of(h).and_then(|_| handles.get(sysconfig::HANDLE)).map(|r| &r.modules);
                // a library reached by the handle goes into its bundle up to HANDLE_LIBRARY_MAX raw
                // bytes; a larger one would be copied into every bundle that reaches it, so it stays single
                let modules = graph::bundleable(&closure)
                    .into_iter()
                    .filter(|(id, file)| {
                        !core.contains_key(id) && !form.is_some_and(|f| f.contains_key(id)) && (!graph.is_library(file) || graph.file_bytes(file) <= HANDLE_LIBRARY_MAX)
                    })
                    .collect();
                handles.insert(h.clone(), HandleResult { includes: scan.handles.clone(), roots: scan.found.clone(), modules });
            }
            (core, handles)
        })
        .ok_or_else(|| Error::Check("graph thread failed".into()))?;
        let out = graphs
            .into_iter()
            .zip(closed)
            .map(|((locale, dir, graph), (core, handles))| LocaleResult { locale, dir, graph, core_roots: core_roots.clone(), core, handles })
            .collect();
        Ok(Analysis { shop, locales: out, missing_templates, xml_errors })
    }
}
