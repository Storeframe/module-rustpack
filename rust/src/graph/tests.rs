use super::*;

/// A deployed theme/locale folder in a fresh temp dir.
pub(crate) fn fixture(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rustpack-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (rel, body) in files {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }
    dir
}

const CONFIG: &str = "(function(require){(function(){var config={map:{'*':{'alias':'Mod/js/real'}},\
paths:{'jquery/ui':'jquery/jquery-ui','cdn':'https://cdn.test/x'},shim:{'legacy':['jquery']},\
config:{mixins:{'Mod/js/target':{'Mod/js/target-mixin':true}}},bundles:{'other':['Mod/js/inother']},deps:['Mod/js/global']};\
require.config(config);})();})(require);";

fn graph(name: &str) -> (PathBuf, Graph) {
    let d = fixture(
        name,
        &[
            ("requirejs-config.min.js", CONFIG),
            ("requirejs-min-resolver.min.js", ""),
            ("Mod/js/page.min.js", "define(['alias','./target','legacy','text!Mod/t.html','jquery/ui','Mod/js/umd','cdn/lib','Mod/js/inother'],function(){});"),
            ("Mod/js/real.min.js", "define(['jquery'],function(){});"),
            ("Mod/js/target.min.js", "define([],function(){});"),
            ("Mod/js/target-mixin.min.js", "define(['Mod/js/mixdep'],function(){});"),
            ("Mod/js/mixdep.min.js", "define([],function(){});"),
            ("Mod/js/inother.min.js", "define([],function(){});"),
            ("Mod/js/global.min.js", "'use strict';define([],function(){});"),
            ("Mod/js/umd.min.js", "(function(f){if(typeof define==='function'&&define.amd){define(['Mod/js/mixdep'],f);}else{f();}})(function(){});"),
            ("legacy.min.js", "window.Legacy=1;"),
            ("jquery.min.js", "define('jquery',[],function(){});"),
            ("jquery/jquery-ui.min.js", "define(['jquery'],function(){});"),
            ("text.min.js", "define([],function(){});"),
            ("js/bundle/bundle0.min.js", "define('x',[],function(){});"),
        ],
    );
    let g = Graph::load(&d, 2).unwrap();
    (d, g)
}

#[test]
fn spec_exclusions() {
    let (d, g) = graph("excl");
    let c = g.closure([&"Mod/js/page".to_string()]);
    assert_eq!(c["Mod/js/page"], Status::Bundle("Mod/js/page.min.js".into()));
    assert_eq!(c["Mod/js/real"], Status::Bundle("Mod/js/real.min.js".into()), "map applied");
    assert_eq!(c["Mod/js/target"], Status::Excluded(Exclusion::MixinTarget));
    assert_eq!(c["Mod/js/target-mixin"], Status::Bundle("Mod/js/target-mixin.min.js".into()), "mixins of a reached target are reached");
    assert_eq!(c["Mod/js/mixdep"], Status::Bundle("Mod/js/mixdep.min.js".into()));
    assert_eq!(c["legacy"], Status::Excluded(Exclusion::Shim));
    assert_eq!(c["jquery"], Status::Excluded(Exclusion::Named), "reached through the shim");
    assert_eq!(c["text!Mod/t.html"], Status::Excluded(Exclusion::Plugin));
    assert_eq!(c["text"], Status::Bundle("text.min.js".into()), "the plugin module itself");
    assert_eq!(c["jquery/ui"], Status::Excluded(Exclusion::PathsKey));
    assert_eq!(c["Mod/js/umd"], Status::Excluded(Exclusion::NotSingleDefine));
    assert_eq!(c["cdn/lib"], Status::Excluded(Exclusion::Url));
    assert_eq!(c["Mod/js/inother"], Status::Excluded(Exclusion::BundlesEntry));
    assert_eq!(g.status("js/bundle/bundle0"), Status::Excluded(Exclusion::JsBundle));
    assert_eq!(g.status("Mod/js/nothere"), Status::Missing);
    assert_eq!(g.deps, vec!["Mod/js/global"]);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_template_listed_under_bundles_is_not_packed() {
    let d = fixture(
        "tplbundles",
        &[
            ("requirejs-config.min.js", "require.config({paths:{'text':'mage/requirejs/text'},bundles:{'other':['text!Mod/template/a.html']}});"),
            ("requirejs-min-resolver.min.js", ""),
            ("mage/requirejs/text.min.js", "define([],function(){});"),
            ("Mod/template/a.html", "<a/>"),
            ("Mod/template/b.html", "<b/>"),
        ],
    );
    let mut g = Graph::load(&d, 1).unwrap();
    g.templates = true;
    assert_eq!(g.status("text!Mod/template/a.html"), Status::Excluded(Exclusion::Plugin));
    assert_eq!(g.status("text!Mod/template/b.html"), Status::Bundle("Mod/template/b.html".into()));
    let _ = std::fs::remove_dir_all(d);
}

#[cfg(unix)]
#[test]
fn files_outside_the_folder_by_real_path() {
    let (d, g) = graph("outside");
    let other = d.with_extension("elsewhere");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("x.min.js"), "define([],function(){});").unwrap();
    std::os::unix::fs::symlink(other.join("x.min.js"), d.join("Mod/js/linked.min.js")).unwrap();
    let g2 = Graph::load(&d, 1).unwrap();
    assert_eq!(g2.status("Mod/js/linked"), Status::Excluded(Exclusion::Outside));
    drop(g);
    let _ = std::fs::remove_dir_all(d);
    let _ = std::fs::remove_dir_all(other);
}

