//! The binary against a small fixture shop: one case per "Graph and names" rule, a page whose
//! template carries no `RequireJS` ids, the manifest, status and coverage exit codes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use sha2::{Digest, Sha256};

const SHOP: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/shop");
const REF: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ref");

fn rustpack(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustpack")).args(args).output().unwrap()
}

fn out_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rustpack-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn target(out: &str) -> Vec<&str> {
    vec!["--root", SHOP, "--area", "adminhtml", "--theme", "Vendor/admin", "--locale", "en_US", "--out", out]
}

fn manifest(out: &Path) -> serde_json::Value {
    let p = out.join("adminhtml/Vendor/admin/en_US/rustpack/manifest.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn modules(m: &serde_json::Value, key: &[&str]) -> Vec<String> {
    let mut v = m;
    for k in key {
        v = &v[*k];
    }
    v["modules"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect()
}

#[test]
fn build_applies_every_graph_rule() {
    let out = out_dir("build");
    let o = out.to_string_lossy().to_string();
    let mut args = vec!["build"];
    args.extend(target(&o));
    let r = rustpack(&args);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let m = manifest(&out);
    let core = modules(&m, &["core"]);
    assert!(core.contains(&"Vendor_Base/js/core".to_string()), "default handle template");
    assert!(core.contains(&"Vendor_Base/js/global".to_string()), "global deps");
    assert!(core.contains(&"Vendor_Base/js/util".to_string()), "relative id of a strict file");
    assert!(!core.contains(&"Vendor_Base/js/lib".to_string()), "paths key");
    assert!(core.contains(&"jquery".to_string()), "a file that names itself with its own id, reached by the global deps (shapes)");
    assert!(core.contains(&"Vendor_Base/js/umdlib".to_string()), "a UMD library reached by the global deps (shapes)");
    let page = modules(&m, &["handles", "vendor_page_index"]);
    for want in [
        "Vendor_Page/js/page",
        "Vendor_Page/js/helper",
        "Vendor_Page/js/aliased",
        "Vendor_Page/js/extra",
        "Vendor_Base/js/input",
        "Vendor_Page/js/form-mixin",
        "Vendor_Page/js/umd-dep",
        "Vendor_Page/js/umd",
        "Vendor_Page/js/pb-like",
        "Vendor_Page/js/grid",
        "Vendor_Page/js/child",
        "text!Vendor_Page/template/x.html",
        "text!Vendor_Page/template/cell.html",
    ] {
        assert!(page.contains(&want.to_string()), "{want} missing from {page:?}");
    }
    for never in [
        "Vendor_Base/js/form",
        "Vendor_Base/js/legacy",
        "Vendor_Base/js/in-vendor-bundle",
        "text",
        "Vendor_Base/js/util",
        "Vendor_Page/js/pb-bad",
        "Vendor_Base/js/misnamed",
        "Vendor_Page/js/biglib",
    ] {
        assert!(!page.contains(&never.to_string()), "{never} must not be in the page bundle");
    }
    assert!(!core.contains(&"Vendor_Page/js/umd".to_string()), "a library reached only by a page stays out of core");
    assert!(m["handles"].get("vendor_page_noids").is_none(), "a page without RequireJS ids gets no bundle");
    let dir = out.join("adminhtml/Vendor/admin/en_US/rustpack");
    let file = m["handles"]["vendor_page_index"]["file"].as_str().unwrap();
    let text = std::fs::read_to_string(dir.join(file)).unwrap();
    assert!(text.contains("define(\"Vendor_Page/js/page\",["), "anonymous define named");
    let core_js = std::fs::read_to_string(dir.join(m["core"]["file"].as_str().unwrap())).unwrap();
    assert!(core_js.contains("define(\"Vendor_Base/js/umdlib\",['Vendor_Base/js/util'],f)"), "the UMD wrapper's define named");
    assert!(core_js.contains("define('jquery',[]"), "a self-named file as it is");
    assert!(text.contains("(function(){\nfunction _inheritsLoose") && text.contains("define(\"Vendor_Page/js/pb-like\",["), "helpers wrapped with their define");
    assert!(text.contains("}).call(this);"), "wrapped modules keep the script's this");
    assert!(
        text.contains("define(\"text!Vendor_Page/template/x.html\",function(){return \"<div data-bind=\\\"text: x\\\"></div>\\n<!-- a \\u2028 line -->\\n\";});"),
        "template as a string module, BOM dropped, U+2028 escaped: {text}"
    );
    assert!(!text.contains('\u{feff}'));
    assert!(!text.starts_with("//# allFunctionsCalledOnLoad"), "the compile hint is for core only");
    let core_text = std::fs::read_to_string(dir.join(m["core"]["file"].as_str().unwrap())).unwrap();
    assert!(core_text.starts_with("//# allFunctionsCalledOnLoad\n"), "core carries the V8 compile hint");
    let entry = &m["handles"]["vendor_page_index"];
    let min = dir.join(entry["min_file"].as_str().unwrap());
    assert!(min.is_file());
    {
        use std::os::unix::fs::MetadataExt;
        let ino = |p: &Path| std::fs::metadata(p).unwrap().ino();
        let js = dir.join(file);
        assert_eq!(ino(&js), ino(&min), ".min.js is a link to the .js, not a second copy");
        let br = dir.join(format!("{file}.br"));
        assert_eq!(ino(&br), ino(&dir.join(format!("{}.br", entry["min_file"].as_str().unwrap()))));
        assert_eq!(entry["br_bytes"].as_u64().unwrap(), std::fs::metadata(&br).unwrap().len());
        assert_eq!(entry["br_sha256"].as_str().unwrap().len(), 64);
    }
    assert_eq!(m["features"], serde_json::json!({"template_pack": true, "shapes": true, "preload": true, "idle_prefetch": true}));
    let index: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("index.json")).unwrap()).unwrap();
    assert_eq!(index["deployed_version"], m["deployed_version"]);
    assert_eq!(index["core"].as_str().unwrap(), m["core"]["file"].as_str().unwrap().trim_end_matches(".js"));
    assert_eq!(index["handles"]["vendor_page_index"].as_str().unwrap(), file.trim_end_matches(".js"));
    assert!(index.get("modules").is_none() && !index.to_string().contains("Vendor_Page/js/page"), "names only, no module lists");
    let mut st = vec!["status"];
    st.extend(target(&o));
    let s = rustpack(&st);
    assert!(s.status.success(), "{}", String::from_utf8_lossy(&s.stdout));
    let _ = std::fs::remove_dir_all(out);
}

