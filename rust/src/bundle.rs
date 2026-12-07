//! Writing the bundles of one theme/locale: anonymous `define(` gets its id, strict or helper files are
//! wrapped to keep their scope, templates become `define('text!…')` modules, each file gets a brotli
//! `.br` next to it, and the spec's build checks run before the folder appears.

use crate::carry::{self, Carried};
use crate::error::Error;
use crate::features::Features;
use crate::graph::Graph;
use crate::jsfile::{self, Shape};
use crate::timing::Phase;
use crate::transform::Outcome;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Manifest format this binary writes.
pub const MANIFEST_FORMAT: u32 = 1;

/// One written bundle.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleEntry {
    /// `<name>.<hash>.js`; the same content is also linked as `<name>.<hash>.min.js`.
    pub file: String,
    pub min_file: String,
    pub sha256: String,
    pub bytes: usize,
    /// Module ids, `text!` template ids included.
    pub modules: Vec<String>,
    /// Id → URL path below the theme folder (no `.js`/`.min.js`), only for ids whose file is not
    /// `<id>.js`: a module reached through a `paths` prefix. The browser fallback loads these ids
    /// from that path when the bundle fails.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub paths: BTreeMap<String, String>,
    /// sha256 of `<file>.br` (also linked as `<min_file>.br`), brotli quality 11; absent in
    /// manifests written before 0.4.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub br_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub br_bytes: Option<usize>,
}

/// `dev-sources.json`, next to the manifest, written in developer mode (`--dev-symlinks`) only:
/// every deployed file the build examined for this theme/locale, each once, sorted by path, so
/// that a changed, deleted or restored file can be noticed without hashing. That is every file a
/// bundle was made from, and every file kept out of the bundles by what it holds (its shape, its
/// size, a behaviour feature's proof): restoring such a file must be noticed too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevSources {
    pub format: u32,
    pub files: Vec<DevSource>,
}

/// One examined file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevSource {
    /// The deployed file below the theme/locale folder (`.js`, `.min.js` or `.html`).
    pub path: String,
    pub size: u64,
    /// Modification time, unix seconds.
    pub mtime: i64,
}

/// The developer-mode file list's name.
pub const DEV_SOURCES_FILE: &str = "dev-sources.json";

/// The `dev-sources.json` of `graph`: the files of `bundled` (the bundles' modules) and the files
/// the graph examined (`Graph::examined_files`). Each file is looked at (`stat`) before its bytes
/// are read and compared with what the graph read, so the recorded size and time are never newer
/// than the bytes the build used.
pub fn dev_sources<'b>(graph: &Graph, bundled: impl IntoIterator<Item = &'b String>) -> Result<DevSources, Error> {
    use std::os::unix::fs::MetadataExt as _;
    let mut all: BTreeSet<String> = graph.examined_files().into_iter().collect();
    all.extend(bundled.into_iter().cloned());
    let files = all
        .into_iter()
        .map(|file| {
            let p = graph.dir.join(&file);
            let md = std::fs::metadata(&p).map_err(|e| Error::input(&p, e))?;
            let data = std::fs::read(&p).map_err(|e| Error::input(&p, e))?;
            if graph.content_sha(&file) != Some(sha256(&data)) {
                return Err(Error::Check(format!("{file}: a source file changed while building")));
            }
            Ok(DevSource { path: file, size: md.len(), mtime: md.mtime() })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(DevSources { format: MANIFEST_FORMAT, files })
}

impl BundleEntry {
    /// Every name this bundle is written under.
    pub fn names(&self) -> Vec<String> {
        let mut v = vec![self.file.clone(), self.min_file.clone()];
        if self.br_sha256.is_some() {
            v.push(format!("{}.br", self.file));
            v.push(format!("{}.br", self.min_file));
        }
        v
    }
}

/// A hashed file the page depends on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileHash {
    pub file: String,
    pub sha256: String,
}

/// `manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    pub binary_version: String,
    pub area: String,
    pub theme: String,
    pub locale: String,
    pub deployed_version: String,
    pub requirejs: FileHash,
    pub inputs: Vec<FileHash>,
    pub core: BundleEntry,
    pub handles: BTreeMap<String, BundleEntry>,
    /// The build flags this manifest was written with (absent before 0.4.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub features: Option<Features>,
    /// The admin behaviour features: per switch, whether it was on, applied, on which sources and
    /// in which bundles (absent before 0.5.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transforms: Option<BTreeMap<String, Outcome>>,
}

