//! The dependency graph over one deployed theme/locale folder, and the "Graph and names" rules
//! that decide which reached ids may go into a bundle.

use crate::jsfile::{self, JsInfo, Shape};
use crate::resolve::{self, Resolver};
use crate::rjsconfig::RjsConfig;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Why a reached id stays out of every bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Exclusion {
    /// A key of the merged `config.mixins` (after `map`).
    MixinTarget,
    /// Has a `shim` entry.
    Shim,
    /// Exactly a `paths` key (an alias).
    PathsKey,
    /// At or below a `paths` key that the config sets inside a branch: which file the id has
    /// depends on the page.
    BranchPath,
    /// Listed under `bundles` (someone else's bundle).
    BundlesEntry,
    /// A plugin resource (`text!`, `domReady!`, `mixins!` …).
    Plugin,
    /// Magento's own `js/bundle/` files.
    JsBundle,
    /// A URL, or a `paths` target outside the static folder.
    Url,
    /// The real path of the file is outside the theme/locale folder.
    Outside,
    /// The file names its own module (`define('<id>', …)`).
    Named,
    /// Not exactly one top-level `define(...)` (UMD, other code, non-AMD).
    NotSingleDefine,
    /// The parser rejected the file.
    Unparsable,
}

impl Exclusion {
    pub fn label(self) -> &'static str {
        match self {
            Exclusion::MixinTarget => "mixin target",
            Exclusion::Shim => "shim",
            Exclusion::PathsKey => "paths key",
            Exclusion::BranchPath => "paths entry set in a branch",
            Exclusion::BundlesEntry => "bundles entry",
            Exclusion::Plugin => "plugin resource",
            Exclusion::JsBundle => "js/bundle file",
            Exclusion::Url => "url",
            Exclusion::Outside => "outside the theme folder",
            Exclusion::Named => "names itself",
            Exclusion::NotSingleDefine => "not a single define",
            Exclusion::Unparsable => "does not parse",
        }
    }
}

/// What the graph knows about one reached id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// May be bundled; the file below the theme folder.
    Bundle(String),
    Excluded(Exclusion),
    /// No file for it in the folder.
    Missing,
}

/// The graph of one theme/locale folder.
pub struct Graph {
    pub dir: PathBuf,
    real_dir: PathBuf,
    pub resolver: Resolver,
    pub config: RjsConfig,
    /// File (below `dir`) → its analysis.
    files: HashMap<String, JsInfo>,
    /// File (below `dir`) → the sha256 of its bytes: every JS file as read at load, a template
    /// once it was asked for.
    shas: std::sync::Mutex<HashMap<String, [u8; 32]>>,
    mixin_targets: BTreeMap<String, Vec<String>>,
    shim: BTreeMap<String, Vec<String>>,
    bundle_ids: BTreeSet<String>,
    /// Global `deps`, normalized.
    pub deps: Vec<String>,
    /// Deployed `.html` files below `dir` (template pack).
    html: HashSet<String>,
    /// The id `RequireJS` gives Magento's `text` plugin, when templates may be packed: the plugin
    /// is Magento's own `mage/requirejs/text` and no module config hooks its requests.
    text_plugin: Option<String>,
    /// Feature `shapes`: UMD and self-naming libraries, helper declarations, `defaults` children.
    pub shapes: bool,
    /// Feature `template_pack`: `text!` templates are bundled.
    pub templates: bool,
    /// The Magento root whose `web/` source folders a deployed link may point into
    /// (`follow_dev_links`); `None`: a file counts only by its real path inside the folder.
    dev_root: Option<PathBuf>,
    memo: std::sync::Mutex<Memo>,
}

/// What `status` and `edges` already answered, and the feature flags they answered under. Both
/// depend only on the id, the folder as read and the two flags, and a build asks for the same id
/// once per page handle that reaches it.
#[derive(Default)]
struct Memo {
    flags: (bool, bool),
    status: HashMap<String, Status>,
    edges: HashMap<String, std::sync::Arc<[String]>>,
}

