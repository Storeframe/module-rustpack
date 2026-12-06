//! Admin behaviour features (each its own switch, default off): exact source edits of a bundled
//! module, applied at build only to a source whose sha256 they were proven on. A mixin target is
//! refused; the manifest records per feature what was applied, on which source, in which bundles.

use crate::error::Error;
use crate::features::{Php, php_array};
use crate::graph::{Exclusion, Graph, Status};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::Write as _;
use std::path::Path;

/// One exact replacement; `from` must occur exactly once in the source.
pub struct Edit {
    pub from: &'static str,
    pub to: &'static str,
}

/// The edits of one module and the sources (sha256 of the deployed file) they were proven on.
pub struct Rule {
    pub module: &'static str,
    pub proven: &'static [&'static str],
    pub edits: &'static [Edit],
}

/// One behaviour feature. With no edits a rule only proves that the module is the stock one and
/// not a mixin target (the PHP side acts on that); with edits the module must be in a bundle.
pub struct Transform {
    pub name: &'static str,
    pub rules: &'static [Rule],
}

const TEMPLATE_SHA: &str = "5474a3991b19f905652d2b7cd79cc4c3f290bf59df755962e8fd002bc0d13329";
const PROVIDER_SHA: &str = "e3943ee63863acb775b1fca0a0f6af0cafdd42b22bec4ac493406271d7d2b2d7";
const PB_WYSIWYG_SHA: &str = "dbcfe47f47afb1769e158f8fc1fabcc1ad6b8a068114395793eabb6f4b94f4a8";

/// `grid_rows_early`: the two methods added to the stock grid provider (see the table entry).
const ROWS_EARLY: &str = concat!(
    "resolver(this.reload,this);this.rpArm();return this;},",
    r#"rpArm:function(){var s=this,n=4,left=400,sent=0,last='';(function hop(){s.rpT=setTimeout(function(){var st,all,kids={},ok,reg,id,m,key;try{if(!s.firstLoad||s.rpOff||--left<0){return;}st=s.storage();all=registry.filter({ns:s.ns});ok=!!st&&all.some(function(c){return c!==s&&c.provider===s.name;});all.forEach(function(c){kids[c.parentName]=(kids[c.parentName]||0)+1;});ok=ok&&all.every(function(c){return!c.initChildCount||kids[c.name]>=c.initChildCount;});if(ok){reg=require.s.contexts._.registry;for(id in reg){m=reg[id];if(m&&m.fetched&&!m.inited&&!m.error){ok=false;break;}}}if(!ok){n=4;}else if((key=JSON.stringify([s.params,_.omit(st.requestConfig,'data')]))!==last){last=key;n=4;if(s.rpReq){if(s.rpReq.abort){s.rpReq.abort();}s.rpReq=s.rpP=null;}}else if(!s.rpReq&&--n<=0){if(sent>=2){return;}sent++;s.rpP=[utils.copy(s.params),utils.copy(_.omit(st.requestConfig,'data'))];s.rpReq=st.getData(s.params);}hop();}catch(e){s.rpOff=1;}},5);})();},rpTake:function(o){var q=this.rpReq,p=this.rpP,st;this.rpOff=1;clearTimeout(this.rpT);this.rpReq=this.rpP=null;if(!q){return null;}try{st=this.storage();if(!(o&&o.refresh)&&q.state()!=='rejected'&&_.isEqual(p,[this.params,_.omit(st.requestConfig,'data')])){return q;}}catch(e){}if(q.abort){q.abort();}return null;},"#,
    "initStorage:"
);