/// `index.json`, the per-deploy file the browser's idle prefetch reads instead of the manifest:
/// the deploy version and the bundle names (file name without `.js`) of this area, theme and locale.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Index {
    pub format: u32,
    pub deployed_version: String,
    pub core: String,
    pub handles: BTreeMap<String, String>,
}

/// `skip.json`: what `rustpack/` holds, alone, for a theme and locale that gets no bundles.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Skip {
    pub format: u32,
    pub deployed_version: String,
    /// A fixed word, never free text (`SKIP_NO_REQUIREJS`).
    pub reason: String,
}

/// The theme's pages do not load `RequireJS`.
pub const SKIP_NO_REQUIREJS: &str = "no-requirejs";

/// Replaces `rustpack/` under `out_dir` by a folder that holds only `skip.json`.
pub fn write_skip(out_dir: &Path, deployed_version: &str, reason: &str) -> Result<(), Error> {
    let target = out_dir.join("rustpack");
    remove(&target)?;
    std::fs::create_dir_all(&target).map_err(|e| Error::io(&target, e))?;
    let skip = Skip { format: MANIFEST_FORMAT, deployed_version: deployed_version.to_string(), reason: reason.to_string() };
    let text = serde_json::to_string_pretty(&skip).map_err(|e| Error::Check(e.to_string()))?;
    write(&target.join("skip.json"), text.as_bytes())
}

/// The skip marker of a `rustpack/` folder, when it has one.
pub fn read_skip(dir: &Path) -> Option<Skip> {
    serde_json::from_str(&std::fs::read_to_string(dir.join("skip.json")).ok()?).ok()
}

/// The V8 compile hint: every function of the file is compiled eagerly (Chrome 136+). Core only.
pub const COMPILE_HINT: &str = "//# allFunctionsCalledOnLoad\n";

/// The credit every bundle carries, after the compile hint where there is one (the browser reads the
/// hint at the top of the file). "Bundled by": the code below it is the work of others.
/// `/*!` is the mark minifiers keep.
pub const CREDIT: &str = "/*! Bundled by Rustpack, architected by Laurentius Judhianto | github.com/Storeframe/module-rustpack */\n";

pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut s = String::with_capacity(64);
    for b in sha256(data) {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// `define('<id>', function(){return "<template>";})`: what Magento's `text` plugin would return,
/// the file's text (a leading BOM dropped, as `XMLHttpRequest` decoding does).
fn template_piece(id: &str, path: &Path) -> Result<String, Error> {
    let raw = std::fs::read(path).map_err(|e| Error::input(path, e))?;
    let text = String::from_utf8(raw).map_err(|_| Error::Check(format!("{id}: {} is not UTF-8", path.display())))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let name = serde_json::to_string(id).map_err(|e| Error::Check(e.to_string()))?;
    let body = serde_json::to_string(text).map_err(|e| Error::Check(e.to_string()))?.replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029");
    Ok(format!("define({name},function(){{return {body};}});\n"))
}

/// The bundle text for `modules` (id → file below the folder): the credit, then the ids in sorted
/// order; `hint` puts the compile hint first; `edited` holds a behaviour feature's source of an id, used in place of
/// its file. A file whose code must keep its own scope (a `'use strict'` prologue, helper
/// declarations) is wrapped in a function called with the script's `this`.
pub fn render(graph: &Graph, modules: &BTreeMap<String, String>, hint: bool, edited: &HashMap<String, String>) -> Result<String, Error> {
    let mut out = String::new();
    if hint {
        out.push_str(COMPILE_HINT);
    }
    out.push_str(CREDIT);
    for (id, file) in modules {
        let path = graph.dir.join(file);
        if id.contains('!') {
            out.push_str(&crate::timing::time(Phase::Render, || template_piece(id, &path))?);
            continue;
        }
        let src = match edited.get(id) {
            Some(s) => s.clone(),
            None => crate::timing::time(Phase::Read, || std::fs::read_to_string(&path)).map_err(|e| Error::input(&path, e))?,
        };
        let _t = crate::timing::span(Phase::Render);
        let Some(info) = graph.info(file) else { return Err(Error::Check(format!("{id}: {file} was not analyzed"))) };
        let check = jsfile::analyzed(&src);
        if check.shape != info.shape {
            return Err(Error::Check(format!("{id}: {file} changed while building")));
        }
        let (insert_at, wrap) = match &info.shape {
            Shape::Anonymous { insert_at, strict } => (Some(*insert_at), *strict),
            Shape::Named(n) if n == id => (None, info.strict),
            Shape::Wrapped { helpers, insert_at, name, strict } if name.as_ref().is_none_or(|n| n == id) => (*insert_at, *helpers || *strict),
            _ => return Err(Error::Check(format!("{id}: {file} cannot be bundled under this id"))),
        };
        let body = match insert_at {
            Some(at) => {
                let name = serde_json::to_string(id).map_err(|e| Error::Check(e.to_string()))?;
                format!("{}{name},{}", &src[..at], &src[at..])
            }
            None => src,
        };
        if wrap {
            out.push_str("(function(){\n");
            out.push_str(&body);
            out.push_str("\n}).call(this);\n");
        } else {
            out.push_str(&body);
            out.push_str("\n;\n");
        }
    }
    Ok(out)
}

/// The written form of one bundle, checked: parses as a whole and holds exactly one named
/// `define` per module, in the same order.
#[cfg(test)]
pub fn checked(name: &str, text: &str, modules: &BTreeMap<String, String>) -> Result<BundleEntry, Error> {
    Ok(entry(name, &check_text(name, text, modules)?))
}

fn check_text(name: &str, text: &str, modules: &BTreeMap<String, String>) -> Result<Checked, Error> {
    let names = crate::timing::time(Phase::Check, || jsfile::bundle_defines(text)).map_err(|e| Error::Check(format!("{name}: {e}")))?;
    let want: Vec<&String> = modules.keys().collect();
    if names.len() != want.len() || names.iter().zip(&want).any(|(a, b)| a != *b) {
        return Err(Error::Check(format!("{name}: {} defines for {} modules", names.len(), want.len())));
    }
    let sha = crate::timing::time(Phase::Hash, || sha256_hex(text.as_bytes()));
    Ok(Checked { sha256: sha, bytes: text.len(), modules: names })
}

/// A bundle text that passed `checked`: its sha256, its length and its module names.
#[derive(Debug)]
struct Checked {
    sha256: String,
    bytes: usize,
    modules: Vec<String>,
}

/// The manifest entry of the checked text `c` written under bundle name `name`.
fn entry(name: &str, c: &Checked) -> BundleEntry {
    BundleEntry {
        file: format!("{name}.{}.js", &c.sha256[..16]),
        min_file: format!("{name}.{}.min.js", &c.sha256[..16]),
        sha256: c.sha256.clone(),
        bytes: c.bytes,
        modules: c.modules.clone(),
        paths: BTreeMap::new(),
        br_sha256: None,
        br_bytes: None,
    }
}

/// The ids of `modules` whose URL path (file minus the extension the min resolver adds) is not the
/// id. Templates are left out: the fallback hands them back to the `text` plugin.
pub fn url_paths(modules: &BTreeMap<String, String>, minify: bool) -> BTreeMap<String, String> {
    let ext = if minify { ".min.js" } else { ".js" };
    modules
        .iter()
        .filter(|(id, _)| !id.contains('!'))
        .filter_map(|(id, file)| {
            let path = file.strip_suffix(ext).unwrap_or(file);
            (path != id).then(|| (id.clone(), path.to_string()))
        })
        .collect()
}

/// Brotli quality 11 (window 22) of `data`, checked by decompressing it again.
pub fn brotli11(data: &[u8]) -> Result<Vec<u8>, Error> {
    let params = brotli::enc::BrotliEncoderParams { quality: 11, lgwin: 22, ..Default::default() };
    let mut out = Vec::with_capacity(data.len() / 4);
    brotli::BrotliCompress(&mut &data[..], &mut out, &params).map_err(|e| Error::Check(format!("brotli: {e}")))?;
    if unbrotli(&out, data.len()).as_deref() != Some(data) {
        return Err(Error::Check("brotli output does not decompress to its input".into()));
    }
    Ok(out)
}

/// The decompressed bytes, or `None` when `data` is not a brotli stream or holds more than `max`
/// bytes (a `.br` from an earlier folder is untrusted: decompressing stops one byte past `max`).
pub fn unbrotli(data: &[u8], max: usize) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let mut out = Vec::new();
    brotli::Decompressor::new(data, 4096).take(max as u64 + 1).read_to_end(&mut out).ok()?;
    (out.len() <= max).then_some(out)
}