/// How deep below the theme/locale folder files are looked for. Deployed static files sit a
/// handful of folders deep; a chain of folder links that never ends is cut off here.
const WALK_DEPTH_MAX: usize = 64;

/// Lists the `.js` and `.html` files below `dir`, named from `base`. Folder links are followed, as
/// developer mode deploys them; `above` holds the real paths of the folders being walked, so a link
/// back to one of them is not entered again.
fn walk_js(dir: &Path, base: &Path, above: &mut Vec<PathBuf>, out: &mut Vec<String>, html: &mut HashSet<String>) {
    let Ok(here) = std::fs::canonicalize(dir) else { return };
    if above.len() >= WALK_DEPTH_MAX || above.contains(&here) {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    above.push(here);
    for e in rd.filter_map(Result::ok) {
        let p = e.path();
        let Ok(rel) = p.strip_prefix(base) else { continue };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if rel == "rustpack" || rel.starts_with("rustpack.") || rel == "js/bundle" {
            continue;
        }
        if p.is_dir() {
            walk_js(&p, base, above, out, html);
        } else if rel.ends_with(".js") {
            out.push(rel);
        } else if rel.ends_with(".html") {
            html.insert(rel);
        }
    }
    above.pop();
}

/// One JS file as read: its name below the folder, its analysis, the sha256 of its bytes.
type Analyzed = (String, JsInfo, [u8; 32]);

/// Reads and parses one file. `None` for a name that does not lead to a regular file: a link whose
/// target is gone or is a folder, or a file removed since the folder was listed. Its id then has no
/// file and stays out of every bundle. A file that is there and cannot be read is an error: the
/// folder was not read as a whole, and bundles made from the rest would hide that.
fn analyze_one(dir: &Path, rel: &str) -> Result<Option<Analyzed>, String> {
    let path = dir.join(rel);
    let bytes = match crate::timing::time(crate::timing::Phase::Read, || std::fs::read(&path)) {
        Ok(b) => b,
        Err(_) if !path.is_file() => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let _t = crate::timing::span(crate::timing::Phase::Parse);
    let sha = crate::bundle::sha256(&bytes);
    let info = match String::from_utf8(bytes) {
        Ok(src) => (*jsfile::analyzed_as(sha, &src)).clone(),
        Err(_) => JsInfo { shape: Shape::Unparsable, deps: Vec::new(), strict: false, children: Vec::new(), strings: Vec::new() },
    };
    Ok(Some((rel.to_string(), info, sha)))
}

/// Reads and parses every file on up to `threads` threads. A file that cannot be read and a thread
/// that died are errors: no file is left out without a word.
fn analyze_all(dir: &Path, rels: &[String], threads: usize) -> Result<Vec<Analyzed>, String> {
    let read = crate::par::map(threads, rels, |rel| analyze_one(dir, rel)).ok_or_else(|| format!("{}: parse thread failed", dir.display()))?;
    Ok(read.into_iter().collect::<Result<Vec<_>, String>>()?.into_iter().flatten().collect())
}

impl Graph {
    /// Reads the folder: merged config, every JS file.
    pub fn load(dir: &Path, threads: usize) -> Result<Graph, String> {
        let rc = ["requirejs-config.min.js", "requirejs-config.js"]
            .iter()
            .map(|f| dir.join(f))
            .find(|p| p.is_file())
            .ok_or_else(|| format!("{}: no requirejs-config.js", dir.display()))?;
        let src = std::fs::read_to_string(&rc).map_err(|e| format!("{}: {e}", rc.display()))?;
        let config = RjsConfig::parse(&src).map_err(|e| format!("{}: {e}", rc.display()))?;
        let minify = dir.join("requirejs-min-resolver.min.js").is_file();
        let resolver = Resolver::new(&config, minify);
        let real_dir = std::fs::canonicalize(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut rels = Vec::new();
        let mut html = HashSet::new();
        crate::timing::time(crate::timing::Phase::Discover, || walk_js(dir, dir, &mut Vec::new(), &mut rels, &mut html));
        let mut files = HashMap::new();
        let mut shas = HashMap::new();
        for (rel, info, sha) in analyze_all(dir, &rels, threads)? {
            shas.insert(rel.clone(), sha);
            files.insert(rel, info);
        }
        let mut mixin_targets = BTreeMap::new();
        for (t, mods) in &config.mixins {
            let n = resolver.normalize(t, None);
            let mods: Vec<String> = mods.iter().map(|m| resolver.normalize(m, None)).collect();
            mixin_targets.entry(n).or_insert_with(Vec::new).extend(mods.iter().cloned());
            mixin_targets.entry(t.clone()).or_insert_with(Vec::new).extend(mods);
        }
        for v in mixin_targets.values_mut() {
            v.sort();
            v.dedup();
        }
        let shim = config.shim.iter().map(|(k, v)| (k.clone(), v.iter().map(|d| resolver.normalize(d, Some(k))).collect())).collect();
        let deps = config.deps.iter().map(|d| resolver.normalize(d, None)).collect();
        let bundle_ids = config.bundle_ids();
        let text = resolver.normalize("text", None);
        let magento_text = resolver.file_of(&text).is_some_and(|f| matches!(f.as_str(), "mage/requirejs/text.min.js" | "mage/requirejs/text.js"));
        let text_plugin = (magento_text && config.text_config.iter().all(|k| k == "headers")).then_some(text);
        Ok(Graph {
            dir: dir.to_path_buf(),
            real_dir,
            resolver,
            config,
            files,
            shas: std::sync::Mutex::new(shas),
            mixin_targets,
            shim,
            bundle_ids,
            deps,
            html,
            text_plugin,
            shapes: false,
            templates: false,
            dev_root: None,
            memo: std::sync::Mutex::default(),
        })
    }

    /// Developer mode (`--dev-symlinks`): a deployed file that is a symlink into a source `web/`
    /// folder below the Magento root `root` counts as inside the folder (`allowed_dev_target`).
    pub fn follow_dev_links(&mut self, root: &Path) {
        self.dev_root = Some(root.to_path_buf());
        if let Ok(m) = self.memo.get_mut() {
            *m = Memo::default();
        }
    }

    /// True when developer-mode links are followed (`follow_dev_links`).
    pub fn dev_links(&self) -> bool {
        self.dev_root.is_some()
    }

    /// Whether the deployed file `file` may go into a bundle by where it really is: its real path
    /// is inside the folder, or, in developer mode, it is a symlink to an allowed source file.
    fn inside(&self, file: &str) -> bool {
        let link = self.dir.join(file);
        match std::fs::canonicalize(&link) {
            Ok(real) if real.starts_with(&self.real_dir) => true,
            Ok(real) => self
                .dev_root
                .as_deref()
                .is_some_and(|root| std::fs::symlink_metadata(&link).is_ok_and(|m| m.file_type().is_symlink()) && allowed_dev_target(root, &link, &real)),
            Err(_) => false,
        }
    }

    /// Number of JS files read and how many the parser rejected.
    pub fn file_counts(&self) -> (usize, usize) {
        (self.files.len(), self.files.values().filter(|i| i.shape == Shape::Unparsable).count())
    }

    /// The sha256 of a file below the folder: of a JS file as it was read at load, of any other
    /// file (a template) as it is now, read once. `None` when the file cannot be read.
    pub fn content_sha(&self, file: &str) -> Option<[u8; 32]> {
        if let Some(sha) = self.shas.lock().ok().and_then(|m| m.get(file).copied()) {
            return Some(sha);
        }
        let sha = crate::bundle::sha256(&std::fs::read(self.dir.join(file)).ok()?);
        if let Ok(mut m) = self.shas.lock() {
            m.insert(file.to_string(), sha);
        }
        Some(sha)
    }

    /// Every deployed file whose status this graph worked out, sorted, each once: the file of an id
    /// that may be bundled (a JS file or a `text!` template), and the JS file of an id kept out of
    /// bundles that has one in the folder (its shape, its size or a behaviour feature's proof read
    /// it), when the file may be bundled by where it really is (`inside`). An id kept out because
    /// its real path is outside the folder adds nothing, nor does a missing id or a plugin resource
    /// with no template. Read from the memo of `status`: every id a scan, a closure or a behaviour
    /// feature asked about.
    pub fn examined_files(&self) -> Vec<String> {
        let Some(m) = self.memo() else { return Vec::new() };
        let mut out: BTreeSet<String> = BTreeSet::new();
        for (id, st) in &m.status {
            match st {
                Status::Bundle(f) => {
                    out.insert(f.clone());
                }
                Status::Excluded(Exclusion::Outside | Exclusion::Plugin | Exclusion::Url | Exclusion::JsBundle) | Status::Missing => {}
                Status::Excluded(_) => {
                    if let Some(f) = self.resolver.file_of(id).filter(|f| self.files.contains_key(f) && self.inside(f)) {
                        out.insert(f);
                    }
                }
            }
        }
        out.into_iter().collect()
    }

    /// The analysis of a file below the folder.
    pub fn info(&self, file: &str) -> Option<&JsInfo> {
        self.files.get(file)
    }

    /// The mixin targets (normalized and as written).
    pub fn mixin_targets(&self) -> impl Iterator<Item = &String> {
        self.mixin_targets.keys()
    }

    /// True when a deployed file exists for plain id `id`.
    pub fn has_module(&self, id: &str) -> bool {
        self.resolver.file_of(id).is_some_and(|f| self.files.contains_key(&f))
    }

    /// The memo, emptied when a feature flag changed since it was filled.
    fn memo(&self) -> Option<std::sync::MutexGuard<'_, Memo>> {
        let mut m = self.memo.lock().ok()?;
        if m.flags != (self.shapes, self.templates) {
            *m = Memo { flags: (self.shapes, self.templates), ..Memo::default() };
        }
        Some(m)
    }

    /// The status of one normalized id.
    pub fn status(&self, id: &str) -> Status {
        if let Some(st) = self.memo().and_then(|m| m.status.get(id).cloned()) {
            return st;
        }
        let st = self.status_of(id);
        if let Some(mut m) = self.memo() {
            m.status.insert(id.to_string(), st.clone());
        }
        st
    }

    fn status_of(&self, id: &str) -> Status {
        if id.contains('!') {
            return match self.template_file(id) {
                Some(f) => Status::Bundle(f),
                None => Status::Excluded(Exclusion::Plugin),
            };
        }
        if resolve::is_url(id) {
            return Status::Excluded(Exclusion::Url);
        }
        let Some(file) = self.resolver.file_of(id) else { return Status::Excluded(Exclusion::Url) };
        if id.starts_with("js/bundle/") || file.starts_with("js/bundle/") {
            return Status::Excluded(Exclusion::JsBundle);
        }
        let Some(info) = self.files.get(&file) else { return Status::Missing };
        if self.mixin_targets.contains_key(id) {
            return Status::Excluded(Exclusion::MixinTarget);
        }
        if self.shim.contains_key(id) {
            return Status::Excluded(Exclusion::Shim);
        }
        if self.resolver.is_paths_key(id) {
            return Status::Excluded(Exclusion::PathsKey);
        }
        if self.branch_path(id) {
            return Status::Excluded(Exclusion::BranchPath);
        }
        if self.bundle_ids.contains(id) {
            return Status::Excluded(Exclusion::BundlesEntry);
        }
        if !self.inside(&file) {
            return Status::Excluded(Exclusion::Outside);
        }
        match &info.shape {
            Shape::Anonymous { .. } => Status::Bundle(file),
            Shape::Named(n) | Shape::Wrapped { name: Some(n), .. } if self.shapes && n == id => Status::Bundle(file),
            Shape::Wrapped { name: None, .. } if self.shapes => Status::Bundle(file),
            Shape::Named(_) | Shape::Wrapped { name: Some(_), .. } => Status::Excluded(Exclusion::Named),
            Shape::Wrapped { .. } | Shape::Other => Status::Excluded(Exclusion::NotSingleDefine),
            Shape::Unparsable => Status::Excluded(Exclusion::Unparsable),
        }
    }

    /// True when `name` is at or below a `paths` key that the config sets inside a branch.
    fn branch_path(&self, name: &str) -> bool {
        self.config.branch_paths.iter().any(|k| name.strip_prefix(k.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')))
    }

    /// True when `file` is bundled only through feature `shapes` as a library: a UMD wrapper or a
    /// file that names itself (not the helper-declaration shape, not a plain `define`).
    pub fn is_library(&self, file: &str) -> bool {
        self.files.get(file).is_some_and(|i| matches!(i.shape, Shape::Named(_) | Shape::Wrapped { helpers: false, .. }))
    }

    /// Size in bytes of a file below the folder (0 when unreadable).
    pub fn file_bytes(&self, file: &str) -> u64 {
        std::fs::metadata(self.dir.join(file)).map_or(0, |m| m.len())
    }

    /// The deployed file of a `text!` template id, when templates are packed: Magento's `text`
    /// plugin, an `.html` resource found the way `require.toUrl` finds it (`paths` applied), not
    /// `!strip`, not listed under `bundles` (someone else's bundle), inside the folder.
    fn template_file(&self, id: &str) -> Option<String> {
        if !self.templates {
            return None;
        }
        let (plugin, res) = id.split_once('!')?;
        if Some(plugin) != self.text_plugin.as_deref() || res.contains('!') || self.bundle_ids.contains(id) {
            return None;
        }
        let name = res.strip_suffix(".html")?;
        if self.branch_path(name) {
            return None;
        }
        let url = match self.resolver.paths_prefix(name) {
            Some((k, v)) if !resolve::is_url(v) && !v.starts_with("//") => format!("{v}{}.html", &name[k.len()..]),
            Some(_) => return None,
            None => format!("{name}.html"),
        };
        if url.starts_with('/') || url.split('/').any(|s| s.is_empty() || s == "." || s == "..") || !self.html.contains(&url) {
            return None;
        }
        self.inside(&url).then_some(url)
    }

    /// The `text!` id Magento's template loader requests for a template name written in JS
    /// (`Magento_Ui/js/lib/knockout/template/loader.js` `formatPath`: `text!` prefix, `.html` when
    /// the name has no extension, `/template` after the first segment), when it is packed.
    pub fn template_id(&self, name: &str) -> Option<String> {
        if !self.templates || name.contains('!') || name.contains("://") {
            return None;
        }
        let has_ext = name.contains('.') && name.rsplit('.').next().is_some_and(|e| !e.is_empty());
        let full = if has_ext { format!("text!{name}") } else { format!("text!{name}.html") };
        let (first, rest) = full.split_once('/')?;
        let id = self.resolver.normalize(&format!("{first}/template/{rest}"), None);
        matches!(self.status(&id), Status::Bundle(_)).then_some(id)
    }

    /// The ids `id` makes `RequireJS` load: its file's dependencies, its shim dependencies, the
    /// mixins of a mixin target, and the plugin module of a plugin resource; with `shapes`, the
    /// child components its JS `defaults` name; with `templates`, the templates its strings name.
    pub fn edges(&self, id: &str) -> std::sync::Arc<[String]> {
        if let Some(e) = self.memo().and_then(|m| m.edges.get(id).cloned()) {
            return e;
        }
        let e: std::sync::Arc<[String]> = self.edges_of(id).into();
        if let Some(mut m) = self.memo() {
            m.edges.insert(id.to_string(), e.clone());
        }
        e
    }

    fn edges_of(&self, id: &str) -> Vec<String> {
        if let Some((plugin, _)) = id.split_once('!') {
            return if plugin.is_empty() { Vec::new() } else { vec![plugin.to_string()] };
        }
        let mut out = Vec::new();
        if let Some(info) = self.resolver.file_of(id).and_then(|f| self.files.get(&f)) {
            out.extend(info.deps.iter().map(|d| self.resolver.normalize(d, Some(id))));
            if self.shapes {
                out.extend(info.children.iter().map(|c| self.resolver.normalize(c, None)).filter(|c| self.has_module(c)));
            }
            if self.templates {
                out.extend(info.strings.iter().filter_map(|s| self.template_id(s)));
            }
        }
        if let Some(s) = self.shim.get(id) {
            out.extend(s.iter().cloned());
        }
        if let Some(m) = self.mixin_targets.get(id) {
            out.extend(m.iter().cloned());
        }
        out
    }

    /// Every id reached from `roots` (already normalized), with its status.
    pub fn closure<'s>(&self, roots: impl IntoIterator<Item = &'s String>) -> BTreeMap<String, Status> {
        let mut seen: BTreeMap<String, Status> = BTreeMap::new();
        let mut stack: Vec<String> = roots.into_iter().cloned().collect();
        while let Some(id) = stack.pop() {
            if id.is_empty() || seen.contains_key(&id) {
                continue;
            }
            let st = self.status(&id);
            if st != Status::Missing {
                stack.extend(self.edges(&id).iter().cloned());
            }
            seen.insert(id, st);
        }
        seen
    }
}

/// Source folders below the Magento root a developer-mode link may point into when the rest of
/// the target's path holds a `web` folder: module, theme and package sources.
const DEV_WEB_PARENTS: [&str; 3] = ["app/code", "app/design", "vendor"];

/// Below the Magento root, a folder whose whole tree is web library sources.
const DEV_LIB_WEB: &str = "lib/web";

/// Whether `real`, the canonical target of the deployed symlink `link`, may be bundled in
/// developer mode, where Magento publishes a file as a link to its source. Bundles are public,
/// so only a web asset qualifies: a regular file with the link's extension, below a `web/` folder
/// of `<root>/app/code`, `<root>/app/design` or `<root>/vendor`, or anywhere below
/// `<root>/lib/web` (each folder by its own real path), with no hidden name on the way. A
/// configuration file, a dotfile, PHP or a link chain that ends anywhere else is refused.
pub fn allowed_dev_target(root: &Path, link: &Path, real: &Path) -> bool {
    if !std::fs::symlink_metadata(real).is_ok_and(|m| m.file_type().is_file()) || link.extension() != real.extension() || link.extension().is_none() {
        return false;
    }
    let below = |base: &str| std::fs::canonicalize(root.join(base)).ok().and_then(|b| real.strip_prefix(b).ok().map(Path::to_path_buf));
    let hidden = |rest: &Path| rest.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.'));
    if let Some(rest) = below(DEV_LIB_WEB) {
        return !hidden(&rest);
    }
    DEV_WEB_PARENTS.iter().filter_map(|b| below(b)).any(|rest| {
        let n = rest.components().count();
        !hidden(&rest) && rest.components().take(n.saturating_sub(1)).any(|c| c.as_os_str() == "web")
    })
}

/// The bundleable ids of a closure.
pub fn bundleable(closure: &BTreeMap<String, Status>) -> BTreeMap<String, String> {
    closure
        .iter()
        .filter_map(|(id, st)| match st {
            Status::Bundle(f) => Some((id.clone(), f.clone())),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests;