/// `pagebuilder_on_open`, `initialize`: watch the field's root nodes instead of building.
const PB_WHEN_SEEN: &str = concat!(
    "this.wysiwygConfigData()['pagebuilder_content_snapshot']){",
    r"(function(c){var d=0,o;function go(){if(d){return;}d=1;try{o.disconnect();}catch(e){}c.initPageBuilder();}try{o=new IntersectionObserver(function(l){var s=1;try{s=l.some(function(x){return x.isIntersecting;});}catch(e){}if(s){go();}},{rootMargin:'100% 0px 100% 0px'});c.rpS=1;$.async({component:c},function(n){var f=0;if(d){return;}try{o.observe(n);}catch(e){f=1;}if(f){go();}});}catch(e){if(d){throw e;}c.rpS=0;go();}})(this);",
    "}\nreturn this;},initObservable:"
);
/// `pagebuilder_on_open`, the Edit button: the stock build, then full screen now or when loaded.
const PB_EDIT_WAITS: &str = concat!(
    "this.initPageBuilder();",
    r"(function(c){var s,t=0;try{if(c.rpS&&c.loading()){if(!c.rpO){c.rpO=1;s=c.loading.subscribe(function(v){if(v||t){return;}t=1;try{s.dispose();}catch(e){}setTimeout(function(){c.rpO=0;c.toggleFullScreen();},0);});}return;}}catch(e){c.rpO=0;}c.toggleFullScreen();})(this);",
    "},initPageBuilder:function(){"
);

const TEMPLATE_EVAL: &str = "if(hasStringTmpls){template=function(tmpl,$){return eval('`'+tmpl+'`');};}";
const TEMPLATE_ONCE: &str = r#"if(hasStringTmpls){template=function(tmpl,$){if(!(tmpl in template.rpt)){template.rpt[tmpl]=template.rpc(tmpl);}return template.rpt[tmpl]?(0,template.rpt[tmpl])($):eval('`'+tmpl+'`');};template.rpt=Object.create(null);template.rpc=function(t){if(/[`\\]|\b(?:_|utils|stringUtils|tmplSettings|interpolate|opener|template|hasStringTmpls|isTmplIgnored|isTemplate|render|tmpl|arguments|eval)\b/.test(t)){return null;}try{return new Function('$','"use strict";return `'+t+'`;');}catch(e){return null;}};}"#;

/// The features this binary knows (Mage-OS 3.6 minified admin sources).
pub const ALL: &[Transform] = &[
    // `isTmplIgnored`: `JSON.parse` only when the first non-whitespace character (JSON whitespace:
    // space, tab, LF, CR) is `{`, `[` or `n`; any other string throws or parses to a primitive, and
    // both fall through to the same code (`0` is a primitive too).
    // `template`: each string compiled once (strict, global scope) and reused. The stock direct eval
    // takes a string with a backtick or backslash, one naming a name of eval's scope, or one that
    // does not compile; a call's throw propagates. The eval function declares no name of its own.
    Transform {
        name: "template_guard",
        rules: &[Rule {
            module: "mage/utils/template",
            proven: &[TEMPLATE_SHA],
            edits: &[
                Edit { from: "parsedTmpl=JSON.parse(tmpl);", to: r"parsedTmpl=/^[ \t\n\r]*[{\[n]/.test(tmpl)?JSON.parse(tmpl):0;" },
                Edit { from: TEMPLATE_EVAL, to: TEMPLATE_ONCE },
            ],
        }],
    },
    // The listing page's own data build is skipped by the module's PHP plugin; this rule proves the
    // client is the stock provider, which clears the page's data and requests it again.
    Transform { name: "grid_data_once", rules: &[Rule { module: "Magento_Ui/js/grid/provider", proven: &[PROVIDER_SHA], edits: &[] }] },
    // `rpArm` sends the rows request once the grid's declared components exist, nothing is on the
    // network and the parameters held for four 5 ms looks. `rpTake` gives it to the stock first
    // `reload` only if parameters and settings still match; else it is aborted and stock runs.
    Transform {
        name: "grid_rows_early",
        rules: &[Rule {
            module: "Magento_Ui/js/grid/provider",
            proven: &[PROVIDER_SHA],
            edits: &[
                Edit { from: "resolver(this.reload,this);return this;},initStorage:", to: ROWS_EARLY },
                Edit {
                    from: "var request=this.storage().getData(this.params,options);",
                    to: "var request=this.rpTake(options)||this.storage().getData(this.params,options);",
                },
            ],
        }],
    },
    // Page Builder stage built at load (no button, or preview on): built when the field's own element is
    // within one screen of view, or by Edit (which waits for `loading` on a field that waited, `rpS`).
    // An error in the added code: built or opened at once as stock. Validate and save are untouched.
    Transform {
        name: "pagebuilder_on_open",
        rules: &[Rule {
            module: "Magento_PageBuilder/js/form/element/wysiwyg",
            proven: &[PB_WYSIWYG_SHA],
            edits: &[
                Edit { from: "this.wysiwygConfigData()['pagebuilder_content_snapshot']){this.initPageBuilder();}\nreturn this;},initObservable:", to: PB_WHEN_SEEN },
                Edit { from: "this.initPageBuilder();this.toggleFullScreen();},initPageBuilder:function(){", to: PB_EDIT_WAITS },
            ],
        }],
    },
];