#[test]
fn every_addition_has_its_own_flag() {
    let out = out_dir("flags");
    let o = out.to_string_lossy().to_string();
    let mut args = vec!["build"];
    args.extend(target(&o));
    args.extend(["--feature", "template_pack=off", "--feature", "shapes=off", "--feature", "preload=off", "--feature", "idle_prefetch=off"]);
    let r = rustpack(&args);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    assert!(String::from_utf8_lossy(&r.stdout).contains("features: template_pack off, shapes off, preload off, idle_prefetch off"));
    let m = manifest(&out);
    assert_eq!(m["features"], serde_json::json!({"template_pack": false, "shapes": false, "preload": false, "idle_prefetch": false}));
    assert!(!modules(&m, &["core"]).contains(&"jquery".to_string()));
    let page = modules(&m, &["handles", "vendor_page_index"]);
    assert!(!modules(&m, &["core"]).contains(&"Vendor_Base/js/umdlib".to_string()));
    for gone in ["Vendor_Page/js/pb-like", "Vendor_Page/js/child", "text!Vendor_Page/template/x.html"] {
        assert!(!page.contains(&gone.to_string()), "{gone} is bundled only with its flag on");
    }
    let dir = out.join(CTX);
    assert!(!dir.join("index.json").exists());
    let core_text = std::fs::read_to_string(dir.join(m["core"]["file"].as_str().unwrap())).unwrap();
    assert!(!core_text.starts_with("//#"));
    assert!(dir.join(format!("{}.br", m["core"]["file"].as_str().unwrap())).is_file(), ".br has no flag");
    let mut bad = vec!["build"];
    bad.extend(target(&o));
    bad.extend(["--feature", "nope=off"]);
    assert_eq!(rustpack(&bad).status.code(), Some(2));
    let _ = std::fs::remove_dir_all(out);
}