/// What this run already worked out, by content. The locale folders of a theme hold the same JS
/// files, and so do most themes of an area: a bundle text is put together, parsed, hashed,
/// compressed and written once, and every further folder that needs the same bytes gets a hardlink.
#[derive(Default)]
pub struct Seen {
    /// What a bundle is made from (`Build::recipe`) → the checked text it gives.
    texts: std::sync::Mutex<HashMap<[u8; 32], std::sync::Arc<Checked>>>,
    /// sha256 of an uncompressed bundle → its `.br` bytes.
    br: std::sync::Mutex<HashMap<String, std::sync::Arc<Vec<u8>>>>,
    /// sha256 of a file's bytes → a finished file of this run that holds them.
    files: std::sync::Mutex<HashMap<String, PathBuf>>,
    /// Bundles compressed in this run, and bundles whose `.br` came from an earlier folder.
    compressed: std::sync::atomic::AtomicUsize,
    taken: std::sync::atomic::AtomicUsize,
}

impl Seen {
    fn br(&self, sha: &str) -> Option<std::sync::Arc<Vec<u8>>> {
        self.br.lock().ok().and_then(|c| c.get(sha).cloned())
    }

    fn file(&self, sha: &str) -> Option<PathBuf> {
        self.files.lock().ok().and_then(|c| c.get(sha).cloned())
    }

    /// (distinct bundles compressed in this run, distinct bundles whose `.br` an earlier folder had)
    pub fn brotli_counts(&self) -> (usize, usize) {
        use std::sync::atomic::Ordering::Relaxed;
        (self.compressed.load(Relaxed), self.taken.load(Relaxed))
    }
}

/// Where earlier `.br` files may be found again (the previous release, the area's other
/// `rustpack/` folders written in this deploy). A file is taken only when it decompresses to bytes
/// with the bundle's sha256.
pub struct BrReuse<'c> {
    pub cache: &'c Seen,
    pub dirs: Vec<PathBuf>,
}

impl BrReuse<'_> {
    fn get(&self, file: &str, text: &[u8], sha: &str) -> Result<std::sync::Arc<Vec<u8>>, Error> {
        let _t = crate::timing::span(Phase::Compress);
        if let Some(b) = self.cache.br(sha) {
            return Ok(b);
        }
        let found = self.dirs.iter().find_map(|d| {
            let p = d.join(format!("{file}.br"));
            if !std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_file()) {
                return None;
            }
            let data = std::fs::read(&p).ok()?;
            unbrotli(&data, text.len()).is_some_and(|u| sha256_hex(&u) == sha).then_some(data)
        });
        let counter = if found.is_some() { &self.cache.taken } else { &self.cache.compressed };
        counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let br = std::sync::Arc::new(match found {
            Some(b) => b,
            None => brotli11(text)?,
        });
        if let Ok(mut c) = self.cache.br.lock() {
            c.insert(sha.to_string(), br.clone());
        }
        Ok(br)
    }
}

/// Input describing one theme/locale build.
pub struct Build<'g> {
    pub graph: &'g Graph,
    pub area: String,
    pub theme: String,
    pub locale: String,
    pub deployed_version: String,
    pub core: BTreeMap<String, String>,
    pub handles: BTreeMap<String, BTreeMap<String, String>>,
    pub out_dir: PathBuf,
    /// The previous release's `rustpack/` folder of the same area, theme and locale (carry-forward).
    pub previous: Option<PathBuf>,
    pub features: Features,
    /// Edited sources and the record of the behaviour features (`transform::plan`).
    pub transforms: &'g crate::transform::Plan,
    pub br: BrReuse<'g>,
    pub threads: usize,
}

