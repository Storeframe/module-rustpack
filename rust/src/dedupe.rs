//! One physical copy per area: equal files in the `rustpack/` folders of one release become
//! hardlinks to one inode; another filesystem keeps plain copies.

use crate::bundle;
use crate::error::Error;
use std::collections::{BTreeMap, HashMap};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// One regular file of a `rustpack/` folder.
#[derive(Debug, Clone)]
pub struct File {
    pub path: PathBuf,
    pub dev: u64,
    pub ino: u64,
    pub len: u64,
    pub sha256: String,
}

/// What `plan` decides for a file that is not the kept copy of its group.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Replace `path` by a hardlink to `to`.
    Link { path: PathBuf, to: PathBuf },
    /// Equal content on another filesystem: stays a plain copy.
    Copy { path: PathBuf },
}

/// What `area` did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub files: usize,
    /// Links made in this run.
    pub linked: usize,
    /// Equal files left as plain copies (other filesystem, or the link failed).
    pub copies: usize,
    /// Bytes of distinct inodes after the run, and the bytes all files would take as copies.
    pub unique_bytes: u64,
    pub total_bytes: u64,
}

/// Per group of equal content: on the filesystem with the most names, the inode with the most names
/// stays and every other name links to it; names on other filesystems keep their copies.
pub fn plan(files: &[File]) -> Vec<Step> {
    let mut groups: BTreeMap<(&str, u64), Vec<&File>> = BTreeMap::new();
    for f in files {
        groups.entry((f.sha256.as_str(), f.len)).or_default().push(f);
    }
    let mut steps = Vec::new();
    for members in groups.values() {
        // inode -> names, per filesystem
        let mut by_dev: BTreeMap<u64, BTreeMap<u64, Vec<&File>>> = BTreeMap::new();
        for f in members {
            by_dev.entry(f.dev).or_default().entry(f.ino).or_default().push(f);
        }
        let primary_dev = by_dev.iter().max_by(|a, b| count(a.1).cmp(&count(b.1)).then_with(|| first_path(b.1).cmp(&first_path(a.1)))).map(|(d, _)| *d);
        for (dev, inodes) in &by_dev {
            if Some(*dev) != primary_dev {
                for names in inodes.values() {
                    steps.extend(names.iter().map(|f| Step::Copy { path: f.path.clone() }));
                }
                continue;
            }
            let Some(keep) = inodes.values().max_by(|a, b| a.len().cmp(&b.len()).then_with(|| b[0].path.cmp(&a[0].path))).map(|names| names[0]) else {
                continue;
            };
            for names in inodes.values() {
                for f in names {
                    if f.ino != keep.ino {
                        steps.push(Step::Link { path: f.path.clone(), to: keep.path.clone() });
                    }
                }
            }
        }
    }
    steps
}

fn count(inodes: &BTreeMap<u64, Vec<&File>>) -> usize {
    inodes.values().map(Vec::len).sum()
}

fn first_path<'a>(inodes: &'a BTreeMap<u64, Vec<&File>>) -> Option<&'a Path> {
    inodes.values().flatten().map(|f| f.path.as_path()).min()
}

/// The regular files of `<area_dir>/<Vendor>/<theme>/<locale>/rustpack/`, hashed once per inode
/// (`hash` false: sha256 left empty, metadata only). An inode whose size no other inode has cannot
/// equal another file: it is not read, and its sha256 stays empty.
pub fn scan(area_dir: &Path, hash: bool) -> Result<Vec<File>, Error> {
    let mut out = scan_names(area_dir)?;
    if !hash {
        return Ok(out);
    }
    let mut inodes_of_len: HashMap<u64, std::collections::HashSet<(u64, u64)>> = HashMap::new();
    for f in &out {
        inodes_of_len.entry(f.len).or_default().insert((f.dev, f.ino));
    }
    let mut hashes: HashMap<(u64, u64), String> = HashMap::new();
    for f in &mut out {
        if inodes_of_len.get(&f.len).is_none_or(|inodes| inodes.len() < 2) {
            continue;
        }
        let key = (f.dev, f.ino);
        f.sha256 = if let Some(s) = hashes.get(&key) {
            s.clone()
        } else {
            let data = std::fs::read(&f.path).map_err(|e| Error::io(&f.path, e))?;
            let s = bundle::sha256_hex(&data);
            hashes.insert(key, s.clone());
            s
        };
    }
    Ok(out)
}

/// The regular files of every `rustpack/` folder of the area, in a fixed order, not read.
fn scan_names(area_dir: &Path) -> Result<Vec<File>, Error> {
    let mut out = Vec::new();
    for vendor in sorted_dirs(area_dir) {
        for theme in sorted_dirs(&vendor) {
            for locale in sorted_dirs(&theme) {
                let dir = locale.join("rustpack");
                if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_dir()) {
                    continue;
                }
                let mut names: Vec<PathBuf> = std::fs::read_dir(&dir).map_err(|e| Error::io(&dir, e))?.filter_map(Result::ok).map(|e| e.path()).collect();
                names.sort();
                for p in names {
                    let md = std::fs::symlink_metadata(&p).map_err(|e| Error::io(&p, e))?;
                    if !md.file_type().is_file() {
                        continue;
                    }
                    out.push(File { path: p, dev: md.dev(), ino: md.ino(), len: md.len(), sha256: String::new() });
                }
            }
        }
    }
    Ok(out)
}

/// The real `rustpack/` folders below `<area_dir>/<Vendor>/<theme>/<locale>/` (symlinks not followed).
pub fn rustpack_dirs(area_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for vendor in sorted_dirs(area_dir) {
        for theme in sorted_dirs(&vendor) {
            for locale in sorted_dirs(&theme) {
                let dir = locale.join("rustpack");
                if std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_dir()) {
                    out.push(dir);
                }
            }
        }
    }
    out
}

fn sorted_dirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<PathBuf> = rd.filter_map(Result::ok).filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect();
    v.sort();
    v
}

/// Replaces `path` by a hardlink to `to` (link beside it, rename over it); on failure the copy stays.
fn link(path: &Path, to: &Path) -> bool {
    let Some(name) = path.file_name() else { return false };
    let tmp = path.with_file_name(format!(".{}.rplink-{}", name.to_string_lossy(), std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    if std::fs::hard_link(to, &tmp).is_err() {
        return false;
    }
    if std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    true
}

/// Dedupes every `rustpack/` folder of the area. Safe to run again: linked names are left alone.
pub fn area(area_dir: &Path) -> Result<Report, Error> {
    let files = scan(area_dir, true)?;
    let mut r = Report { files: files.len(), ..Report::default() };
    for step in plan(&files) {
        match step {
            Step::Link { path, to } => {
                if link(&path, &to) {
                    r.linked += 1;
                } else {
                    r.copies += 1;
                }
            }
            Step::Copy { .. } => r.copies += 1,
        }
    }
    let mut seen = std::collections::HashSet::new();
    for f in scan(area_dir, false)? {
        r.total_bytes += f.len;
        if seen.insert((f.dev, f.ino)) {
            r.unique_bytes += f.len;
        }
    }
    Ok(r)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