#[test]
fn behaviour_features_are_switched_and_recorded() {
    let out = out_dir("transforms");
    let o = out.to_string_lossy().to_string();
    let mut args = vec!["build"];
    args.extend(target(&o));
    let r = rustpack(&args);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    assert!(String::from_utf8_lossy(&r.stdout).contains("transforms: grid_data_once off; grid_rows_early off; pagebuilder_on_open off; template_guard off"), "default off");
    let m = manifest(&out);
    let core_off = std::fs::read_to_string(out.join(CTX).join(m["core"]["file"].as_str().unwrap())).unwrap();
    assert!(core_off.contains("parsedTmpl=JSON.parse(tmpl);"));
    let _ = std::fs::remove_dir_all(&out);
    args.extend(["--transform", "template_guard=on", "--transform", "pagebuilder_on_open=1"]);
    let r = Command::new(env!("CARGO_BIN_EXE_rustpack")).args(&args).env("RUSTPACK_SWITCHES", "grid_data_once=1,template_guard=0").output().unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let m = manifest(&out);
    let tr = &m["transforms"];
    assert_eq!(
        tr["template_guard"],
        serde_json::json!({"on": true, "applied": true, "sources": {"mage/utils/template": "5474a3991b19f905652d2b7cd79cc4c3f290bf59df755962e8fd002bc0d13329"}, "bundles": ["core"]})
    );
    assert_eq!(tr["pagebuilder_on_open"]["bundles"], serde_json::json!(["vendor_page_index"]));
    assert_eq!(tr["grid_data_once"], serde_json::json!({"on": true, "applied": false, "reason": "Magento_Ui/js/grid/provider is not deployed"}), "env switched it on");
    let dir = out.join(CTX);
    let core = std::fs::read_to_string(dir.join(m["core"]["file"].as_str().unwrap())).unwrap();
    assert!(core.contains("define(\"mage/utils/template\",") && core.contains("parsedTmpl=/^[ \\t\\n\\r]*[{\\[n]/.test(tmpl)?JSON.parse(tmpl):0;"));
    let page = std::fs::read_to_string(dir.join(m["handles"]["vendor_page_index"]["file"].as_str().unwrap())).unwrap();
    assert!(page.contains("new IntersectionObserver(") && !page.contains("requestModule"), "the field waits to be seen; no walk through its parents");
    let mut st = vec!["status"];
    st.extend(target(&o));
    let shown = String::from_utf8_lossy(&rustpack(&st).stdout).to_string();
    assert!(shown.contains("en_US: transforms: grid_data_once NOT applied: Magento_Ui/js/grid/provider is not deployed; grid_rows_early off; pagebuilder_on_open applied (vendor_page_index); template_guard applied (core)"), "{shown}");
    let mut bad = vec!["build"];
    bad.extend(target(&o));
    bad.extend(["--transform", "nope=on"]);
    assert_eq!(rustpack(&bad).status.code(), Some(2));
    let _ = std::fs::remove_dir_all(out);
}

/// The line every bundle carries since 0.10.8.
const CREDIT: &str = "/*! Bundled by Rustpack, architected by Laurentius Judhianto | github.com/Storeframe/module-rustpack */\n";

/// The bundle file names (content hashes) rustpack 0.7.0 wrote for this fixture shop with every
/// switch off: a later version with its switches off must write the same bytes after the credit.
const NAMES_0_7_0: [&str; 5] = [
    "core.8a830a1ef2984168.js",
    "adminhtml_system_config_edit.5770bc72bb552102.js",
    "adminhtml_system_config_edit.vendor_page.20326ee90e5d4d02.js",
    "vendor_page_form.4c22e1bb027b34a2.js",
    "vendor_page_index.bb84bf0ae0d42e25.js",
];

/// The names the bundles below `out` would have without their credit line.
fn bundle_names(out: &Path) -> Vec<String> {
    let m = manifest(out);
    std::iter::once(&m["core"])
        .chain(m["handles"].as_object().unwrap().values())
        .map(|b| {
            let file = b["file"].as_str().unwrap();
            let text = std::fs::read_to_string(out.join("adminhtml/Vendor/admin/en_US/rustpack").join(file)).unwrap();
            let (before, after) = text.split_once(CREDIT).expect("every bundle carries the credit");
            assert!(before.is_empty() || before == "//# allFunctionsCalledOnLoad\n", "only the compile hint comes first: {before}");
            let rest = format!("{before}{after}");
            let hash = Sha256::digest(rest.as_bytes()).iter().take(8).fold(String::new(), |s, b| format!("{s}{b:02x}"));
            format!("{}.{hash}.js", file.rsplitn(3, '.').nth(2).unwrap())
        })
        .collect()
}