#[test]
fn remembered_answers_follow_the_feature_flags() {
    let (d, mut g) = graph("memo");
    let first = g.closure([&"Mod/js/page".to_string()]);
    assert_eq!(g.closure([&"Mod/js/page".to_string()]), first, "asked twice, answered the same");
    assert_eq!(g.status("Mod/js/umd"), Status::Excluded(Exclusion::NotSingleDefine));
    assert_eq!(g.status("jquery"), Status::Excluded(Exclusion::Named));
    g.shapes = true;
    assert_eq!(g.status("Mod/js/umd"), Status::Bundle("Mod/js/umd.min.js".into()), "a flag set later is not answered from before");
    assert!(g.edges("Mod/js/page").contains(&"Mod/js/real".to_string()));
    g.shapes = false;
    assert_eq!(g.status("Mod/js/umd"), Status::Excluded(Exclusion::NotSingleDefine));
    assert_eq!(g.closure([&"Mod/js/page".to_string()]), first);
    assert_eq!(g.content_sha("Mod/js/real.min.js"), Some(crate::bundle::sha256(b"define(['jquery'],function(){});")));
    assert_eq!(g.content_sha("Mod/js/nothere.min.js"), None);
    let _ = std::fs::remove_dir_all(d);
}

/// A Magento root as developer mode leaves it: sources below `lib/web`, a module's `view/<area>/web`
/// and outside any `web/` folder, and a deployed theme/locale folder whose files are links.
#[cfg(unix)]
pub(crate) fn dev_shop(name: &str) -> (PathBuf, PathBuf) {
    let root = fixture(
        &format!("dev-{name}"),
        &[
            ("pub/static/frontend/V/t/en_US/requirejs-config.js", "require.config({paths:{'text':'mage/requirejs/text'}});"),
            ("pub/static/frontend/V/t/en_US/mage/requirejs/text.js", "define([],function(){});"),
            ("pub/static/frontend/V/t/en_US/Mod/js/plain.js", "define([],function(){});"),
            ("pub/static/frontend/V/t/en_US/requirejs/require.js", "var requirejs;"),
            ("lib/web/jquery/jquery.cookie.js", "define(['jquery'],function(){});"),
            ("lib/web/mage/utils/x.js", "define([],function(){});"),
            ("lib/web/mage/t.html", "<b/>"),
            ("lib/web/.hidden.js", "define([],function(){});"),
            ("app/code/V/M/view/frontend/web/js/m.js", "define([],function(){});"),
            ("app/code/V/M/view/frontend/web/js/evil.php", "define([],function(){});"),
            ("app/code/V/M/etc/x.js", "define([],function(){});"),
            ("app/etc/env.php", "<?php return [];"),
            ("app/etc/evil.js", "define([],function(){});"),
            (".env", "SECRET=1"),
        ],
    );
    let dir = root.join("pub/static/frontend/V/t/en_US");
    (root, dir)
}

/// Links `dir/<rel>` to `target`, creating the parent folders.
#[cfg(unix)]
pub(crate) fn link(dir: &Path, rel: &str, target: impl AsRef<Path>) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(target, p).unwrap();
}

/// The graph of `dir` with developer-mode links followed below `root`.
#[cfg(unix)]
fn dev_graph(root: &Path, dir: &Path) -> Graph {
    let mut g = Graph::load(dir, 1).unwrap();
    g.templates = true;
    g.follow_dev_links(root);
    g
}

