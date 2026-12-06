//! Carry-forward: files of the previous release's manifest that the new build lacks are copied in,
//! unlisted (no SRI entry, never carried again), only when their bytes match the listed sha256;
//! each bundle's names (`.js`, `.min.js`, their `.br`) as one set.

use crate::bundle::{self, BundleEntry, MANIFEST_FORMAT, Manifest};
use crate::error::Error;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// What carry-forward did for one theme/locale.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Carried {
    /// Files copied in.
    pub files: usize,
    pub bytes: u64,
    /// Files of the previous manifest the new build writes itself.
    pub produced: usize,
    /// Files of the previous manifest that were missing, unreadable, misnamed or changed.
    pub skipped: usize,
    /// Why nothing was carried (no previous folder, no or unreadable manifest).
    pub none: Option<String>,
    /// Bundles (manifest keys) whose bytes are those of the previous release.
    pub same: usize,
    /// Bundles both releases have, with different bytes: one of their source files, their module
    /// list or a behaviour switch changed.
    pub changed: Vec<String>,
    /// Bundles only the new release has.
    pub added: Vec<String>,
    /// Bundles only the previous release has.
    pub gone: Vec<String>,
}

/// Fills in how the bundles of `new` differ from those of `old`, by manifest key and sha256.
fn compare(old: &Manifest, new: &Manifest, c: &mut Carried) {
    let keyed = |m: &'_ Manifest| -> Vec<(String, String)> {
        std::iter::once(("core".to_string(), m.core.sha256.clone())).chain(m.handles.iter().map(|(k, e)| (k.clone(), e.sha256.clone()))).collect()
    };
    let before: std::collections::BTreeMap<String, String> = keyed(old).into_iter().collect();
    let mut left: BTreeSet<&String> = before.keys().collect();
    for (key, sha) in keyed(new) {
        match before.get(&key) {
            Some(s) if *s == sha => c.same += 1,
            Some(_) => c.changed.push(key.clone()),
            None => c.added.push(key.clone()),
        }
        left.remove(&key);
    }
    c.gone = left.into_iter().cloned().collect();
}

/// The previous release's static folder, checked: `None` when it does not exist (no carry).
/// Refuses a folder that resolves into the release being built or to its output folder.
pub fn previous_dir(previous: &Path, root: &Path, out_static: &Path) -> Result<Option<PathBuf>, Error> {
    let Ok(prev) = std::fs::canonicalize(previous) else { return Ok(None) };
    if !prev.is_dir() {
        return Ok(None);
    }
    let root = std::fs::canonicalize(root).map_err(|e| Error::input(root, e))?;
    let refuse = prev.starts_with(&root) || std::fs::canonicalize(out_static).is_ok_and(|o| o == prev);
    if refuse {
        return Err(Error::Usage(format!(
            "--previous {} resolves to the release being built ({}); carry-forward needs the previous release",
            previous.display(),
            prev.display()
        )));
    }
    Ok(Some(prev))
}

/// A bundle file name as the manifest writes it: one path segment, no hidden or parent names.
fn plain_name(f: &str) -> bool {
    !f.is_empty() && !f.starts_with('.') && f != "manifest.json" && f.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// The bytes of a previous-release file when it is a regular file (never through a symlink) whose
/// sha256 is the listed one.
fn intact(prev_dir: &Path, f: &str, sha256: &str) -> Option<Vec<u8>> {
    let p = prev_dir.join(f);
    if !std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_file()) {
        return None;
    }
    let data = std::fs::read(&p).ok()?;
    (bundle::sha256_hex(&data) == sha256).then_some(data)
}

/// Writes a new file; an existing name (also a symlink) is never written through.
fn create(dst: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    std::fs::OpenOptions::new().write(true).create_new(true).open(dst)?.write_all(data)
}

/// Copies into `new_dir` every bundle listed in `prev_dir/manifest.json` that `new` does not
/// list. A bundle's names (`.js`, `.min.js` and, when its entry lists them, the two `.br`) are
/// carried as one set or not at all: the page may request either name, and nginx serves the `.br`
/// in place of the `.js` it sits next to. A set whose write fails half-way is removed again.
pub fn carry(prev_dir: &Path, new_dir: &Path, new: &Manifest) -> Result<Carried, Error> {
    let mut c = Carried::default();
    let p = prev_dir.join("manifest.json");
    let Ok(text) = std::fs::read_to_string(&p) else {
        c.none = Some("no previous manifest".into());
        return Ok(c);
    };
    let old: Manifest = match serde_json::from_str(&text) {
        Ok(m) => m,
        Err(e) => {
            c.none = Some(format!("previous manifest unreadable: {e}"));
            return Ok(c);
        }
    };
    if old.format != MANIFEST_FORMAT {
        c.none = Some(format!("previous manifest format {}", old.format));
        return Ok(c);
    }
    compare(&old, new, &mut c);
    let produced: BTreeSet<String> = std::iter::once(&new.core).chain(new.handles.values()).flat_map(BundleEntry::names).collect();
    let mut seen = BTreeSet::new();
    for e in std::iter::once(&old.core).chain(old.handles.values()) {
        if !seen.insert(e.file.clone()) {
            continue;
        }
        let names = e.names();
        if names.iter().all(|f| produced.contains(f)) {
            c.produced += names.len();
            continue;
        }
        let want = |f: &str| if f.ends_with(".br") { e.br_sha256.clone().unwrap_or_default() } else { e.sha256.clone() };
        let ok = e.file != e.min_file && names.iter().all(|f| plain_name(f) && !produced.contains(f) && std::fs::symlink_metadata(new_dir.join(f)).is_err());
        let data: Option<Vec<Vec<u8>>> = if ok { names.iter().map(|f| intact(prev_dir, f, &want(f))).collect() } else { None };
        let Some(data) = data else {
            c.skipped += names.len();
            continue;
        };
        write_set(new_dir, &names, &data)?;
        c.files += names.len();
        c.bytes += data.iter().map(|d| d.len() as u64).sum::<u64>();
    }
    Ok(c)
}

/// Writes every name of one bundle, or none: a failed write removes the names written before it.
fn write_set(new_dir: &Path, names: &[String], data: &[Vec<u8>]) -> Result<(), Error> {
    for (i, f) in names.iter().enumerate() {
        let dst = new_dir.join(f);
        if let Err(err) = create(&dst, &data[i]) {
            for done in &names[..i] {
                let _ = std::fs::remove_file(new_dir.join(done));
            }
            return Err(Error::io(&dst, err));
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