#[test]
fn with_the_switches_off_the_bundle_names_are_those_of_0_7_0() {
    let out = out_dir("names070");
    let o = out.to_string_lossy().to_string();
    let mut args = vec!["build"];
    args.extend(target(&o));
    assert!(rustpack(&args).status.success());
    assert_eq!(bundle_names(&out), NAMES_0_7_0, "default: every switch off");
    let _ = std::fs::remove_dir_all(&out);
    let mut off = args.clone();
    off.extend(["--transform", "pagebuilder_on_open=off"]);
    assert!(rustpack(&off).status.success());
    assert_eq!(bundle_names(&out), NAMES_0_7_0, "switched off by name");
    let _ = std::fs::remove_dir_all(&out);
    // switched on, only the bundle that holds the field changes
    args.extend(["--transform", "pagebuilder_on_open=on"]);
    assert!(rustpack(&args).status.success());
    let on = bundle_names(&out);
    assert_eq!(on[..4], NAMES_0_7_0[..4]);
    assert!(on[4].starts_with("vendor_page_index.") && on[4] != NAMES_0_7_0[4], "{on:?}");
    let _ = std::fs::remove_dir_all(out);
}

#[test]
fn status_refuses_a_changed_bundle() {
    let out = out_dir("status");
    let o = out.to_string_lossy().to_string();
    let mut args = vec!["build"];
    args.extend(target(&o));
    assert!(rustpack(&args).status.success());
    let m = manifest(&out);
    let f = out.join("adminhtml/Vendor/admin/en_US/rustpack").join(m["core"]["file"].as_str().unwrap());
    std::fs::write(f, "define('x',[],function(){});").unwrap();
    let mut st = vec!["status"];
    st.extend(target(&o));
    assert_eq!(rustpack(&st).status.code(), Some(4));
    let _ = std::fs::remove_dir_all(out);
}

#[test]
fn coverage_passes_and_fails_the_bar() {
    let out = out_dir("cov");
    let o = out.to_string_lossy().to_string();
    let mut ok = vec!["coverage"];
    ok.extend(target(&o));
    ok.extend(["--reference", REF, "--screen", "page=vendor_page_index"]);
    let r = rustpack(&ok);
    let text = String::from_utf8_lossy(&r.stdout);
    assert!(r.status.success(), "{text}");
    assert!(text.contains("| page | 100.0% | 5/6 |"), "mixin target left out of the reference: {text}");
    let mut bad = vec!["coverage"];
    bad.extend(target(&o));
    bad.extend(["--reference", REF, "--screen", "missing=vendor_page_index"]);
    let r = rustpack(&bad);
    let text = String::from_utf8_lossy(&r.stdout);
    assert_eq!(r.status.code(), Some(6), "{text}");
    assert!(text.contains("never bundled per spec: 1 (no file 1)"), "{text}");
    assert!(text.contains("miss Vendor_Base/js/select: named in code"), "{text}");
}

#[test]
fn version_and_usage() {
    let v = rustpack(&["--version"]);
    assert!(String::from_utf8_lossy(&v.stdout).starts_with(concat!("rustpack ", env!("CARGO_PKG_VERSION"), " (manifest format 1)")));
    assert_eq!(rustpack(&["build"]).status.code(), Some(2));
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dst = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), dst).unwrap();
        }
    }
}

fn build(out: &str, extra: &[&str]) -> Output {
    let mut args = vec!["build"];
    args.extend(target(out));
    args.extend(extra);
    rustpack(&args)
}

const CTX: &str = "adminhtml/Vendor/admin/en_US/rustpack";