fn file_hash(dir: &Path, rel: &str) -> Result<FileHash, Error> {
    let p = dir.join(rel);
    let data = std::fs::read(&p).map_err(|e| Error::input(&p, e))?;
    Ok(FileHash { file: rel.to_string(), sha256: sha256_hex(&data) })
}

/// Writes a new file; an existing name (also a symlink) is an error, never written through.
fn write(path: &Path, data: &[u8]) -> Result<(), Error> {
    use std::io::Write as _;
    std::fs::OpenOptions::new().write(true).create_new(true).open(path).and_then(|mut f| f.write_all(data)).map_err(|e| Error::io(path, e))
}

/// A second name for a file just written: a hardlink, or a copy where links fail.
fn twin(from: &Path, to: &Path, data: &[u8]) -> Result<(), Error> {
    if std::fs::hard_link(from, to).is_ok() {
        return Ok(());
    }
    write(to, data)
}

/// Removes `path` whatever it is; a symlink is removed itself, never followed.
fn remove(path: &Path) -> Result<(), Error> {
    let r = match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => Err(e),
        Ok(m) if m.file_type().is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
    };
    r.map_err(|e| Error::io(path, e))
}

/// What the name of a folder being built starts with, next to `rustpack/`; the process id follows.
const TMP_PREFIX: &str = "rustpack.tmp-";
/// What the name of the folder being replaced starts with during the swap; the process id follows.
const OLD_PREFIX: &str = "rustpack.old-";

/// Removes the temporary folders in `out_dir` that a killed run left behind: those whose process
/// no longer runs. A folder of a live process is another build at work and is left alone, and so is
/// every folder where `/proc` cannot tell. Nothing reads these folders, so a failure here is not one
/// of the build.
fn sweep_leftovers(out_dir: &Path) {
    let procs = Path::new("/proc");
    if !procs.join("self").exists() {
        return;
    }
    let Ok(rd) = std::fs::read_dir(out_dir) else { return };
    for e in rd.filter_map(Result::ok) {
        let name = e.file_name();
        let name = name.to_string_lossy();
        let Some(pid) = name.strip_prefix(TMP_PREFIX).or_else(|| name.strip_prefix(OLD_PREFIX)) else { continue };
        if !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()) && !procs.join(pid).exists() {
            let _ = remove(&e.path());
        }
    }
}

/// Puts the finished folder `tmp` in the place of `target`. The folder that was there is moved to
/// `old` first and removed only once the new one has its name, so at every moment one whole folder
/// exists; when the new one cannot be moved in, the earlier one gets its name back.
fn swap_in(tmp: &Path, target: &Path, old: &Path) -> Result<(), Error> {
    remove(old)?;
    let had = match std::fs::rename(target, old) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(Error::io(target, e)),
    };
    if let Err(e) = std::fs::rename(tmp, target) {
        if had {
            let _ = std::fs::rename(old, target);
        }
        return Err(Error::io(target, e));
    }
    // the new folder is in place; a leftover of the earlier one is swept by the next run
    let _ = remove(old);
    Ok(())
}

/// One bundle before it is written. `text` is missing when this run already put the same bundle
/// together (`Seen::texts`); it is made again only when its bytes are needed after all.
struct Piece<'b> {
    key: Option<String>,
    mods: &'b BTreeMap<String, String>,
    entry: BundleEntry,
    text: Option<String>,
}

