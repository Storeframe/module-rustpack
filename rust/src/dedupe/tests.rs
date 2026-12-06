use super::*;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rustpack-dedupe-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn put(area: &Path, ctx: &str, name: &str, body: &str) -> PathBuf {
    let dir = area.join(ctx).join("rustpack");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    p
}

fn ino(p: &Path) -> u64 {
    std::fs::metadata(p).unwrap().ino()
}

#[test]
fn equal_files_across_locales_and_themes_become_one_inode() {
    let area = tmp("links");
    let a = put(&area, "V/one/en_US", "core.1.js", "same");
    let a_min = put(&area, "V/one/en_US", "core.1.min.js", "same");
    let b = put(&area, "V/one/nl_NL", "core.1.js", "same");
    let c = put(&area, "W/two/de_DE", "core.1.js", "same");
    let m1 = put(&area, "V/one/en_US", "manifest.json", "{\"locale\":\"en_US\"}");
    let m2 = put(&area, "V/one/nl_NL", "manifest.json", "{\"locale\":\"nl_NL\"}");
    let other = put(&area, "V/one/nl_NL", "page.2.js", "different");
    let r = area_dedupe(&area);
    assert_eq!(r.linked, 3, "{r:?}");
    assert_eq!(r.copies, 0);
    assert_eq!(ino(&a), ino(&b));
    assert_eq!(ino(&a), ino(&c));
    assert_eq!(ino(&a), ino(&a_min), ".min.js is the same bytes");
    assert_ne!(ino(&m1), ino(&m2), "manifests differ per locale");
    assert_ne!(ino(&other), ino(&a));
    assert_eq!(std::fs::read_to_string(&c).unwrap(), "same");
    let man = std::fs::metadata(&m1).unwrap().len() + std::fs::metadata(&m2).unwrap().len();
    assert_eq!(r.unique_bytes, 4 + 9 + man);
    assert_eq!(r.total_bytes, 4 * 4 + 9 + man);
    // a second run changes nothing
    let again = area_dedupe(&area);
    assert_eq!((again.linked, again.copies, again.unique_bytes), (0, 0, r.unique_bytes));
    // no temp names left behind
    let left: Vec<_> =
        std::fs::read_dir(area.join("V/one/en_US/rustpack")).unwrap().filter_map(Result::ok).filter(|e| e.file_name().to_string_lossy().contains("rplink")).collect();
    assert!(left.is_empty());
    let _ = std::fs::remove_dir_all(area);
}

fn area_dedupe(area: &Path) -> Report {
    super::area(area).unwrap()
}

fn f(path: &str, dev: u64, ino: u64, sha: &str) -> File {
    File { path: PathBuf::from(path), dev, ino, len: 1, sha256: sha.into() }
}

#[test]
fn plan_keeps_the_most_linked_inode_and_copies_across_filesystems() {
    let files = vec![f("/a/x", 1, 10, "h"), f("/b/x", 1, 11, "h"), f("/c/x", 1, 11, "h"), f("/d/x", 2, 20, "h"), f("/e/y", 1, 30, "other")];
    let steps = plan(&files);
    assert_eq!(
        steps,
        vec![Step::Link { path: "/a/x".into(), to: "/b/x".into() }, Step::Copy { path: "/d/x".into() }],
        "inode 11 has two names and stays; dev 2 cannot link to dev 1"
    );
}

#[test]
fn plan_links_within_the_second_filesystem_only_when_it_is_primary() {
    // three names on dev 2, one on dev 1: dev 2 is primary, dev 1 keeps its copy
    let files = vec![f("/a/x", 1, 10, "h"), f("/b/x", 2, 20, "h"), f("/c/x", 2, 21, "h"), f("/d/x", 2, 22, "h")];
    let steps = plan(&files);
    assert!(steps.contains(&Step::Copy { path: "/a/x".into() }));
    assert_eq!(steps.iter().filter(|s| matches!(s, Step::Link { .. })).count(), 2);
}

#[test]
fn a_symlinked_rustpack_folder_is_not_entered() {
    let area = tmp("symdir");
    let a = put(&area, "V/one/en_US", "core.1.js", "same");
    let outside = area.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let o = outside.join("core.1.js");
    std::fs::write(&o, "same").unwrap();
    std::fs::create_dir_all(area.join("V/one/nl_NL")).unwrap();
    std::os::unix::fs::symlink(&outside, area.join("V/one/nl_NL/rustpack")).unwrap();
    let r = area_dedupe(&area);
    assert_eq!((r.files, r.linked), (1, 0), "{r:?}");
    assert_ne!(ino(&a), ino(&o), "the file behind the symlink is left alone");
    let _ = std::fs::remove_dir_all(area);
}

#[test]
fn a_failed_link_keeps_the_copy() {
    let area = tmp("linkfail");
    let p = put(&area, "V/one/en_US", "core.1.js", "copy");
    // the kept copy is gone: hard_link fails
    assert!(!link(&p, &area.join("missing.js")));
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "copy");
    // the rename over the name fails (the name is a folder): the temp link is removed again
    let to = put(&area, "V/one/en_US", "keep.js", "copy");
    let busy = area.join("V/one/en_US/rustpack/busy.js");
    std::fs::create_dir_all(busy.join("inner")).unwrap();
    assert!(!link(&busy, &to));
    assert!(busy.join("inner").is_dir());
    let left: Vec<_> =
        std::fs::read_dir(area.join("V/one/en_US/rustpack")).unwrap().filter_map(Result::ok).filter(|e| e.file_name().to_string_lossy().contains("rplink")).collect();
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(std::fs::metadata(&to).unwrap().nlink(), 1);
    let _ = std::fs::remove_dir_all(area);
}

#[test]
fn a_file_whose_size_no_other_file_has_is_not_read() {
    let area = tmp("sizes");
    let a = put(&area, "V/one/en_US", "core.1.js", "same");
    let b = put(&area, "V/one/nl_NL", "core.1.js", "same");
    let c = put(&area, "V/one/nl_NL", "core.2.js", "sam3");
    let alone = put(&area, "V/one/nl_NL", "page.2.js", "of its own size");
    let files = scan(&area, true).unwrap();
    let sha = |p: &Path| files.iter().find(|f| f.path == p).unwrap().sha256.clone();
    assert_eq!(sha(&alone), "", "nothing can equal it");
    assert!(!sha(&a).is_empty() && sha(&a) == sha(&b));
    assert!(!sha(&c).is_empty() && sha(&c) != sha(&a), "same size, other bytes: read and kept apart");
    let r = area_dedupe(&area);
    assert_eq!((r.linked, r.copies), (1, 0), "{r:?}");
    assert_eq!(ino(&a), ino(&b));
    assert_ne!(ino(&a), ino(&c));
    assert_eq!(std::fs::read_to_string(&alone).unwrap(), "of its own size");
    let _ = std::fs::remove_dir_all(area);
}
