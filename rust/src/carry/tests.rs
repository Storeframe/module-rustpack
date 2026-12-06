use super::*;
use crate::bundle::{BundleEntry, FileHash};
use std::collections::BTreeMap;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rustpack-carry-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Writes `<name>.<h>.js` and `.min.js` with `text` into `dir`; returns the entry.
fn entry(dir: &Path, name: &str, text: &str) -> BundleEntry {
    let sha = bundle::sha256_hex(text.as_bytes());
    let e = BundleEntry {
        file: format!("{name}.{}.js", &sha[..16]),
        min_file: format!("{name}.{}.min.js", &sha[..16]),
        sha256: sha,
        bytes: text.len(),
        modules: vec![format!("{name}/x")],
        paths: BTreeMap::new(),
        br_sha256: None,
        br_bytes: None,
    };
    std::fs::write(dir.join(&e.file), text).unwrap();
    std::fs::write(dir.join(&e.min_file), text).unwrap();
    e
}

fn manifest(core: BundleEntry, handles: Vec<(&str, BundleEntry)>) -> Manifest {
    let fh = FileHash { file: "r.js".into(), sha256: "0".into() };
    Manifest {
        format: MANIFEST_FORMAT,
        binary_version: "t".into(),
        area: "adminhtml".into(),
        theme: "V/t".into(),
        locale: "en_US".into(),
        deployed_version: "1".into(),
        requirejs: fh.clone(),
        inputs: vec![fh],
        core,
        handles: handles.into_iter().map(|(h, e)| (h.to_string(), e)).collect(),
        features: None,
        transforms: None,
    }
}

fn save(dir: &Path, m: &Manifest) {
    std::fs::write(dir.join("manifest.json"), serde_json::to_vec(m).unwrap()).unwrap();
}