impl Build<'_> {
    /// Writes `rustpack/` for this theme/locale, with the previous release's files carried in. The
    /// folder is built under a temporary name and swapped in whole. When the build fails the folder
    /// does not exist: an earlier one would describe sources that no longer pass. When only the swap
    /// fails the earlier folder is put back.
    pub fn run(&self) -> Result<(Manifest, Carried), Error> {
        let target = self.out_dir.join("rustpack");
        let tmp = self.out_dir.join(format!("{TMP_PREFIX}{}", std::process::id()));
        std::fs::create_dir_all(&self.out_dir).map_err(|e| Error::io(&self.out_dir, e))?;
        sweep_leftovers(&self.out_dir);
        let built = remove(&tmp).and_then(|()| self.write_into(&tmp));
        let Ok(built) = built else {
            let _ = remove(&tmp);
            let _ = remove(&target);
            return built;
        };
        if let Err(e) = swap_in(&tmp, &target, &self.out_dir.join(format!("{OLD_PREFIX}{}", std::process::id()))) {
            let _ = remove(&tmp);
            return Err(e);
        }
        self.remember(&target, &built.0);
        Ok(built)
    }

    /// Notes the finished files of this folder, so that a later folder of this run that needs the
    /// same bytes links to them.
    fn remember(&self, target: &Path, m: &Manifest) {
        let Ok(mut files) = self.br.cache.files.lock() else { return };
        for e in std::iter::once(&m.core).chain(m.handles.values()) {
            files.entry(e.sha256.clone()).or_insert_with(|| target.join(&e.file));
            if let Some(br) = &e.br_sha256 {
                files.entry(br.clone()).or_insert_with(|| target.join(format!("{}.br", e.file)));
            }
        }
    }

    /// Whether the bundle of manifest key `key` starts with the compile hint (core only).
    fn hint(&self, key: Option<&String>) -> bool {
        key.is_none() && self.features.preload
    }

    /// What the text of a bundle is made from, as one hash: the compile hint, and per module its id
    /// and the sha256 of its source (a behaviour feature's edited source, or else the file as the
    /// graph read it). Equal recipes give equal texts. `None` when a file cannot be read.
    fn recipe(&self, mods: &BTreeMap<String, String>, hint: bool) -> Option<[u8; 32]> {
        let mut h = Sha256::new();
        h.update([u8::from(hint)]);
        for (id, file) in mods {
            h.update((id.len() as u64).to_le_bytes());
            h.update(id.as_bytes());
            if let Some(edited) = self.transforms.sources.get(id).filter(|_| !id.contains('!')) {
                h.update([1]);
                h.update(sha256(edited.as_bytes()));
            } else {
                h.update([0]);
                h.update(self.graph.content_sha(file)?);
            }
        }
        Some(h.finalize().into())
    }

    fn piece<'b>(&self, key: Option<&String>, name: &str, mods: &'b BTreeMap<String, String>) -> Result<Piece<'b>, Error> {
        let hint = self.hint(key);
        let recipe = crate::timing::time(Phase::Hash, || self.recipe(mods, hint));
        let known = recipe.and_then(|r| self.br.cache.texts.lock().ok().and_then(|t| t.get(&r).cloned())).filter(|c| c.modules.iter().eq(mods.keys()));
        let (checked, text) = if let Some(c) = known {
            (c, None)
        } else {
            let text = render(self.graph, mods, hint, &self.transforms.sources)?;
            let c = std::sync::Arc::new(check_text(name, &text, mods)?);
            if let (Some(r), Ok(mut texts)) = (recipe, self.br.cache.texts.lock()) {
                texts.insert(r, c.clone());
            }
            (c, Some(text))
        };
        let mut entry = entry(name, &checked);
        entry.paths = url_paths(mods, self.graph.resolver.minify);
        Ok(Piece { key: key.cloned(), mods, entry, text })
    }

    /// The text of a piece; one that came from `Seen::texts` is put together now and must give the
    /// same sha256.
    fn text<'p>(&self, p: &'p Piece<'_>) -> Result<std::borrow::Cow<'p, str>, Error> {
        if let Some(t) = &p.text {
            return Ok(std::borrow::Cow::Borrowed(t));
        }
        let text = render(self.graph, p.mods, self.hint(p.key.as_ref()), &self.transforms.sources)?;
        if sha256_hex(text.as_bytes()) != p.entry.sha256 {
            return Err(Error::Check(format!("{}: a source file changed while building", p.entry.file)));
        }
        Ok(std::borrow::Cow::Owned(text))
    }

    /// The `.br` of every piece, compressed on `threads` threads where no earlier copy exists.
    fn compress(&self, pieces: &mut [Piece<'_>]) -> Result<Vec<std::sync::Arc<Vec<u8>>>, Error> {
        let made = crate::par::map(self.threads, pieces, |p| match self.br.cache.br(&p.entry.sha256) {
            Some(br) => Ok(br),
            None => self.br.get(&p.entry.file, self.text(p)?.as_bytes(), &p.entry.sha256),
        })
        .ok_or_else(|| Error::Check("brotli thread failed".into()))?;
        let out = made.into_iter().collect::<Result<Vec<_>, Error>>()?;
        let _t = crate::timing::span(Phase::Hash);
        for (p, br) in pieces.iter_mut().zip(&out) {
            p.entry.br_sha256 = Some(sha256_hex(br));
            p.entry.br_bytes = Some(br.len());
        }
        Ok(out)
    }

    /// Puts one file into `dir` under its two names: as hardlinks to the file of this run that
    /// already holds the bytes with this sha256 (noted in `linked`), or else as a new file made
    /// from `data`.
    fn place<'d>(
        &self,
        dir: &Path,
        names: (&str, &str),
        sha: &str,
        linked: &mut HashMap<String, PathBuf>,
        data: impl FnOnce() -> Result<std::borrow::Cow<'d, [u8]>, Error>,
    ) -> Result<(), Error> {
        let (first, second) = (dir.join(names.0), dir.join(names.1));
        if let Some(earlier) = self.br.cache.file(sha)
            && std::fs::hard_link(&earlier, &first).is_ok()
        {
            linked.insert(names.0.to_string(), earlier);
            return if std::fs::hard_link(&first, &second).is_ok() { Ok(()) } else { write(&second, &data()?) };
        }
        let data = data()?;
        write(&first, &data)?;
        twin(&first, &second, &data)
    }

    fn write_into(&self, dir: &Path) -> Result<(Manifest, Carried), Error> {
        let core_ids: BTreeSet<&String> = self.core.keys().collect();
        for (h, mods) in &self.handles {
            if let Some(id) = mods.keys().find(|id| core_ids.contains(id)) {
                return Err(Error::Check(format!("{id} is in core and in {h}")));
            }
        }
        std::fs::create_dir(dir).map_err(|e| Error::io(dir, e))?;
        let mut wanted: Vec<(Option<&String>, &str, &BTreeMap<String, String>)> = vec![(None, "core", &self.core)];
        wanted.extend(self.handles.iter().filter(|(_, mods)| !mods.is_empty()).map(|(h, mods)| (Some(h), h.as_str(), mods)));
        let mut pieces = crate::par::map(self.threads, &wanted, |(key, name, mods)| self.piece(*key, name, mods))
            .ok_or_else(|| Error::Check("bundle thread failed".into()))?
            .into_iter()
            .collect::<Result<Vec<_>, Error>>()?;
        let brs = self.compress(&mut pieces)?;
        let writing = crate::timing::span(Phase::Write);
        let mut linked = HashMap::new();
        for (p, br) in pieces.iter().zip(&brs) {
            let e = &p.entry;
            self.place(dir, (&e.file, &e.min_file), &e.sha256, &mut linked, || {
                Ok(match self.text(p)? {
                    std::borrow::Cow::Borrowed(t) => std::borrow::Cow::Borrowed(t.as_bytes()),
                    std::borrow::Cow::Owned(t) => std::borrow::Cow::Owned(t.into_bytes()),
                })
            })?;
            let (br_file, br_min) = (format!("{}.br", e.file), format!("{}.br", e.min_file));
            let br_sha = e.br_sha256.as_deref().unwrap_or_default();
            self.place(dir, (&br_file, &br_min), br_sha, &mut linked, || Ok(std::borrow::Cow::Borrowed(br.as_slice())))?;
        }
        drop(writing);
        let mut core = None;
        let mut handles = BTreeMap::new();
        for p in pieces {
            match p.key {
                None => core = Some(p.entry),
                Some(k) => {
                    handles.insert(k, p.entry);
                }
            }
        }
        let core = core.ok_or_else(|| Error::Check("no core bundle".into()))?;
        let requirejs = if self.graph.resolver.minify { "requirejs/require.min.js" } else { "requirejs/require.js" };
        let rc = if self.graph.resolver.minify { "requirejs-config.min.js" } else { "requirejs-config.js" };
        let manifest = Manifest {
            format: MANIFEST_FORMAT,
            binary_version: env!("CARGO_PKG_VERSION").to_string(),
            area: self.area.clone(),
            theme: self.theme.clone(),
            locale: self.locale.clone(),
            deployed_version: self.deployed_version.clone(),
            requirejs: file_hash(&self.graph.dir, requirejs)?,
            inputs: vec![file_hash(&self.graph.dir, rc)?],
            core,
            handles,
            features: Some(self.features),
            transforms: Some(self.transforms.applied.clone()),
        };
        crate::timing::time(Phase::Verify, || verify_placed(dir, &manifest, &linked))?;
        let carried = match &self.previous {
            Some(prev) => crate::timing::time(Phase::Carry, || carry::carry(prev, dir, &manifest))?,
            None => Carried { none: Some("no previous release".into()), ..Carried::default() },
        };
        if self.features.idle_prefetch {
            let stem = |e: &BundleEntry| e.file.strip_suffix(".js").unwrap_or(&e.file).to_string();
            let index = Index {
                format: MANIFEST_FORMAT,
                deployed_version: manifest.deployed_version.clone(),
                core: stem(&manifest.core),
                handles: manifest.handles.iter().map(|(h, e)| (h.clone(), stem(e))).collect(),
            };
            let json = serde_json::to_vec(&index).map_err(|e| Error::Check(e.to_string()))?;
            write(&dir.join(INDEX_FILE), &json)?;
        }
        if self.graph.dev_links() {
            let list = crate::timing::time(Phase::Hash, || {
                let handles = self.handles.values().flat_map(BTreeMap::values);
                dev_sources(self.graph, self.core.values().chain(handles))
            })?;
            let json = serde_json::to_vec(&list).map_err(|e| Error::Check(e.to_string()))?;
            write(&dir.join(DEV_SOURCES_FILE), &json)?;
        }
        let json = serde_json::to_vec_pretty(&manifest).map_err(|e| Error::Check(e.to_string()))?;
        write(&dir.join("manifest.json"), &json)?;
        Ok((manifest, carried))
    }
}