#[test]
fn carry_forward_copies_previous_files_one_release_back() {
    let base = out_dir("carry");
    let (o1, o2, o3) = (base.join("r1"), base.join("r2"), base.join("r3"));
    assert!(build(&o1.to_string_lossy(), &[]).status.success());
    // release 1 had a page bundle the new build does not produce
    let mut m1 = manifest(&o1);
    let old = "define(\"Old/js/x\",[],function(){});\n;\n";
    let sha: String = {
        use sha2::Digest;
        use std::fmt::Write as _;
        sha2::Sha256::digest(old.as_bytes()).iter().fold(String::new(), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
    };
    let (file, min) = (format!("old_page.{}.js", &sha[..16]), format!("old_page.{}.min.js", &sha[..16]));
    m1["handles"]["old_page"] = serde_json::json!({"file": file, "min_file": min, "sha256": sha, "bytes": old.len(), "modules": ["Old/js/x"]});
    let d1 = o1.join(CTX);
    std::fs::write(d1.join(&file), old).unwrap();
    std::fs::write(d1.join(&min), old).unwrap();
    std::fs::write(d1.join("stray.js"), "not listed").unwrap();
    std::fs::write(d1.join("manifest.json"), serde_json::to_vec(&m1).unwrap()).unwrap();

    let r = build(&o2.to_string_lossy(), &["--previous", &o1.to_string_lossy()]);
    let text = String::from_utf8_lossy(&r.stdout);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    assert!(text.contains("carry-forward: 2 files"), "{text}");
    assert!(text.contains("against the previous release:") && text.contains("0 changed, 0 new, 1 gone; gone: old_page"), "{text}");
    assert!(text.contains("brotli: 0 bundles compressed now"), "every .br is taken from the previous release: {text}");
    let d2 = o2.join(CTX);
    assert_eq!(std::fs::read_to_string(d2.join(&file)).unwrap(), old);
    assert!(d2.join(&min).is_file());
    assert!(!d2.join("stray.js").exists(), "only files the previous manifest lists");
    let m2 = manifest(&o2);
    assert!(m2["handles"].get("old_page").is_none(), "carried files are not in the new manifest");
    assert!(!serde_json::to_string(&m2).unwrap().contains(&file));
    let mut st = vec!["status"];
    let o2s = o2.to_string_lossy().to_string();
    st.extend(target(&o2s));
    assert!(rustpack(&st).status.success(), "status accepts extra carried files");

    let r = build(&o3.to_string_lossy(), &["--previous", &o2.to_string_lossy()]);
    assert!(r.status.success());
    let text = String::from_utf8_lossy(&r.stdout);
    assert!(text.contains("carry-forward: 0 files"), "{text}");
    assert!(text.contains("0 changed, 0 new, 0 gone") && !text.contains(" 0 bundles unchanged"), "an unchanged release says so: {text}");
    assert!(text.contains("time by kind of work"), "{text}");
    assert!(!o3.join(CTX).join(&file).exists(), "one release back only");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn previous_equal_to_the_release_being_built_is_refused() {
    let out = out_dir("refuse");
    let o = out.to_string_lossy().to_string();
    let r = build(&o, &["--previous", &format!("{SHOP}/pub/static")]);
    assert_eq!(r.status.code(), Some(2), "{}", String::from_utf8_lossy(&r.stderr));
    assert!(String::from_utf8_lossy(&r.stderr).contains("release being built"));
    assert!(!out.join(CTX).exists(), "nothing written");
    assert!(build(&o, &[]).status.success());
    assert_eq!(build(&o, &["--previous", &o]).status.code(), Some(2), "previous = the output folder");
    let r = build(&o, &["--previous", &out.join("missing").to_string_lossy()]);
    assert!(r.status.success());
    assert!(String::from_utf8_lossy(&r.stdout).contains("nothing carried"));
    let _ = std::fs::remove_dir_all(out);
}

#[test]
fn equal_files_across_locales_are_hardlinks() {
    use std::os::unix::fs::MetadataExt;
    let base = out_dir("dedupe");
    let shop = base.join("shop");
    copy_dir(Path::new(SHOP), &shop);
    let theme = shop.join("pub/static/adminhtml/Vendor/admin");
    copy_dir(&theme.join("en_US"), &theme.join("nl_NL"));
    let out = base.join("out");
    let (shop_s, out_s) = (shop.to_string_lossy().to_string(), out.to_string_lossy().to_string());
    let r = rustpack(&["build", "--root", &shop_s, "--area", "adminhtml", "--theme", "Vendor/admin", "--out", &out_s]);
    let text = String::from_utf8_lossy(&r.stdout);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    assert!(text.contains("dedupe adminhtml:"), "{text}");
    let m = manifest(&out);
    let core = m["core"]["file"].as_str().unwrap();
    let ino = |p: PathBuf| std::fs::metadata(p).unwrap().ino();
    let en = out.join("adminhtml/Vendor/admin/en_US/rustpack");
    let nl = out.join("adminhtml/Vendor/admin/nl_NL/rustpack");
    assert_eq!(ino(en.join(core)), ino(nl.join(core)));
    assert_eq!(ino(en.join(core)), ino(en.join(m["core"]["min_file"].as_str().unwrap())));
    assert_ne!(ino(en.join("manifest.json")), ino(nl.join("manifest.json")));
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn configuration_form_gets_one_bundle_per_section() {
    let out = out_dir("sysconfig");
    let o = out.to_string_lossy().to_string();
    let mut args = vec!["build"];
    args.extend(target(&o));
    let r = rustpack(&args);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let m = manifest(&out);
    let form = modules(&m, &["handles", "adminhtml_system_config_edit"]);
    assert_eq!(form, vec!["Vendor_Page/js/config-form"], "the form handle holds its layout roots only");
    let section = modules(&m, &["handles", "adminhtml_system_config_edit.vendor_page"]);
    assert_eq!(
        section,
        vec!["Vendor_Page/js/config-button", "Vendor_Page/js/config-check", "Vendor_Page/js/config-pref"],
        "field frontend_model ($_template), an included group's (setTemplate), one through a DI preference"
    );
    assert!(section.iter().all(|id| !form.contains(id)), "config-check needs config-form, which stays in the form handle's bundle only");
    assert!(m["handles"].get("adminhtml_system_config_edit.vendor_plain").is_none(), "a section without frontend_model adds no bundle");
    let file = m["handles"]["adminhtml_system_config_edit.vendor_page"]["file"].as_str().unwrap();
    assert!(file.starts_with("adminhtml_system_config_edit.vendor_page.") && file.ends_with(".js"), "{file}");
    // `--handle` with the form handle builds its sections too
    let out2 = out_dir("sysconfig-one");
    let o2 = out2.to_string_lossy().to_string();
    let mut args = vec!["build", "--handle", "adminhtml_system_config_edit"];
    args.extend(target(&o2));
    assert!(rustpack(&args).status.success());
    let keys: Vec<String> = manifest(&out2)["handles"].as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, vec!["adminhtml_system_config_edit", "adminhtml_system_config_edit.vendor_page"]);
    let _ = std::fs::remove_dir_all(out);
    let _ = std::fs::remove_dir_all(out2);
}

fn store_target(theme: &'static str, out: &'static str) -> Vec<&'static str> {
    vec!["--root", SHOP, "--area", "frontend", "--theme", theme, "--locale", "en_US", "--out", out]
}

#[test]
fn storefront_theme_is_built_from_its_layout_and_branches_count_as_possible() {
    let out = out_dir("store");
    let o: &'static str = Box::leak(out.to_string_lossy().to_string().into_boxed_str());
    let mut args = vec!["build"];
    args.extend(store_target("Vendor/store", o));
    args.extend(["--transform", "template_guard=on"]);
    let r = rustpack(&args);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let shown = String::from_utf8_lossy(&r.stdout).to_string();
    assert!(
        shown.contains("frontend/Vendor/store/en_US: transforms: grid_data_once off; grid_rows_early off; pagebuilder_on_open off; template_guard off"),
        "admin features never act on the storefront: {shown}"
    );
    let m: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(out.join("frontend/Vendor/store/en_US/rustpack/manifest.json")).unwrap()).unwrap();
    assert_eq!(m["area"], "frontend");
    let core = modules(&m, &["core"]);
    for want in ["Vendor_Base/js/shop-core", "Vendor_Base/js/shop-global", "Vendor_Base/js/pushed"] {
        assert!(core.contains(&want.to_string()), "{want} missing from core {core:?}");
    }
    let page = modules(&m, &["handles", "vendor_shop_index"]);
    for want in ["Vendor_Base/js/shop-page", "Vendor_Base/js/aliased", "Vendor_Base/js/branch-mixin", "Vendor_Base/js/plain-mixin"] {
        assert!(page.contains(&want.to_string()), "{want} missing from {page:?}");
    }
    let all: Vec<String> = core.iter().chain(page.iter()).cloned().collect();
    for never in ["Vendor_Base/js/branch-target", "Vendor_Base/js/plain-target", "Vendor_Base/js/alt/widget", "Vendor_Base/js/v2/widget"] {
        assert!(!all.contains(&never.to_string()), "{never} must not be bundled");
    }
    let mut st = vec!["status"];
    st.extend(store_target("Vendor/store", o));
    assert!(rustpack(&st).status.success());
    let _ = std::fs::remove_dir_all(out);
}