#[test]
fn copies_only_previous_files_the_new_build_lacks() {
    let d = tmp("copy");
    let (prev, new) = (d.join("prev"), d.join("new"));
    std::fs::create_dir_all(&prev).unwrap();
    std::fs::create_dir_all(&new).unwrap();
    let shared_old = entry(&prev, "core", "define('core/x',[],1);");
    let old_page = entry(&prev, "page", "define('page/x',[],1);");
    let changed = entry(&prev, "changed", "define('changed/x',[],1);");
    std::fs::write(prev.join(&changed.file), "tampered").unwrap();
    let gone = entry(&prev, "gone", "define('gone/x',[],1);");
    std::fs::remove_file(prev.join(&gone.min_file)).unwrap();
    std::fs::write(prev.join("stray.0123.js"), "not in the manifest").unwrap();
    save(&prev, &manifest(shared_old, vec![("page", old_page.clone()), ("changed", changed.clone()), ("gone", gone.clone())]));

    let core = entry(&new, "core", "define('core/x',[],1);");
    let page2 = entry(&new, "page", "define('page/x',[],2);");
    let m = manifest(core, vec![("page", page2)]);
    let c = carry(&prev, &new, &m).unwrap();
    assert_eq!(c.produced, 2, "core is written again by the new build");
    assert_eq!(c.files, 2, "old page, both names: {c:?}");
    assert_eq!(c.skipped, 4, "changed (.js sha differs) and gone (.min.js missing), both names each");
    assert!(new.join(&old_page.file).is_file() && new.join(&old_page.min_file).is_file());
    assert!(!new.join(&changed.file).exists(), "a file whose bytes differ from the manifest is not carried");
    assert!(!new.join(&changed.min_file).exists() && !new.join(&gone.file).exists(), "half a pair is never carried");
    assert!(!new.join("stray.0123.js").exists(), "only files the previous manifest lists");
    assert!(!new.join("manifest.json").exists(), "carry never writes the manifest");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn carried_files_are_not_carried_again() {
    let d = tmp("once");
    let (r1, r2, r3) = (d.join("r1"), d.join("r2"), d.join("r3"));
    for r in [&r1, &r2, &r3] {
        std::fs::create_dir_all(r).unwrap();
    }
    let old = entry(&r1, "core", "define('core/x',[],1);");
    save(&r1, &manifest(old.clone(), vec![]));
    let m2 = manifest(entry(&r2, "core", "define('core/x',[],2);"), vec![]);
    save(&r2, &m2);
    assert_eq!(carry(&r1, &r2, &m2).unwrap().files, 2);
    assert!(r2.join(&old.file).is_file());
    let m3 = manifest(entry(&r3, "core", "define('core/x',[],3);"), vec![]);
    let c = carry(&r2, &r3, &m3).unwrap();
    assert_eq!(c.files, 2, "only release 2's own core");
    assert!(!r3.join(&old.file).exists(), "release 1's file is two releases back");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn no_previous_manifest_means_no_carry() {
    let d = tmp("none");
    let new = d.join("new");
    std::fs::create_dir_all(&new).unwrap();
    let m = manifest(entry(&new, "core", "x"), vec![]);
    let c = carry(&d.join("missing"), &new, &m).unwrap();
    assert_eq!((c.files, c.none.as_deref()), (0, Some("no previous manifest")));
    std::fs::create_dir_all(d.join("bad")).unwrap();
    std::fs::write(d.join("bad/manifest.json"), "{").unwrap();
    assert!(carry(&d.join("bad"), &new, &m).unwrap().none.is_some_and(|w| w.contains("unreadable")));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn previous_dir_refuses_the_release_being_built() {
    let d = tmp("refuse");
    let (root, other) = (d.join("releases/b"), d.join("releases/a/pub/static"));
    std::fs::create_dir_all(root.join("pub/static")).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let out = root.join("pub/static");
    assert!(matches!(previous_dir(&root.join("pub/static"), &root, &out), Err(Error::Usage(_))));
    assert!(matches!(previous_dir(&root, &root, &out), Err(Error::Usage(_))));
    // `current` pointing at the release being built (a hand run on current)
    std::os::unix::fs::symlink(&root, d.join("current")).unwrap();
    assert!(matches!(previous_dir(&d.join("current/pub/static"), &root, &out), Err(Error::Usage(_))));
    // an --out folder elsewhere: previous equal to it is refused too
    let o2 = d.join("out");
    std::fs::create_dir_all(&o2).unwrap();
    assert!(matches!(previous_dir(&o2, &root, &o2), Err(Error::Usage(_))));
    assert_eq!(previous_dir(&other, &root, &out).unwrap(), Some(std::fs::canonicalize(&other).unwrap()));
    assert_eq!(previous_dir(&d.join("nope"), &root, &out).unwrap(), None, "missing previous: no carry");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn names_outside_one_plain_segment_are_never_carried() {
    for bad in ["../x.js", "/abs.js", "sub/x.js", ".h.js", "manifest.json", "", "a b.js", "x\\y.js"] {
        assert!(!plain_name(bad), "{bad}");
    }
    for ok in ["core.0123456789abcdef.js", "core.0123456789abcdef.min.js", "adminhtml_system_config_edit.catalog.0123.js", "a-b_c.js"] {
        assert!(plain_name(ok), "{ok}");
    }
    let d = tmp("names");
    let (prev, new) = (d.join("prev"), d.join("new"));
    std::fs::create_dir_all(prev.join("sub")).unwrap();
    std::fs::create_dir_all(&new).unwrap();
    let text = "define('x',[],1);";
    let sha = bundle::sha256_hex(text.as_bytes());
    std::fs::write(d.join("x.js"), text).unwrap();
    std::fs::write(d.join("abs.js"), text).unwrap();
    std::fs::write(prev.join("sub/x.js"), text).unwrap();
    std::fs::write(prev.join(".h.js"), text).unwrap();
    let mk = |file: String, min_file: String| BundleEntry {
        file,
        min_file,
        sha256: sha.clone(),
        bytes: text.len(),
        modules: vec![],
        br_sha256: None,
        br_bytes: None,
        paths: BTreeMap::new(),
    };
    let abs = d.join("abs.js").to_string_lossy().into_owned();
    let handles = vec![
        ("up", mk("../x.js".into(), "../x.min.js".into())),
        ("abs", mk(abs, "abs.min.js".into())),
        ("sub", mk("sub/x.js".into(), "sub/x.min.js".into())),
        ("hidden", mk(".h.js".into(), ".h.min.js".into())),
        ("manifest", mk("manifest.json".into(), "m.min.js".into())),
    ];
    save(&prev, &manifest(entry(&prev, "core", "define('core/x',[],1);"), handles));
    let m = manifest(entry(&new, "core", "define('core/x',[],9);"), vec![]);
    let c = carry(&prev, &new, &m).unwrap();
    assert_eq!((c.files, c.skipped), (2, 10), "only the old core pair: {c:?}");
    let names: BTreeSet<String> = std::fs::read_dir(&new).unwrap().filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names.len(), 4, "new core pair + old core pair only: {names:?}");
    assert!(!d.join("x.min.js").exists() && !new.join("sub").exists() && !new.join(".h.js").exists());
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_symlink_in_the_previous_folder_is_not_followed() {
    let d = tmp("symlink");
    let (prev, new) = (d.join("prev"), d.join("new"));
    std::fs::create_dir_all(&prev).unwrap();
    std::fs::create_dir_all(&new).unwrap();
    let text = "define('page/x',[],1);";
    let page = entry(&prev, "page", text);
    // the .js name becomes a symlink to a file with the right bytes outside the folder
    std::fs::write(d.join("outside.js"), text).unwrap();
    std::fs::remove_file(prev.join(&page.file)).unwrap();
    std::os::unix::fs::symlink(d.join("outside.js"), prev.join(&page.file)).unwrap();
    save(&prev, &manifest(entry(&prev, "core", "define('core/x',[],1);"), vec![("page", page.clone())]));
    let m = manifest(entry(&new, "core", "define('core/x',[],2);"), vec![]);
    let c = carry(&prev, &new, &m).unwrap();
    assert_eq!((c.files, c.skipped), (2, 2), "old core carried, the page pair skipped: {c:?}");
    assert!(!new.join(&page.file).exists() && !new.join(&page.min_file).exists(), "neither half of the pair");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn an_existing_name_in_the_new_folder_is_never_written_through() {
    let d = tmp("exists");
    let (prev, new) = (d.join("prev"), d.join("new"));
    std::fs::create_dir_all(&prev).unwrap();
    std::fs::create_dir_all(&new).unwrap();
    let page = entry(&prev, "page", "define('page/x',[],1);");
    save(&prev, &manifest(entry(&prev, "core", "define('core/x',[],1);"), vec![("page", page.clone())]));
    // the .min.js name already exists in the new folder as a dangling symlink to a file outside
    std::os::unix::fs::symlink(d.join("target.js"), new.join(&page.min_file)).unwrap();
    let m = manifest(entry(&new, "core", "define('core/x',[],2);"), vec![]);
    let c = carry(&prev, &new, &m).unwrap();
    assert_eq!((c.files, c.skipped), (2, 2), "{c:?}");
    assert!(!d.join("target.js").exists(), "nothing written through the symlink");
    assert!(!new.join(&page.file).exists(), "the other half is not carried alone");
    let _ = std::fs::remove_dir_all(d);
}

/// Like `entry`, with the two `.br` names the manifest lists from 0.4.0 on.
fn entry_br(dir: &Path, name: &str, text: &str) -> BundleEntry {
    let mut e = entry(dir, name, text);
    let br = format!("br of {text}");
    e.br_sha256 = Some(bundle::sha256_hex(br.as_bytes()));
    e.br_bytes = Some(br.len());
    std::fs::write(dir.join(format!("{}.br", e.file)), &br).unwrap();
    std::fs::write(dir.join(format!("{}.br", e.min_file)), &br).unwrap();
    e
}

#[test]
fn a_bundle_and_its_br_are_carried_as_one_set() {
    let d = tmp("brset");
    let (prev, new) = (d.join("prev"), d.join("new"));
    std::fs::create_dir_all(&prev).unwrap();
    std::fs::create_dir_all(&new).unwrap();
    let core = entry_br(&prev, "core", "define('core/x',[],1);");
    let page = entry_br(&prev, "page", "define('page/x',[],1);");
    let bad = entry_br(&prev, "bad", "define('bad/x',[],1);");
    std::fs::write(prev.join(format!("{}.br", bad.min_file)), "tampered").unwrap();
    let old_style = entry(&prev, "old", "define('old/x',[],1);");
    save(&prev, &manifest(core.clone(), vec![("page", page.clone()), ("bad", bad.clone()), ("old", old_style.clone())]));
    let c = carry(&prev, &new, &manifest(core.clone(), vec![])).unwrap();
    assert_eq!((c.files, c.produced, c.skipped), (4 + 2, 4, 4), "{c:?}");
    for f in page.names() {
        assert!(new.join(&f).is_file(), "{f}");
    }
    assert!(bad.names().iter().all(|f| !new.join(f).exists()), "a set with one changed .br is skipped whole");
    assert!(new.join(&old_style.file).is_file() && !new.join(format!("{}.br", old_style.file)).exists(), "a pre-0.4.0 entry carries its two names");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_set_whose_second_write_fails_is_removed_again() {
    let d = tmp("rollback");
    let names = vec!["a.0.js".to_string(), "a.0.min.js".to_string(), "a.0.js.br".to_string()];
    // the second name exists as a folder: create_new fails there
    std::fs::create_dir_all(d.join("a.0.min.js")).unwrap();
    let data = vec![b"1".to_vec(), b"2".to_vec(), b"3".to_vec()];
    assert!(matches!(write_set(&d, &names, &data), Err(Error::Io(_))));
    assert!(!d.join("a.0.js").exists(), "the first file of the set is removed");
    assert!(!d.join("a.0.js.br").exists());
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn says_which_bundles_differ_from_the_previous_release() {
    let d = tmp("compare");
    let (prev, new) = (d.join("prev"), d.join("new"));
    std::fs::create_dir_all(&prev).unwrap();
    std::fs::create_dir_all(&new).unwrap();
    let old = manifest(
        entry(&prev, "core", "define('core/x',[],1);"),
        vec![
            ("same", entry(&prev, "same", "define('same/x',[],1);")),
            ("edited", entry(&prev, "edited", "define('edited/x',[],1);")),
            ("dropped", entry(&prev, "dropped", "define('dropped/x',[],1);")),
        ],
    );
    save(&prev, &old);
    let m = manifest(
        entry(&new, "core", "define('core/x',[],1);"),
        vec![
            ("same", entry(&new, "same", "define('same/x',[],1);")),
            ("edited", entry(&new, "edited", "define('edited/x',[],2);")),
            ("fresh", entry(&new, "fresh", "define('fresh/x',[],1);")),
        ],
    );
    let c = carry(&prev, &new, &m).unwrap();
    assert_eq!(c.same, 2, "core and `same`: {c:?}");
    assert_eq!((c.changed, c.added, c.gone), (vec!["edited".to_string()], vec!["fresh".to_string()], vec!["dropped".to_string()]));
    assert_eq!(c.files, 4, "the old `edited` and `dropped`, both names each, stay for pages served before");
    let _ = std::fs::remove_dir_all(d);
}
