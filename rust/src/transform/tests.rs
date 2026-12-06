use super::*;
use crate::graph::tests::fixture;

const TEMPLATE: &str = include_str!("../../tests/fixtures/transform/template.min.js");
const PROVIDER: &str = include_str!("../../tests/fixtures/transform/grid-provider.min.js");
const PB: &str = include_str!("../../tests/fixtures/transform/pagebuilder-wysiwyg.min.js");

const GRID: &str = "Magento_Ui/js/grid/provider";
const PBW: &str = "Magento_PageBuilder/js/form/element/wysiwyg";
/// sha256 of the stock field with the `pagebuilder_on_open` edits applied: the text a bundle holds.
const PB_SEEN_SHA: &str = "c62e19ef20e8a681f3222ab04d6104119eb11149ff763df465c3fa5e8aed51f6";

fn shop(name: &str, mixin: &str) -> (std::path::PathBuf, Graph) {
    let cfg = format!("require.config({{config:{{mixins:{{'{mixin}':{{'X/js/m':true}}}}}}}});");
    let d = fixture(
        name,
        &[
            ("requirejs-config.min.js", cfg.as_str()),
            ("requirejs-min-resolver.min.js", ""),
            ("mage/utils/template.min.js", TEMPLATE),
            ("Magento_Ui/js/grid/provider.min.js", PROVIDER),
            ("Magento_PageBuilder/js/form/element/wysiwyg.min.js", PB),
            ("X/js/m.min.js", "define([],function(){});"),
        ],
    );
    let g = Graph::load(&d, 1).unwrap();
    (d, g)
}

fn all_on() -> BTreeMap<String, bool> {
    names(ALL).into_iter().map(|n| (n.to_string(), true)).collect()
}

fn bundles() -> (BTreeMap<String, String>, BTreeMap<String, BTreeMap<String, String>>) {
    let core = BTreeMap::from([("mage/utils/template".to_string(), "mage/utils/template.min.js".to_string())]);
    let pb = BTreeMap::from([("Magento_PageBuilder/js/form/element/wysiwyg".to_string(), "Magento_PageBuilder/js/form/element/wysiwyg.min.js".to_string())]);
    let handles = BTreeMap::from([
        ("cms_page_edit".to_string(), pb.clone()),
        ("catalog_product_edit".to_string(), pb),
        ("sales_order_view".to_string(), BTreeMap::new()),
        ("sales_order_index".to_string(), BTreeMap::from([(GRID.to_string(), format!("{GRID}.min.js"))])),
    ]);
    (core, handles)
}