/// The names, in table order.
pub fn names(table: &[Transform]) -> Vec<&'static str> {
    table.iter().map(|t| t.name).collect()
}

/// The switches of one build: `system/default/rustpack/admin/<name>` in `app/etc/config.php`, then
/// `RUSTPACK_SWITCHES` (`name=0|1,…`, the shop's merged config as the module read it: wins whole),
/// then `--transform <name>=on|off`. Default off.
pub fn switches(root: &Path, env: Option<&str>, overrides: &[String], table: &[Transform]) -> Result<BTreeMap<String, bool>, Error> {
    let known = names(table);
    let mut on: BTreeMap<String, bool> = known.iter().map(|n| ((*n).to_string(), false)).collect();
    let p = root.join("app/etc/config.php");
    let src = std::fs::read_to_string(&p).map_err(|e| Error::input(&p, e))?;
    if let Some(admin) = php_array(&src).as_ref().and_then(|v| v.get(&["system", "default", "rustpack", "admin"])) {
        for n in &known {
            if let Some(v) = admin.get(&[n]) {
                on.insert((*n).to_string(), Php::flag(v, &format!("app/etc/config.php system/default/rustpack/admin/{n}"))?);
            }
        }
    }
    if let Some(e) = env.filter(|e| !e.trim().is_empty()) {
        for v in on.values_mut() {
            *v = false;
        }
        for item in e.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            set(&mut on, &known, "RUSTPACK_SWITCHES", item)?;
        }
    }
    for o in overrides {
        set(&mut on, &known, "--transform", o)?;
    }
    Ok(on)
}

/// One `<name>=on|off` item (`1`/`0` too).
fn set(on: &mut BTreeMap<String, bool>, known: &[&str], src: &str, item: &str) -> Result<(), Error> {
    let (n, v) = item.split_once('=').ok_or_else(|| Error::Usage(format!("{src} {item}: expected <name>=on|off")))?;
    let b = match v {
        "on" | "1" => true,
        "off" | "0" => false,
        _ => return Err(Error::Usage(format!("{src} {item}: value must be on or off"))),
    };
    if !known.contains(&n) {
        // a switch this binary does not know is off already; asking for it on is a mistake
        if b {
            return Err(Error::Usage(format!("{src} {item}: unknown switch (known: {})", known.join(", "))));
        }
        let _ = writeln!(std::io::stderr(), "rustpack: warning: {src} {item}: unknown switch, ignored (known: {})", known.join(", "));
        return Ok(());
    }
    on.insert(n.to_string(), b);
    Ok(())
}

/// What the manifest records for one feature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    /// The switch at build.
    pub on: bool,
    pub applied: bool,
    /// Module id → sha256 of the source the feature was proven on (applied only).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sources: BTreeMap<String, String>,
    /// Manifest keys (`core` or a handle) whose bundle holds edited code.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bundles: Vec<String>,
    /// Why a switched-on feature was not applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The outcome for one theme/locale: the record per feature and the edited source per module id.
#[derive(Debug, Default)]
pub struct Plan {
    pub applied: BTreeMap<String, Outcome>,
    pub sources: HashMap<String, String>,
}

