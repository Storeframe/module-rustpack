use super::*;
use crate::graph::Graph;
use crate::graph::tests::fixture;

static PLAN: std::sync::LazyLock<crate::transform::Plan> = std::sync::LazyLock::new(crate::transform::Plan::default);

fn g(name: &str) -> (std::path::PathBuf, Graph) {
    let d = fixture(
        name,
        &[
            ("requirejs-config.min.js", "require.config({});"),
            ("requirejs-min-resolver.min.js", ""),
            ("requirejs/require.min.js", "var requirejs;"),
            ("A/js/a.min.js", "define(['A/js/b'],function(b){return b});//# sourceMappingURL=a.map"),
            ("A/js/b.min.js", "'use strict';define(function(){return 1});"),
        ],
    );
    let gr = Graph::load(&d, 1).unwrap();
    (d, gr)
}

fn mods(ids: &[&str]) -> BTreeMap<String, String> {
    ids.iter().map(|i| ((*i).to_string(), format!("{i}.min.js"))).collect()
}

#[test]
fn anonymous_defines_get_their_id() {
    let (d, gr) = g("render");
    let m = mods(&["A/js/a", "A/js/b"]);
    let text = render(&gr, &m, false, &HashMap::new()).unwrap();
    assert!(text.strip_prefix(CREDIT).unwrap().starts_with("define(\"A/js/a\",['A/js/b']"));
    assert!(text.contains("(function(){\n'use strict';define(\"A/js/b\",function"), "strict file wrapped");
    let hinted = render(&gr, &m, true, &HashMap::new()).unwrap();
    assert_eq!(hinted, format!("{COMPILE_HINT}{text}"), "the compile hint stays the first line");
    assert_eq!(text.matches(CREDIT).count(), 1);
    let e = checked("core", &text, &m).unwrap();
    assert_eq!(e.modules, vec!["A/js/a", "A/js/b"]);
    assert!(e.file.starts_with("core.") && e.min_file.ends_with(".min.js"));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn build_writes_manifest_and_refuses_overlap() {
    let (d, gr) = g("build");
    let out = d.join("out");
    let mut b = Build {
        graph: &gr,
        area: "adminhtml".into(),
        theme: "V/t".into(),
        locale: "en_US".into(),
        deployed_version: "1".into(),
        core: mods(&["A/js/b"]),
        handles: BTreeMap::from([("page_x".to_string(), mods(&["A/js/a"]))]),
        out_dir: out.clone(),
        previous: None,
        features: Features::default(),
        transforms: &PLAN,
        br: BrReuse { cache: &Seen::default(), dirs: Vec::new() },
        threads: 2,
    };
    let (m, _) = b.run().unwrap();
    assert_eq!(m.handles["page_x"].modules, vec!["A/js/a"]);
    verify(&out.join("rustpack"), &m).unwrap();
    std::fs::write(out.join("rustpack").join(&m.core.file), "tampered").unwrap();
    assert!(verify(&out.join("rustpack"), &m).is_err());
    b.handles = BTreeMap::from([("page_x".to_string(), mods(&["A/js/a", "A/js/b"]))]);
    assert!(matches!(b.run(), Err(Error::Check(_))));
    assert!(!out.join("rustpack").exists(), "a failed build leaves no folder");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn url_paths_lists_only_ids_whose_file_differs() {
    let m = BTreeMap::from([("A/js/a".to_string(), "A/js/a.min.js".to_string()), ("lib/x".to_string(), "vendor/lib/x.min.js".to_string())]);
    assert_eq!(url_paths(&m, true), BTreeMap::from([("lib/x".to_string(), "vendor/lib/x".to_string())]));
    let plain = BTreeMap::from([("a.min".to_string(), "a.min.js".to_string())]);
    assert!(url_paths(&plain, false).is_empty(), "an id ending in .min keeps its name without minify");
}

#[test]
fn a_leftover_temp_folder_is_removed_and_never_written_through() {
    let (d, gr) = g("leftover");
    let out = d.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let b = Build {
        graph: &gr,
        area: "adminhtml".into(),
        theme: "V/t".into(),
        locale: "en_US".into(),
        deployed_version: "1".into(),
        core: mods(&["A/js/b"]),
        handles: BTreeMap::new(),
        out_dir: out.clone(),
        previous: None,
        features: Features::default(),
        transforms: &PLAN,
        br: BrReuse { cache: &Seen::default(), dirs: Vec::new() },
        threads: 2,
    };
    let tmp = out.join(format!("rustpack.tmp-{}", std::process::id()));
    // a leftover folder of an earlier run of this pid, with a stray file
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join("stray.js"), "old").unwrap();
    let (m, _) = b.run().unwrap();
    assert!(!out.join("rustpack/stray.js").exists(), "the leftover is removed, not reused");
    assert!(!tmp.exists());
    // the temp name and the target as symlinks to a folder outside: nothing is written there
    let outside = d.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, &tmp).unwrap();
    std::fs::remove_dir_all(out.join("rustpack")).unwrap();
    std::os::unix::fs::symlink(&outside, out.join("rustpack")).unwrap();
    let (m2, _) = b.run().unwrap();
    assert_eq!(m.core.sha256, m2.core.sha256);
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "nothing written through a symlink");
    assert!(std::fs::symlink_metadata(out.join("rustpack")).unwrap().file_type().is_dir(), "the target is a real folder again");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn write_refuses_an_existing_name() {
    let (d, _gr) = g("exists");
    let p = d.join("x.js");
    write(&p, b"one").unwrap();
    assert!(matches!(write(&p, b"two"), Err(Error::Io(_))));
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "one");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn brotli_round_trip_and_reuse_checks_the_content() {
    let data = b"define('a',[],function(){return 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa';});".repeat(50);
    let br = brotli11(&data).unwrap();
    assert!(br.len() < data.len() / 5);
    assert_eq!(unbrotli(&br, data.len()).unwrap(), data);
    assert!(unbrotli(b"not brotli at all", 100).is_none());
    assert!(unbrotli(&br, data.len() - 1).is_none(), "decompressing stops past the expected length");
    let d = fixture("brreuse", &[("x", "")]);
    let sha = sha256_hex(&data);
    // a stale .br under the same name is not taken: it decompresses to other bytes
    std::fs::write(d.join("b.js.br"), brotli11(b"other").unwrap()).unwrap();
    let cache = Seen::default();
    let r = BrReuse { cache: &cache, dirs: vec![d.clone()] };
    assert_eq!(*r.get("b.js", &data, &sha).unwrap(), br, "compressed again");
    // an intact earlier .br is reused as it is
    let marker = brotli11(&data).unwrap();
    std::fs::write(d.join("c.js.br"), &marker).unwrap();
    let cache2 = Seen::default();
    let r2 = BrReuse { cache: &cache2, dirs: vec![d.clone()] };
    assert_eq!(*r2.get("c.js", &data, &sha).unwrap(), marker);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn build_writes_br_twins_and_index() {
    use std::os::unix::fs::MetadataExt;
    let (d, gr) = g("brtwins");
    let out = d.join("out");
    let b = Build {
        graph: &gr,
        area: "adminhtml".into(),
        theme: "V/t".into(),
        locale: "en_US".into(),
        deployed_version: "7".into(),
        core: mods(&["A/js/b"]),
        handles: BTreeMap::from([("page_x".to_string(), mods(&["A/js/a"]))]),
        out_dir: out.clone(),
        previous: None,
        features: Features::default(),
        transforms: &PLAN,
        br: BrReuse { cache: &Seen::default(), dirs: Vec::new() },
        threads: 2,
    };
    let (m, _) = b.run().unwrap();
    let dir = out.join("rustpack");
    for e in [&m.core, &m.handles["page_x"]] {
        let names = e.names();
        assert_eq!(names.len(), 4);
        let ino = |f: &str| std::fs::metadata(dir.join(f)).unwrap().ino();
        assert_eq!(ino(&names[0]), ino(&names[1]));
        assert_eq!(ino(&names[2]), ino(&names[3]));
        assert_eq!(unbrotli(&std::fs::read(dir.join(&names[2])).unwrap(), 1 << 20).unwrap(), std::fs::read(dir.join(&names[0])).unwrap());
    }
    let idx: Index = serde_json::from_slice(&std::fs::read(dir.join(INDEX_FILE)).unwrap()).unwrap();
    assert_eq!(idx.deployed_version, "7");
    assert_eq!(idx.handles["page_x"], m.handles["page_x"].file.trim_end_matches(".js"));
    std::fs::write(dir.join(format!("{}.br", m.core.file)), b"x").unwrap();
    assert!(verify(&dir, &m).is_err(), "a changed .br fails the check");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn an_edited_source_replaces_its_file_in_the_bundle() {
    let (d, gr) = g("edited");
    let m = mods(&["A/js/a"]);
    let ed = HashMap::from([("A/js/a".to_string(), "define(['A/js/b'],function(b){return b+1});".to_string())]);
    let text = render(&gr, &m, false, &ed).unwrap();
    assert!(text.strip_prefix(CREDIT).unwrap().starts_with("define(\"A/js/a\",['A/js/b'],function(b){return b+1});"), "{text}");
    let _ = std::fs::remove_dir_all(d);
}

/// One theme/locale folder with the same two files as `g`, at a path of its own.
fn folder(name: &str, b_body: &str) -> (std::path::PathBuf, Graph) {
    let d = fixture(
        name,
        &[
            ("requirejs-config.min.js", "require.config({});"),
            ("requirejs-min-resolver.min.js", ""),
            ("requirejs/require.min.js", "var requirejs;"),
            ("A/js/a.min.js", "define(['A/js/b'],function(b){return b});//# sourceMappingURL=a.map"),
            ("A/js/b.min.js", b_body),
        ],
    );
    let gr = Graph::load(&d, 1).unwrap();
    (d, gr)
}

fn inode_of(p: &std::path::Path) -> u64 {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(p).unwrap().ino()
}

#[test]
fn a_second_folder_with_the_same_sources_gets_hardlinks_and_the_same_manifest() {
    let same = "'use strict';define(function(){return 1});";
    let (d1, g1) = folder("seen-one", same);
    let (d2, g2) = folder("seen-two", same);
    let (d3, g3) = folder("seen-three", "'use strict';define(function(){return 2});");
    let seen = Seen::default();
    let build = |gr: &Graph, out: &std::path::Path, locale: &str| {
        Build {
            graph: gr,
            area: "adminhtml".into(),
            theme: "V/t".into(),
            locale: locale.into(),
            deployed_version: "1".into(),
            core: mods(&["A/js/b"]),
            handles: BTreeMap::from([("page_x".to_string(), mods(&["A/js/a"]))]),
            out_dir: out.to_path_buf(),
            previous: None,
            features: Features::default(),
            transforms: &PLAN,
            br: BrReuse { cache: &seen, dirs: Vec::new() },
            threads: 2,
        }
        .run()
        .unwrap()
        .0
    };
    let (o1, o2, o3) = (d1.join("out"), d2.join("out"), d3.join("out"));
    let m1 = build(&g1, &o1, "en_US");
    let m2 = build(&g2, &o2, "nl_NL");
    assert_eq!(seen.brotli_counts(), (2, 0), "each bundle is compressed once in a run");
    assert_eq!(serde_json::to_string(&m1.core).unwrap(), serde_json::to_string(&m2.core).unwrap());
    assert_eq!(serde_json::to_string(&m1.handles).unwrap(), serde_json::to_string(&m2.handles).unwrap());
    assert_eq!(m2.locale, "nl_NL");
    for e in std::iter::once(&m1.core).chain(m1.handles.values()) {
        for f in e.names() {
            let (a, b) = (o1.join("rustpack").join(&f), o2.join("rustpack").join(&f));
            assert_eq!(std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap(), "{f}");
            assert_eq!(inode_of(&a), inode_of(&b), "{f} is one file on disk");
        }
    }
    verify(&o2.join("rustpack"), &m2).unwrap();
    // a folder whose source differs gets its own bytes, checked like the first one
    let m3 = build(&g3, &o3, "de_DE");
    assert_ne!(m3.core.sha256, m1.core.sha256);
    assert_eq!(m3.handles["page_x"].sha256, m1.handles["page_x"].sha256, "the bundle without the changed file is the same");
    assert!(std::fs::read_to_string(o3.join("rustpack").join(&m3.core.file)).unwrap().contains("return 2"));
    assert_eq!(seen.brotli_counts(), (3, 0));
    // what the 0.8.0 code wrote for the same input: every folder built on its own
    let alone = Seen::default();
    let b = Build {
        graph: &g2,
        area: "adminhtml".into(),
        theme: "V/t".into(),
        locale: "nl_NL".into(),
        deployed_version: "1".into(),
        core: mods(&["A/js/b"]),
        handles: BTreeMap::from([("page_x".to_string(), mods(&["A/js/a"]))]),
        out_dir: d2.join("alone"),
        previous: None,
        features: Features::default(),
        transforms: &PLAN,
        br: BrReuse { cache: &alone, dirs: Vec::new() },
        threads: 1,
    };
    let (m, _) = b.run().unwrap();
    assert_eq!(serde_json::to_string(&m).unwrap(), serde_json::to_string(&m2).unwrap(), "sharing changes no byte of the manifest");
    for d in [d1, d2, d3] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn a_linked_name_that_is_no_longer_the_earlier_file_is_read_and_checked() {
    let same = "'use strict';define(function(){return 1});";
    let (d1, g1) = folder("relink-one", same);
    let seen = Seen::default();
    let b = Build {
        graph: &g1,
        area: "adminhtml".into(),
        theme: "V/t".into(),
        locale: "en_US".into(),
        deployed_version: "1".into(),
        core: mods(&["A/js/b"]),
        handles: BTreeMap::new(),
        out_dir: d1.join("out"),
        previous: None,
        features: Features::default(),
        transforms: &PLAN,
        br: BrReuse { cache: &seen, dirs: Vec::new() },
        threads: 1,
    };
    let (m, _) = b.run().unwrap();
    let dir = d1.join("out/rustpack");
    // the name is claimed to be a link of another file, but is not: its bytes are hashed
    let other = d1.join("other.js");
    std::fs::write(&other, "x").unwrap();
    let linked = HashMap::from([(m.core.file.clone(), other)]);
    verify_placed(&dir, &m, &linked).unwrap();
    std::fs::remove_file(dir.join(&m.core.file)).unwrap();
    std::fs::write(dir.join(&m.core.file), "tampered").unwrap();
    assert!(verify_placed(&dir, &m, &linked).is_err());
    assert!(verify(&dir, &m).is_err());
    let _ = std::fs::remove_dir_all(d1);
}

/// A developer-mode build of a module id with a dot (a library linked from `lib/web`), a regular
/// file of the folder in two handles and a `text!` template linked from `lib/web`, into `out` with
/// `cache`. With links followed, the graph is first asked about `Mod/js/other` (a file kept out of
/// the bundles: not a single define) and `Mod/js/evil` (a link outside the allowed sources), as a
/// page's closure would.
#[cfg(unix)]
fn dev_build(root: &Path, dir: &Path, follow: bool, out: &Path, cache: &Seen) -> Manifest {
    let mut gr = Graph::load(dir, 1).unwrap();
    if follow {
        gr.follow_dev_links(root);
        assert_eq!(gr.status("Mod/js/other"), crate::graph::Status::Excluded(crate::graph::Exclusion::NotSingleDefine));
        assert_eq!(gr.status("Mod/js/evil"), crate::graph::Status::Excluded(crate::graph::Exclusion::Outside));
    }
    let plain = BTreeMap::from([("Mod/js/plain".to_string(), "Mod/js/plain.js".to_string())]);
    let b = Build {
        graph: &gr,
        area: "frontend".into(),
        theme: "V/t".into(),
        locale: "en_US".into(),
        deployed_version: "1".into(),
        core: BTreeMap::from([("jquery/jquery.cookie".to_string(), "jquery/jquery.cookie.js".to_string())]),
        handles: BTreeMap::from([
            ("page_x".to_string(), BTreeMap::from([("text!Mod/template/t.html".to_string(), "Mod/template/t.html".to_string())])),
            ("page_y".to_string(), plain.clone()),
            ("page_z".to_string(), plain),
        ]),
        out_dir: out.to_path_buf(),
        previous: None,
        features: Features::default(),
        transforms: &PLAN,
        br: BrReuse { cache, dirs: Vec::new() },
        threads: 1,
    };
    b.run().unwrap().0
}

#[cfg(unix)]
fn dev_links(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    use crate::graph::tests::{dev_shop, link};
    let (root, dir) = dev_shop(name);
    link(&dir, "jquery/jquery.cookie.js", root.join("lib/web/jquery/jquery.cookie.js"));
    link(&dir, "Mod/template/t.html", "../../../../../../../../lib/web/mage/t.html");
    link(&dir, "Mod/js/evil.js", root.join("app/etc/evil.js"));
    std::fs::write(dir.join("Mod/js/other.js"), "var notAModule = 1;").unwrap();
    (root, dir)
}

/// The entry `dev-sources.json` should list for deployed file `path` of `dir`.
#[cfg(unix)]
fn source_of(dir: &Path, path: &str) -> DevSource {
    use std::os::unix::fs::MetadataExt as _;
    let md = std::fs::metadata(dir.join(path)).unwrap();
    DevSource { path: path.to_string(), size: md.len(), mtime: md.mtime() }
}

#[cfg(unix)]
#[test]
fn dev_sources_present_with_flag() {
    let (root, dir) = dev_links("srcon");
    let cache = Seen::default();
    let m = dev_build(&root, &dir, true, &root.join("out1"), &cache);
    assert_eq!(m.core.modules, vec!["jquery/jquery.cookie"]);
    let read = |out: &str| -> DevSources { serde_json::from_slice(&std::fs::read(root.join(out).join("rustpack").join(DEV_SOURCES_FILE)).unwrap()).unwrap() };
    let list = read("out1");
    assert_eq!(
        list,
        DevSources {
            format: 1,
            files: vec![
                source_of(&dir, "Mod/js/other.js"),
                source_of(&dir, "Mod/js/plain.js"),
                source_of(&dir, "Mod/template/t.html"),
                source_of(&dir, "jquery/jquery.cookie.js"),
            ],
        },
        "sorted, each file once (plain.js is in two bundles), the examined file kept out included, the link outside left out"
    );
    assert_eq!(list.files[3].size, "define(['jquery'],function(){});".len() as u64, "the stat of the link's target");
    let manifest = std::fs::read_to_string(root.join("out1/rustpack/manifest.json")).unwrap();
    assert!(!manifest.contains("\"sources\""), "the manifest lists no source files");
    // a second folder of the same run reuses the bundle text (and links its files): it gets its own list
    let again = dev_build(&root, &dir, true, &root.join("out2"), &cache);
    assert_eq!(again.core.sha256, m.core.sha256);
    assert_eq!(read("out2"), list);
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn dev_sources_absent_without_flag() {
    use crate::graph::tests::dev_shop;
    let (root, dir) = dev_shop("srcoff");
    std::fs::create_dir_all(dir.join("jquery")).unwrap();
    std::fs::write(dir.join("jquery/jquery.cookie.js"), "define(['jquery'],function(){});").unwrap();
    std::fs::create_dir_all(dir.join("Mod/template")).unwrap();
    std::fs::write(dir.join("Mod/template/t.html"), "<b/>").unwrap();
    dev_build(&root, &dir, false, &root.join("out"), &Seen::default());
    let mut names: Vec<String> = std::fs::read_dir(root.join("out/rustpack")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert!(!names.iter().any(|n| n == DEV_SOURCES_FILE), "no dev-sources.json without the flag: {names:?}");
    let text = std::fs::read_to_string(root.join("out/rustpack/manifest.json")).unwrap();
    assert!(!text.contains("\"sources\""), "no sources key without the flag");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn old_manifest_parses() {
    // 0.9.1 (no sources) and 0.10.0 (developer mode: `sources` per bundle, no longer read)
    let old = r#"{"format":1,"binary_version":"0.9.1","area":"frontend","theme":"V/t","locale":"en_US","deployed_version":"1",
"requirejs":{"file":"requirejs/require.js","sha256":"00"},"inputs":[],
"core":{"file":"core.0.js","min_file":"core.0.min.js","sha256":"00","bytes":1,"modules":["a"]},"handles":{}}"#;
    let m: Manifest = serde_json::from_str(old).unwrap();
    assert_eq!(m.core.modules, vec!["a"]);
    let dev = old.replace(r#""modules":["a"]}"#, r#""modules":["a"],"sources":[{"path":"a.js","real":"/x/a.js","size":1,"mtime":1,"sha256":"00"}]}"#);
    assert!(dev.contains("sources"));
    let m: Manifest = serde_json::from_str(&dev).unwrap();
    assert_eq!(m.core.modules, vec!["a"]);
}

#[test]
fn the_swap_keeps_the_earlier_folder_until_the_new_one_is_in_place() {
    let d = fixture("swap", &[("rustpack/good.js", "earlier"), ("new/fresh.js", "new")]);
    let (target, old) = (d.join("rustpack"), d.join("rustpack.old-1"));
    // the new folder cannot be moved in (it is not there): the earlier one has its name back
    assert!(matches!(swap_in(&d.join("absent"), &target, &old), Err(Error::Io(_))));
    assert_eq!(std::fs::read_to_string(target.join("good.js")).unwrap(), "earlier");
    assert!(!old.exists());
    // a stale folder under the aside name does not stop the swap
    std::fs::create_dir_all(old.join("stale")).unwrap();
    swap_in(&d.join("new"), &target, &old).unwrap();
    assert_eq!(std::fs::read_to_string(target.join("fresh.js")).unwrap(), "new");
    assert!(!target.join("good.js").exists() && !old.exists() && !d.join("new").exists());
    // no earlier folder at all
    std::fs::create_dir_all(d.join("first")).unwrap();
    std::fs::remove_dir_all(&target).unwrap();
    swap_in(&d.join("first"), &target, &old).unwrap();
    assert!(target.is_dir() && !old.exists());
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn folders_left_by_a_killed_run_are_swept_and_those_of_a_live_one_stay() {
    let (d, gr) = g("sweep");
    let out = d.join("out");
    // no process has this id (above every pid limit); this test's own process is alive
    let dead = u32::MAX;
    let live = std::process::id();
    for name in [format!("rustpack.tmp-{dead}"), format!("rustpack.old-{dead}"), format!("rustpack.old-{live}"), "rustpack.tmp-x".to_string(), "rustpack/kept.js".to_string()]
    {
        std::fs::create_dir_all(out.join(name)).unwrap();
    }
    sweep_leftovers(&out);
    if std::path::Path::new("/proc/self").exists() {
        assert!(!out.join(format!("rustpack.tmp-{dead}")).exists() && !out.join(format!("rustpack.old-{dead}")).exists());
    }
    assert!(out.join(format!("rustpack.old-{live}")).exists(), "a live process's folder stays");
    assert!(out.join("rustpack.tmp-x").exists() && out.join("rustpack/kept.js").exists(), "other names are not touched");
    // the next build is not disturbed by what is left, and leaves nothing of its own behind
    let b = Build {
        graph: &gr,
        area: "adminhtml".into(),
        theme: "V/t".into(),
        locale: "en_US".into(),
        deployed_version: "1".into(),
        core: mods(&["A/js/b"]),
        handles: BTreeMap::new(),
        out_dir: out.clone(),
        previous: None,
        features: Features::default(),
        transforms: &PLAN,
        br: BrReuse { cache: &Seen::default(), dirs: Vec::new() },
        threads: 2,
    };
    let (m, _) = b.run().unwrap();
    verify(&out.join("rustpack"), &m).unwrap();
    assert!(!out.join("rustpack/kept.js").exists(), "the earlier folder is replaced as a whole");
    assert!(!out.join(format!("rustpack.old-{live}")).exists() && !out.join(format!("rustpack.tmp-{live}")).exists());
    let _ = std::fs::remove_dir_all(d);
}