/// The idle prefetch's per-deploy index, next to the manifest.
pub const INDEX_FILE: &str = "index.json";

/// Every listed file exists with its listed sha256 (`.js` and `.min.js`; the two `.br` names when
/// the entry lists them). A name that is a hardlink of a file already checked is not read again.
pub fn verify(dir: &Path, m: &Manifest) -> Result<(), Error> {
    verify_placed(dir, m, &HashMap::new())
}

/// The device and inode of a regular file.
fn inode(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(path).ok().filter(std::fs::Metadata::is_file).map(|m| (m.dev(), m.ino()))
}

/// `verify` for a folder this run just wrote. `linked`: name → the file of an earlier folder of
/// this run it was hardlinked from; that file was read back and hashed when its folder was
/// written, so a name that still is the same file as it holds the bytes the manifest lists.
fn verify_placed(dir: &Path, m: &Manifest, linked: &HashMap<String, PathBuf>) -> Result<(), Error> {
    // inode → the sha256 its bytes were found to have
    let mut good: HashMap<(u64, u64), String> = HashMap::new();
    for e in std::iter::once(&m.core).chain(m.handles.values()) {
        for f in e.names() {
            let want = if f.ends_with(".br") { e.br_sha256.as_deref().unwrap_or_default() } else { e.sha256.as_str() };
            let p = dir.join(&f);
            let id = inode(&p);
            if let Some(id) = id {
                if good.get(&id).is_some_and(|sha| sha == want) {
                    continue;
                }
                if linked.get(&f).and_then(|earlier| inode(earlier)) == Some(id) {
                    good.insert(id, want.to_string());
                    continue;
                }
            }
            let data = std::fs::read(&p).map_err(|err| Error::Check(format!("{}: {err}", p.display())))?;
            if sha256_hex(&data) != want {
                return Err(Error::Check(format!("{f}: sha256 differs from the manifest")));
            }
            if let Some(id) = id {
                good.insert(id, want.to_string());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