#[cfg(unix)]
#[test]
fn env_php_refused() {
    let (root, dir) = dev_shop("envphp");
    link(&dir, "Mod/js/env.js", root.join("app/etc/env.php"));
    link(&dir, "Mod/js/envjs.php.js", root.join("app/etc/evil.js"));
    let g = dev_graph(&root, &dir);
    assert_eq!(g.status("Mod/js/env"), Status::Excluded(Exclusion::Outside));
    assert_eq!(g.status("Mod/js/envjs.php"), Status::Excluded(Exclusion::Outside), "app/etc has no web folder");
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn dotenv_refused() {
    let (root, dir) = dev_shop("dotenv");
    link(&dir, "Mod/js/dot.js", "../../../../../../../../.env");
    link(&dir, "Mod/js/hidden.js", root.join("lib/web/.hidden.js"));
    assert!(std::fs::canonicalize(dir.join("Mod/js/dot.js")).unwrap().ends_with(".env"), "the relative link reaches .env");
    let g = dev_graph(&root, &dir);
    assert_eq!(g.status("Mod/js/dot"), Status::Excluded(Exclusion::Outside));
    assert_eq!(g.status("Mod/js/hidden"), Status::Excluded(Exclusion::Outside), "a dotfile, even in lib/web");
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn js_to_php_refused() {
    let (root, dir) = dev_shop("jsphp");
    link(&dir, "Mod/js/evil.js", root.join("app/code/V/M/view/frontend/web/js/evil.php"));
    let g = dev_graph(&root, &dir);
    assert_eq!(g.status("Mod/js/evil"), Status::Excluded(Exclusion::Outside), "the extension must stay .js");
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn chain_leaving_tree_refused() {
    let (root, dir) = dev_shop("chain");
    // first hop inside lib/web, final target outside every web folder
    link(&root, "lib/web/hop.js", root.join("app/etc/env.php"));
    link(&root, "lib/web/hop2.js", root.join("app/etc/evil.js"));
    link(&root, "lib/web/hop3.js", root.join("app/code/V/M/etc/x.js"));
    link(&dir, "Mod/js/a.js", root.join("lib/web/hop.js"));
    link(&dir, "Mod/js/b.js", root.join("lib/web/hop2.js"));
    link(&dir, "Mod/js/c.js", root.join("lib/web/hop3.js"));
    let g = dev_graph(&root, &dir);
    for id in ["Mod/js/a", "Mod/js/b", "Mod/js/c"] {
        assert_eq!(g.status(id), Status::Excluded(Exclusion::Outside), "{id}");
    }
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn dangling_refused() {
    let (root, dir) = dev_shop("dangling");
    link(&dir, "Mod/js/gone.js", root.join("lib/web/mage/utils/gone.js"));
    link(&dir, "Mod/js/folder.js", root.join("lib/web/mage"));
    let g = dev_graph(&root, &dir);
    // neither can be read as a file: both stay out of every bundle
    assert_eq!(g.status("Mod/js/gone"), Status::Missing);
    assert_eq!(g.status("Mod/js/folder"), Status::Missing);
    let gone = dir.join("Mod/js/gone.js");
    assert!(!allowed_dev_target(&root, &gone, &root.join("lib/web/mage/utils/gone.js")), "no target");
    let folder = std::fs::canonicalize(dir.join("Mod/js/folder.js")).unwrap();
    assert!(!allowed_dev_target(&root, &dir.join("Mod/js/folder.js"), &folder), "a folder is not a regular file");
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn lib_web_accepted() {
    let (root, dir) = dev_shop("libweb");
    link(&dir, "mage/utils/x.js", root.join("lib/web/mage/utils/x.js"));
    let g = dev_graph(&root, &dir);
    assert_eq!(g.status("mage/utils/x"), Status::Bundle("mage/utils/x.js".into()));
    assert_eq!(g.status("Mod/js/plain"), Status::Bundle("Mod/js/plain.js".into()), "a regular file inside the folder, as before");
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn module_view_web_accepted() {
    let (root, dir) = dev_shop("modweb");
    link(&dir, "V_M/js/m.js", root.join("app/code/V/M/view/frontend/web/js/m.js"));
    // a relative link and a chain that stays inside the allowed tree
    link(&root, "lib/web/to-module.js", "../../app/code/V/M/view/frontend/web/js/m.js");
    link(&dir, "V_M/js/via.js", root.join("lib/web/to-module.js"));
    let g = dev_graph(&root, &dir);
    assert_eq!(g.status("V_M/js/m"), Status::Bundle("V_M/js/m.js".into()));
    assert_eq!(g.status("V_M/js/via"), Status::Bundle("V_M/js/via.js".into()));
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn template_lib_web_accepted() {
    let (root, dir) = dev_shop("tplweb");
    link(&dir, "Mod/template/t.html", root.join("lib/web/mage/t.html"));
    link(&dir, "Mod/template/env.html", root.join("app/etc/env.php"));
    let g = dev_graph(&root, &dir);
    assert_eq!(g.status("text!Mod/template/t.html"), Status::Bundle("Mod/template/t.html".into()));
    assert_eq!(g.status("text!Mod/template/env.html"), Status::Excluded(Exclusion::Plugin), "not packed");
    let mut off = Graph::load(&dir, 1).unwrap();
    off.templates = true;
    assert_eq!(off.status("text!Mod/template/t.html"), Status::Excluded(Exclusion::Plugin), "without the flag a link is not packed");
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn flag_off_link_outside() {
    let (root, dir) = dev_shop("flagoff");
    link(&dir, "mage/utils/x.js", root.join("lib/web/mage/utils/x.js"));
    link(&dir, "V_M/js/m.js", root.join("app/code/V/M/view/frontend/web/js/m.js"));
    let g = Graph::load(&dir, 1).unwrap();
    assert_eq!(g.status("mage/utils/x"), Status::Excluded(Exclusion::Outside));
    assert_eq!(g.status("V_M/js/m"), Status::Excluded(Exclusion::Outside));
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn examined_files_are_every_reached_file_kept_in_or_out_by_what_it_holds() {
    let (d, g) = graph("examined");
    let other = d.with_extension("elsewhere");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("x.min.js"), "define([],function(){});").unwrap();
    std::os::unix::fs::symlink(other.join("x.min.js"), d.join("Mod/js/linked.min.js")).unwrap();
    let g = {
        drop(g);
        Graph::load(&d, 1).unwrap()
    };
    assert!(g.examined_files().is_empty(), "nothing asked yet");
    g.closure([&"Mod/js/page".to_string(), &"Mod/js/linked".to_string(), &"js/bundle/bundle0".to_string()]);
    assert_eq!(
        g.examined_files(),
        vec![
            "Mod/js/inother.min.js",
            "Mod/js/mixdep.min.js",
            "Mod/js/page.min.js",
            "Mod/js/real.min.js",
            "Mod/js/target-mixin.min.js",
            "Mod/js/target.min.js",
            "Mod/js/umd.min.js",
            "jquery.min.js",
            "jquery/jquery-ui.min.js",
            "legacy.min.js",
            "text.min.js",
        ],
        "bundled and kept-out files, sorted, each once; not the link outside the folder, the URL, js/bundle, the missing template"
    );
    let _ = std::fs::remove_dir_all(d);
    let _ = std::fs::remove_dir_all(other);
}

#[cfg(unix)]
#[test]
fn folder_links_that_lead_back_are_not_walked_again() {
    let (d, plain) = graph("walk-loop");
    let files = plain.file_counts().0;
    std::os::unix::fs::symlink(".", d.join("self")).unwrap();
    std::os::unix::fs::symlink("..", d.join("Mod/js/up")).unwrap();
    std::os::unix::fs::symlink(&d, d.join("Mod/top")).unwrap();
    let g = Graph::load(&d, 2).unwrap();
    assert_eq!(g.file_counts().0, files, "every file once, under its own name: {:?}", g.files.keys().collect::<Vec<_>>());
    // a link to a folder that is not above it is still followed
    std::os::unix::fs::symlink("js", d.join("Mod/also")).unwrap();
    let g = Graph::load(&d, 2).unwrap();
    assert!(g.files.contains_key("Mod/also/page.min.js"));
    let _ = std::fs::remove_dir_all(d);
}

#[cfg(unix)]
#[test]
fn a_file_that_is_there_and_cannot_be_read_fails_the_load() {
    use std::os::unix::fs::PermissionsExt;
    let (d, _) = graph("unreadable");
    let locked = d.join("Mod/js/real.min.js");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    // a user who may read every file (root) cannot see this failure
    if std::fs::read(&locked).is_err() {
        for threads in [1, 4] {
            let Err(e) = Graph::load(&d, threads) else { panic!("an unreadable file must fail the load") };
            assert!(e.contains("Mod/js/real.min.js"), "{e}");
        }
    }
    // a name that leads to no file is not an error: its id has no file
    std::fs::remove_file(&locked).unwrap();
    std::os::unix::fs::symlink(d.join("nowhere.js"), &locked).unwrap();
    let g = Graph::load(&d, 4).unwrap();
    assert_eq!(g.status("Mod/js/real"), Status::Missing);
    let _ = std::fs::remove_dir_all(d);
}