#[test]
fn theme_without_requirejs_gets_no_bundles() {
    let out = out_dir("plain");
    let o: &'static str = Box::leak(out.to_string_lossy().to_string().into_boxed_str());
    let mut args = vec!["build"];
    args.extend(store_target("Vendor/plain", o));
    let r = rustpack(&args);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    assert!(String::from_utf8_lossy(&r.stdout).contains("frontend/Vendor/plain: no RequireJS on this theme, nothing built (1 locale folder(s) marked)"));
    let dir = out.join("frontend/Vendor/plain/en_US/rustpack");
    let names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, vec!["skip.json"], "the marker and nothing else");
    let skip: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("skip.json")).unwrap()).unwrap();
    assert_eq!(skip, serde_json::json!({"format": 1, "deployed_version": "1700000000", "reason": "no-requirejs"}));
    let mut st = vec!["status"];
    st.extend(store_target("Vendor/plain", o));
    let s = rustpack(&st);
    assert!(s.status.success());
    assert!(String::from_utf8_lossy(&s.stdout).contains("en_US: no RequireJS on this theme"));
    // its parent theme, which keeps RequireJS, and the admin are built as before
    let mut parent = vec!["build"];
    parent.extend(store_target("Vendor/store", o));
    assert!(rustpack(&parent).status.success());
    assert!(out.join("frontend/Vendor/store/en_US/rustpack/manifest.json").is_file());
    let _ = std::fs::remove_dir_all(out);
}