/// Why `rule` cannot act on this folder, or its edited source (`None` for a proof-only rule).
fn check(graph: &Graph, rule: &Rule, in_bundles: &[String]) -> Result<(String, Option<String>), String> {
    let id = rule.module;
    let file = match graph.status(id) {
        Status::Excluded(Exclusion::MixinTarget) => return Err(format!("{id} is a mixin target (refused)")),
        Status::Missing => return Err(format!("{id} is not deployed")),
        Status::Bundle(f) => f,
        Status::Excluded(x) if rule.edits.is_empty() => graph.resolver.file_of(id).ok_or_else(|| format!("{id}: {}", x.label()))?,
        Status::Excluded(x) => return Err(format!("{id} cannot be bundled ({})", x.label())),
    };
    if !rule.edits.is_empty() && in_bundles.is_empty() {
        return Err(format!("{id} is in no bundle"));
    }
    let path = graph.dir.join(&file);
    let src = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let sha = crate::bundle::sha256_hex(src.as_bytes());
    if !rule.proven.contains(&sha.as_str()) {
        return Err(format!("{id}: source sha256 {sha} is not one this feature was proven on"));
    }
    if rule.edits.is_empty() {
        return Ok((sha, None));
    }
    let edited = apply(&src, rule.edits).ok_or_else(|| format!("{id}: an edit does not match exactly once"))?;
    let (before, after) = (crate::jsfile::analyzed(&src), crate::jsfile::analyzed(&edited));
    if after.shape != before.shape || after.deps != before.deps {
        return Err(format!("{id}: the edited source changes its define shape or dependencies"));
    }
    Ok((sha, Some(edited)))
}

/// `src` with every edit applied, or `None` when an edit's text does not occur exactly once.
pub fn apply(src: &str, edits: &[Edit]) -> Option<String> {
    let mut out = src.to_string();
    for e in edits {
        if out.matches(e.from).count() != 1 {
            return None;
        }
        out = out.replacen(e.from, e.to, 1);
    }
    Some(out)
}

/// The features for one theme/locale folder whose bundles are `core` and `handles` (module ids).
pub fn plan(graph: &Graph, on: &BTreeMap<String, bool>, core: &BTreeMap<String, String>, handles: &BTreeMap<String, BTreeMap<String, String>>, table: &[Transform]) -> Plan {
    let mut out = Plan::default();
    for t in table {
        let switched = on.get(t.name).copied().unwrap_or(false);
        let mut a = Outcome { on: switched, applied: false, sources: BTreeMap::new(), bundles: Vec::new(), reason: None };
        if switched {
            let mut edited = HashMap::new();
            let mut bundles = Vec::new();
            let res = t.rules.iter().try_for_each(|r| {
                let mut keys: Vec<String> = Vec::new();
                if core.contains_key(r.module) {
                    keys.push("core".into());
                }
                keys.extend(handles.iter().filter(|(_, m)| m.contains_key(r.module)).map(|(h, _)| h.clone()));
                let (sha, src) = check(graph, r, &keys)?;
                a.sources.insert(r.module.to_string(), sha);
                if let Some(s) = src {
                    edited.insert(r.module.to_string(), s);
                    bundles.extend(keys);
                }
                Ok::<(), String>(())
            });
            match res {
                Ok(()) => {
                    bundles.sort();
                    bundles.dedup();
                    a.applied = true;
                    a.bundles = bundles;
                    out.sources.extend(edited);
                }
                Err(why) => {
                    a.sources.clear();
                    a.reason = Some(why);
                }
            }
        }
        out.applied.insert(t.name.to_string(), a);
    }
    out
}

/// One line per feature for the build and status output.
pub fn describe(applied: &BTreeMap<String, Outcome>) -> String {
    applied
        .iter()
        .map(|(n, a)| match (a.on, a.applied, &a.reason) {
            (false, _, _) => format!("{n} off"),
            (true, true, _) if a.bundles.is_empty() => format!("{n} applied"),
            (true, true, _) => format!("{n} applied ({})", a.bundles.join(", ")),
            (true, false, r) => format!("{n} NOT applied: {}", r.as_deref().unwrap_or("?")),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