#[test]
fn every_feature_applies_to_the_source_it_was_proven_on() {
    let (d, g) = shop("tr-ok", "Some/js/other");
    let (core, handles) = bundles();
    let p = plan(&g, &all_on(), &core, &handles, ALL);
    let tg = &p.applied["template_guard"];
    assert!(tg.applied && tg.bundles == vec!["core"] && tg.sources["mage/utils/template"] == TEMPLATE_SHA, "{tg:?}");
    let tpl = &p.sources["mage/utils/template"];
    assert!(tpl.contains(r"parsedTmpl=/^[ \t\n\r]*[{\[n]/.test(tmpl)?JSON.parse(tmpl):0;") && !tpl.contains("parsedTmpl=JSON.parse(tmpl);"));
    let grow: usize = ALL[0].rules[0].edits.iter().map(|e| e.to.len() - e.from.len()).sum();
    assert_eq!(tpl.len(), TEMPLATE.len() + grow, "nothing else changed");
    assert!(
        tpl.contains("if(hasStringTmpls){template=function(tmpl,$){if(!(tmpl in template.rpt)){") && tpl.contains("eval('`'+tmpl+'`');};template.rpt=Object.create(null);")
    );
    let body = &tpl[tpl.find("template=function(tmpl,$){").unwrap()..];
    let body = &body[..body.find("};template.rpt=").unwrap()];
    assert!(!body.contains("var ") && !body.contains("catch"), "the function holding the eval declares no name: {body}");
    let gd = &p.applied["grid_data_once"];
    assert!(gd.applied && gd.bundles.is_empty() && gd.sources["Magento_Ui/js/grid/provider"] == PROVIDER_SHA, "proof only: {gd:?}");
    let ge = &p.applied["grid_rows_early"];
    assert!(ge.applied && ge.bundles == vec!["sales_order_index"] && ge.sources[GRID] == PROVIDER_SHA, "{ge:?}");
    let gs = &p.sources[GRID];
    let grow: usize = ALL[2].rules[0].edits.iter().map(|e| e.to.len() - e.from.len()).sum();
    assert_eq!(gs.len(), PROVIDER.len() + grow, "nothing else changed");
    assert!(gs.contains("resolver(this.reload,this);this.rpArm();return this;},rpArm:function(){") && gs.contains("return null;},initStorage:function(){"));
    assert!(gs.contains("var request=this.rpTake(options)||this.storage().getData(this.params,options);this.trigger('reload');"));
    assert_eq!(crate::jsfile::analyze(gs).deps, crate::jsfile::analyze(PROVIDER).deps);
    let pb = &p.applied["pagebuilder_on_open"];
    assert_eq!(pb.bundles, vec!["catalog_product_edit", "cms_page_edit"]);
    assert_eq!(pb.sources[PBW], PB_WYSIWYG_SHA);
    assert_eq!(crate::bundle::sha256_hex(p.sources[PBW].as_bytes()), PB_SEEN_SHA);
    assert_eq!(
        describe(&p.applied),
        "grid_data_once applied; grid_rows_early applied (sales_order_index); pagebuilder_on_open applied (catalog_product_edit, cms_page_edit); template_guard applied (core)"
    );
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_switched_off_feature_is_recorded_off() {
    let (d, g) = shop("tr-off", "Some/js/other");
    let (core, handles) = bundles();
    let p = plan(&g, &BTreeMap::new(), &core, &handles, ALL);
    assert!(p.sources.is_empty());
    assert!(p.applied.values().all(|a| !a.on && !a.applied && a.reason.is_none() && a.sources.is_empty()));
    assert_eq!(describe(&p.applied), "grid_data_once off; grid_rows_early off; pagebuilder_on_open off; template_guard off");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_mixin_target_is_refused_for_that_feature_only() {
    for target in ["mage/utils/template", "Magento_Ui/js/grid/provider", "Magento_PageBuilder/js/form/element/wysiwyg"] {
        let (d, g) = shop(&format!("tr-mix-{}", target.len()), target);
        let (mut core, mut handles) = bundles();
        // the analysis leaves a mixin target out of every bundle
        core.remove(target);
        for m in handles.values_mut() {
            m.remove(target);
        }
        let p = plan(&g, &all_on(), &core, &handles, ALL);
        let refused: Vec<&String> = p.applied.iter().filter(|(_, a)| !a.applied).map(|(n, _)| n).collect();
        // every feature with a rule on the target, and no other
        let want: Vec<&str> = ALL.iter().filter(|t| t.rules.iter().any(|r| r.module == target)).map(|t| t.name).collect();
        assert_eq!(refused, want, "{target}: {:?}", p.applied);
        for name in refused {
            let a = &p.applied[name];
            assert_eq!(a.reason.as_deref(), Some(format!("{target} is a mixin target (refused)").as_str()));
            assert!(a.on && a.sources.is_empty() && a.bundles.is_empty());
        }
        assert!(!p.sources.contains_key(target));
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn another_source_or_no_bundle_is_not_applied() {
    let (d, g) = shop("tr-src", "Some/js/other");
    std::fs::write(d.join("mage/utils/template.min.js"), TEMPLATE.replace("'use strict';", "'use strict'; ")).unwrap();
    let g2 = Graph::load(&d, 1).unwrap();
    let (core, mut handles) = bundles();
    let p = plan(&g2, &all_on(), &core, &handles, ALL);
    let r = p.applied["template_guard"].reason.clone().unwrap();
    assert!(r.starts_with("mage/utils/template: source sha256 ") && r.ends_with("is not one this feature was proven on"), "{r}");
    assert!(p.applied["pagebuilder_on_open"].applied, "other features unaffected");
    handles.values_mut().for_each(BTreeMap::clear);
    let p = plan(&g, &all_on(), &core, &handles, ALL);
    assert_eq!(p.applied["pagebuilder_on_open"].reason.as_deref(), Some("Magento_PageBuilder/js/form/element/wysiwyg is in no bundle"));
    assert!(p.applied["grid_data_once"].applied, "a proof-only rule needs no bundle");
    assert_eq!(p.applied["grid_rows_early"].reason.as_deref(), Some("Magento_Ui/js/grid/provider is in no bundle"));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn pagebuilder_on_open_builds_when_seen_or_on_edit_and_nowhere_else() {
    let rules = ALL.iter().find(|t| t.name == "pagebuilder_on_open").unwrap().rules;
    assert_eq!(rules.len(), 1, "one rule: the field module only");
    let rule = &rules[0];
    assert_eq!((rule.module, rule.proven), (PBW, &[PB_WYSIWYG_SHA][..]));
    assert_eq!(rule.edits.len(), 2, "initialize and the Edit button");
    for e in rule.edits {
        assert_eq!(PB.matches(e.from).count(), 1, "{}", e.from);
    }
    let out = apply(PB, rule.edits).unwrap();
    assert_eq!(apply(&out, rule.edits), None, "applies exactly once");
    let grow: usize = rule.edits.iter().map(|e| e.to.len() - e.from.len()).sum();
    assert_eq!(out.len(), PB.len() + grow, "nothing else changed");
    // the trigger: the field's own element within one screen of the visible area
    assert!(out.contains("new IntersectionObserver(") && out.contains("{rootMargin:'100% 0px 100% 0px'}") && out.contains("$.async({component:c},"), "{out}");
    // the walk through the parents is gone, and no name of it was in the stock source
    for gone in ["requestModule", "parentName", "collapsible", "opened"] {
        assert!(!out.contains(gone) && !PB.contains(gone), "{gone}");
    }
    // nothing at validate or save, no polling
    for word in ["validate", "save", "submit", "setInterval"] {
        assert_eq!(out.matches(word).count(), PB.matches(word).count(), "{word}");
    }
    assert_eq!(out.matches("this.initPageBuilder();").count(), 1, "only the button's call stays direct");
    assert_eq!(out.matches("c.initPageBuilder();").count(), 1, "one place builds for the trigger and for every error");
    assert!(
        out.contains("this.initPageBuilder();(function(c){")
            && out.contains("c.loading.subscribe(")
            && out.contains("c.toggleFullScreen();})(this);},initPageBuilder:function(){"),
        "Edit waits for the field's own loading flag"
    );
    let (before, after) = (crate::jsfile::analyze(PB), crate::jsfile::analyze(&out));
    assert!(after.shape == before.shape && after.deps == before.deps, "same define shape and dependencies");
    assert_eq!(crate::bundle::sha256_hex(out.as_bytes()), PB_SEEN_SHA);
}

#[test]
fn pagebuilder_on_open_is_refused_on_another_source() {
    let (dir, _) = shop("tr-pb-src", "Some/js/other");
    std::fs::write(dir.join(format!("{PBW}.min.js")), PB.replace("'use strict';", "'use strict'; ")).unwrap();
    let graph = Graph::load(&dir, 1).unwrap();
    let (core, handles) = bundles();
    let p = plan(&graph, &all_on(), &core, &handles, ALL);
    let pb = &p.applied["pagebuilder_on_open"];
    let why = pb.reason.clone().unwrap();
    assert!(why.starts_with(&format!("{PBW}: source sha256 ")) && why.ends_with("is not one this feature was proven on"), "{why}");
    assert!(pb.on && !pb.applied && pb.sources.is_empty() && pb.bundles.is_empty() && !p.sources.contains_key(PBW), "the shop loads the stock field: {pb:?}");
    assert!(p.applied["template_guard"].applied && p.applied["grid_rows_early"].applied, "other features unaffected");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_edit_must_match_exactly_once() {
    let e = [Edit { from: "a", to: "b" }];
    assert_eq!(apply("xay", &e).as_deref(), Some("xby"));
    assert_eq!(apply("aa", &e), None);
    assert_eq!(apply("x", &e), None);
}

#[test]
fn switches_from_config_env_and_overrides() {
    let d = fixture("tr-sw", &[("app/etc/config.php", "<?php return ['system' => ['default' => ['rustpack' => ['admin' => ['enabled' => 1, 'template_guard' => '1']]]]];")]);
    let s = switches(&d, None, &[], ALL).unwrap();
    assert_eq!(s.iter().filter(|(_, v)| **v).map(|(k, _)| k.as_str()).collect::<Vec<_>>(), vec!["template_guard"]);
    let s = switches(&d, Some("grid_data_once=1,pagebuilder_on_open=0"), &[], ALL).unwrap();
    assert!(!s["template_guard"] && s["grid_data_once"] && !s["pagebuilder_on_open"], "the module's merged value wins whole");
    let s = switches(&d, Some(""), &["pagebuilder_on_open=on".into()], ALL).unwrap();
    assert!(s["template_guard"] && s["pagebuilder_on_open"], "an empty env is no env");
    assert!(matches!(switches(&d, Some("nope=1"), &[], ALL), Err(Error::Usage(_))), "an unknown switch asked on is an error");
    assert!(switches(&d, Some("nope=0,grid_data_once=1"), &["other=off".into()], ALL).unwrap()["grid_data_once"], "asked off: a warning only");
    assert!(matches!(switches(&d, None, &["template_guard=maybe".into()], ALL), Err(Error::Usage(_))));
    let bad = fixture("tr-sw-bad", &[("app/etc/config.php", "<?php return ['system' => ['default' => ['rustpack' => ['admin' => ['grid_data_once' => 'on']]]]];")]);
    match switches(&bad, None, &[], ALL) {
        Err(Error::Usage(m)) => assert!(m.contains("system/default/rustpack/admin/grid_data_once"), "{m}"),
        other => panic!("{other:?}"),
    }
    let _ = std::fs::remove_dir_all(d);
    let _ = std::fs::remove_dir_all(bad);
}