#[test]
fn area_is_adminhtml_or_frontend_only() {
    let out = out_dir("area");
    let o = out.to_string_lossy().to_string();
    for bad in ["base", "Frontend", "webapi_rest", "../adminhtml", ""] {
        let r = rustpack(&["build", "--root", SHOP, "--area", bad, "--theme", "Vendor/admin", "--locale", "en_US", "--out", &o]);
        assert_eq!(r.status.code(), Some(2), "--area {bad:?}");
        assert!(!out.exists(), "nothing written for --area {bad:?}");
    }
}

#[test]
fn locale_and_handle_are_single_plain_names() {
    let out = out_dir("segment");
    let o = out.to_string_lossy().to_string();
    let abs = out.join("elsewhere").to_string_lossy().to_string();
    for bad in ["..", ".", "../en_US", "en_US/..", "a/b", "a\\b", "", abs.as_str()] {
        for cmd in ["build", "status"] {
            let r = rustpack(&[cmd, "--root", SHOP, "--area", "adminhtml", "--theme", "Vendor/admin", "--locale", bad, "--out", &o]);
            assert_eq!(r.status.code(), Some(2), "{cmd} --locale {bad:?}");
        }
        let mut args = vec!["build"];
        args.extend(target(&o));
        args.extend(["--handle", bad]);
        assert_eq!(rustpack(&args).status.code(), Some(2), "--handle {bad:?}");
        assert!(!out.exists(), "nothing written for {bad:?}");
    }
    // a refused command line is explained once
    let r = rustpack(&["build", "--root", SHOP, "--area", "adminhtml", "--theme", "Vendor/admin", "--locale", ".."]);
    let err = String::from_utf8_lossy(&r.stderr);
    assert_eq!(err.matches("error:").count(), 1, "{err}");
    assert!(!err.contains("rustpack: usage"), "{err}");
    // a handle with a section keeps its dot
    let mut args = vec!["build"];
    args.extend(target(&o));
    args.extend(["--handle", "adminhtml_system_config_edit.vendor_page"]);
    assert!(rustpack(&args).status.success());
    let _ = std::fs::remove_dir_all(out);
}

#[test]
fn split_writes_a_later_part_and_without_names_the_build_is_unchanged() {
    let out = out_dir("split");
    let o = out.to_string_lossy().to_string();
    let mut args = vec!["build"];
    args.extend(target(&o));
    assert!(rustpack(&args).status.success());
    let plain = std::fs::read(out.join(CTX).join("manifest.json")).unwrap();
    let whole = modules(&manifest(&out), &["handles", "vendor_page_index"]);
    let file = std::env::temp_dir().join(format!("rustpack-it-split-{}.json", std::process::id()));
    let split_path = file.to_string_lossy().to_string();
    // no names, an unknown handle, ids the bundle does not hold, every id of the bundle: today's build
    let all = serde_json::json!({"vendor_page_index": whole}).to_string();
    for text in ["{}", r#"{"nope_index":["Vendor_Page/js/umd"]}"#, r#"{"vendor_page_index":[]}"#, all.as_str()] {
        std::fs::write(&file, text).unwrap();
        let mut a = args.clone();
        a.extend(["--split", split_path.as_str()]);
        let r = rustpack(&a);
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        assert!(String::from_utf8_lossy(&r.stdout).contains("split: 0 handle bundle(s) got a later part"));
        assert_eq!(std::fs::read(out.join(CTX).join("manifest.json")).unwrap(), plain, "{text}");
    }
    std::fs::write(&file, r#"{"vendor_page_index":["Vendor_Page/js/umd","Gone/js/removed"]}"#).unwrap();
    let mut a = args.clone();
    a.extend(["--split", split_path.as_str()]);
    let r = rustpack(&a);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    assert!(String::from_utf8_lossy(&r.stdout).contains("split: 1 handle bundle(s) got a later part"));
    let m = manifest(&out);
    let now = modules(&m, &["handles", "vendor_page_index"]);
    let later = modules(&m, &["handles", "vendor_page_index.rp-later"]);
    assert_eq!(now, vec!["Vendor_Page/js/umd", "Vendor_Page/js/umd-dep"], "the named id and what it loads");
    assert!(later.contains(&"Vendor_Page/js/page".to_string()) && !later.iter().any(|id| now.contains(id)));
    let mut both = [now, later].concat();
    both.sort();
    assert_eq!(both, whole, "no id lost, none twice");
    assert_eq!(m["core"], serde_json::from_slice::<serde_json::Value>(&plain).unwrap()["core"], "core is never split");
    assert!(out.join(CTX).join(m["handles"]["vendor_page_index.rp-later"]["file"].as_str().unwrap()).is_file());
    let mut st = vec!["status"];
    st.extend(target(&o));
    assert!(rustpack(&st).status.success(), "the later part is a listed, checked bundle");
    // a bundle none of whose ids is named moves to the later part whole
    std::fs::write(&file, r#"{"vendor_page_index":["Gone/js/removed"]}"#).unwrap();
    assert!(rustpack(&a).status.success());
    let m = manifest(&out);
    assert!(m["handles"]["vendor_page_index"].is_null());
    assert_eq!(modules(&m, &["handles", "vendor_page_index.rp-later"]), whole);
    // storefront: the file is not read
    let storefront =
        ["build", "--root", SHOP, "--area", "frontend", "--theme", "Vendor/store", "--locale", "en_US", "--out", o.as_str(), "--split", "/nonexistent/split.json"];
    assert!(rustpack(&storefront).status.success());
    std::fs::write(&file, "not json").unwrap();
    assert_eq!(rustpack(&a).status.code(), Some(3), "an unreadable split file is an input error");
    let _ = std::fs::remove_file(file);
    let _ = std::fs::remove_dir_all(out);
}

#[test]
fn dev_symlinks_lists_sources_and_without_it_the_manifest_has_none() {
    let plain = out_dir("devoff");
    assert!(build(&plain.to_string_lossy(), &[]).status.success());
    let text = std::fs::read_to_string(plain.join(CTX).join("manifest.json")).unwrap();
    assert!(!text.contains("\"sources\""));
    assert!(!plain.join(CTX).join("dev-sources.json").exists(), "no dev-sources.json without the flag");
    let dev = out_dir("devon");
    let r = build(&dev.to_string_lossy(), &["--dev-symlinks"]);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let m = manifest(&dev);
    assert!(!std::fs::read_to_string(dev.join(CTX).join("manifest.json")).unwrap().contains("\"sources\""), "the manifest lists no sources");
    let list: serde_json::Value = serde_json::from_slice(&std::fs::read(dev.join(CTX).join("dev-sources.json")).unwrap()).unwrap();
    assert_eq!(list["format"], 1);
    let files = list["files"].as_array().unwrap();
    let paths: Vec<&str> = files.iter().map(|f| f["path"].as_str().unwrap()).collect();
    let mut sorted = paths.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(paths, sorted, "sorted by path, each once");
    for s in files {
        let path = s["path"].as_str().unwrap();
        let f = Path::new(SHOP).join("pub/static/adminhtml/Vendor/admin/en_US").join(path);
        assert_eq!(s["size"].as_u64().unwrap(), std::fs::metadata(&f).unwrap().len(), "{path}");
        assert_eq!(s.as_object().unwrap().len(), 3, "path, size and mtime only");
    }
    for id in modules(&m, &["core"]).iter().filter(|id| !id.contains('!')) {
        assert!(paths.iter().any(|p| p.strip_suffix(".min.js").or_else(|| p.strip_suffix(".js")) == Some(id.as_str())), "{id} listed");
    }
    // files the build examined but kept out of every bundle are listed too
    let mut bundled: Vec<String> = modules(&m, &["core"]);
    for h in m["handles"].as_object().unwrap().keys() {
        bundled.extend(modules(&m, &["handles", h.as_str()]));
    }
    let out = |p: &&str| !bundled.iter().any(|id| p.strip_suffix(".min.js") == Some(id.as_str()) || p.ends_with(".html"));
    assert!(paths.iter().filter(|p| out(p)).count() > 0 && paths.contains(&"Vendor_Base/js/legacy.min.js"), "{paths:?}");
    let without: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(m["core"]["sha256"], without["core"]["sha256"], "the same bundle bytes");
    let _ = std::fs::remove_dir_all(plain);
    let _ = std::fs::remove_dir_all(dev);
}
