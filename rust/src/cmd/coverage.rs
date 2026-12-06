//! `rustpack coverage`: for each measured admin screen, how much of the module set recorded in a
//! browser (variant `srvB`) the code-only build puts in that page's bundles (core + its page
//! handles). Ids the spec never bundles are taken out of the reference first.

use crate::analysis::{Analysis, LocaleResult, Options};
use crate::cli::Target;
use crate::error::Error;
use crate::graph::Status;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The admin screens of the reference sets and the page handles each renders
/// (`Product\Edit` adds `catalog_product_<type>`).
const SCREENS: &[(&str, &[&str])] = &[
    ("product-grid", &["catalog_product_index"]),
    ("order-grid", &["sales_order_index"]),
    ("customer-grid", &["customer_index_index"]),
    ("product-edit-simple", &["catalog_product_edit", "catalog_product_simple"]),
    ("product-edit-complex", &["catalog_product_edit", "catalog_product_bundle"]),
    ("order-view", &["sales_order_view"]),
];

fn read_ids(p: &Path) -> Result<Vec<String>, Error> {
    let text = std::fs::read_to_string(p).map_err(|e| Error::input(p, e))?;
    serde_json::from_str(&text).map_err(|e| Error::input(p, e))
}

fn reference(dirs: &[PathBuf], screen: &str) -> Result<(PathBuf, Vec<String>, Vec<String>), Error> {
    let mut found: Vec<(PathBuf, Vec<String>)> = Vec::new();
    for d in dirs {
        for p in [d.join("bundles").join(format!("{screen}.ids.json")), d.join(format!("{screen}.ids.json"))] {
            if p.is_file() {
                found.push((p.clone(), read_ids(&p)?));
                break;
            }
        }
    }
    let mut it = found.into_iter();
    let (p, ids) = it.next().ok_or_else(|| Error::Input(format!("no reference set for {screen}")))?;
    let primary: BTreeSet<&String> = ids.iter().collect();
    let mut notes = Vec::new();
    for (q, other) in it {
        let o: BTreeSet<&String> = other.iter().collect();
        let diff = primary.symmetric_difference(&o).count();
        notes.push(format!("{} differs by {diff} ids", q.display()));
    }
    Ok((p, ids, notes))
}

/// Text sources that can name an id: PHP, templates and XML of enabled modules and the themes.
fn code_corpus(a: &Analysis, t: &Target) -> Vec<(PathBuf, String)> {
    let mut dirs: Vec<PathBuf> = a.shop.modules.iter().map(|m| m.dir.clone()).collect();
    if let Ok(chain) = a.shop.theme_chain(&t.area, &t.theme) {
        dirs.extend(chain.into_iter().map(|(_, d)| d));
    }
    let mut out = Vec::new();
    let mut stack = dirs;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.filter_map(Result::ok) {
            let p = e.path();
            let name = e.file_name();
            let name = name.to_string_lossy();
            if p.is_dir() {
                if !matches!(name.as_ref(), "Test" | "tests" | "Tests" | "web" | "i18n" | "node_modules" | ".git") {
                    stack.push(p);
                }
            } else if (name.ends_with(".php") || name.ends_with(".phtml") || name.ends_with(".xml"))
                && let Ok(s) = std::fs::read_to_string(&p)
            {
                out.push((p, s));
            }
        }
    }
    out
}

struct Screen {
    name: String,
    handles: Vec<String>,
}

fn screens(arg: &[String]) -> Result<Vec<Screen>, Error> {
    if arg.is_empty() {
        return Ok(SCREENS.iter().map(|(n, h)| Screen { name: (*n).to_string(), handles: h.iter().map(|s| (*s).to_string()).collect() }).collect());
    }
    arg.iter()
        .map(|s| {
            let (n, h) = s.split_once('=').ok_or_else(|| Error::Usage(format!("--screen {s}: want name=handle,handle")))?;
            Ok(Screen { name: n.to_string(), handles: h.split(',').map(str::to_string).collect() })
        })
        .collect()
}

fn pct(a: usize, b: usize) -> f64 {
    if b == 0 {
        100.0
    } else {
        #[allow(clippy::cast_precision_loss)]
        let r = a as f64 * 100.0 / b as f64;
        r
    }
}

/// What the coverage report compares and prints.
pub struct Report<'r> {
    pub references: &'r [PathBuf],
    pub mixtargets: Option<&'r Path>,
    pub screens: &'r [String],
    pub bar: f64,
    pub all: bool,
    pub explain: &'r [String],
}

/// The path from a root to `target` through the graph, with the root's source.
fn explain(l: &LocaleResult, roots: &BTreeMap<&String, &String>, target: &str) -> String {
    let mut prev: BTreeMap<String, String> = BTreeMap::new();
    let mut queue: std::collections::VecDeque<String> = roots.keys().map(|r| (*r).clone()).collect();
    for r in roots.keys() {
        prev.insert((*r).clone(), String::new());
    }
    while let Some(id) = queue.pop_front() {
        if id == target {
            let mut path = vec![id.clone()];
            let mut cur = id;
            while let Some(p) = prev.get(&cur).filter(|p| !p.is_empty()) {
                path.push(p.clone());
                cur = p.clone();
            }
            path.reverse();
            let src = roots.iter().find(|(r, _)| r.as_str() == path[0]).map_or("", |(_, s)| s.as_str());
            return format!("{} <- root from {src}", path.join(" -> "));
        }
        if l.graph.status(&id) == Status::Missing {
            continue;
        }
        for d in l.graph.edges(&id).to_vec() {
            if !prev.contains_key(&d) {
                prev.insert(d.clone(), id.clone());
                queue.push_back(d);
            }
        }
    }
    "not reached".to_string()
}

#[allow(clippy::too_many_lines)]
pub fn run(t: &Target, rep: &Report<'_>, out: &mut dyn Write) -> Result<(), Error> {
    let (references, mixtargets, bar, all) = (rep.references, rep.mixtargets, rep.bar, rep.all);
    let screens = screens(rep.screens)?;
    let mut handles: Vec<String> = screens.iter().flat_map(|s| s.handles.clone()).collect();
    handles.sort();
    handles.dedup();
    let start = std::time::Instant::now();
    let locales = if t.locales.is_empty() { vec!["en_US".to_string()] } else { t.locales.clone() };
    let features = crate::features::Features::load(&t.root, &t.features)?;
    let analysis = Analysis::run(&Options {
        root: &t.root,
        area: &t.area,
        theme: &t.theme,
        locales: &locales[..1],
        handles: &handles,
        threads: t.threads,
        features,
        dev_symlinks: false,
    })?;
    let elapsed = start.elapsed();
    let loc: &LocaleResult = &analysis.locales[0];
    let graph = &loc.graph;
    let mix: BTreeSet<String> = match mixtargets {
        Some(p) => read_ids(p)?.into_iter().collect(),
        None => graph.mixin_targets().cloned().collect(),
    };
    let own_mix: BTreeSet<String> = graph.mixin_targets().cloned().collect();
    let _ = writeln!(
        out,
        "rustpack coverage: {}/{}/{}  analysis {:.2}s  ({} js files, {} modules enabled)",
        t.area,
        t.theme,
        loc.locale,
        elapsed.as_secs_f64(),
        graph.file_counts().0,
        analysis.shop.modules.len()
    );
    let _ = writeln!(out, "mixin targets: {} in config, {} in the reference list, {} in both", own_mix.len(), mix.len(), own_mix.intersection(&mix).count());
    let _ = writeln!(
        out,
        "requirejs-config: {} config calls, {} global deps; core: {} roots, {} bundled modules",
        graph.config.calls,
        graph.deps.len(),
        loc.core_roots.ids.len(),
        loc.core.len()
    );
    // reverse edges over every deployed module, for "why missed"
    let mut parents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut all_ids: Vec<String> = Vec::new();
    collect_ids(&loc.dir, &loc.dir, &mut all_ids);
    for id in &all_ids {
        for d in graph.edges(id).to_vec() {
            parents.entry(d).or_default().push(id.clone());
        }
    }
    let mut star_alias: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Some(star) = graph.config.map.get("*") {
        for (k, v) in star {
            star_alias.entry(v.clone()).or_default().push(k.clone());
        }
    }
    let corpus = code_corpus(&analysis, t);
    let mut rows = Vec::new();
    let mut failed = Vec::new();
    for s in &screens {
        let (ref_path, ref_ids, notes) = reference(references, &s.name)?;
        let mut rp: BTreeMap<&String, &String> = loc.core.iter().collect();
        let mut roots: BTreeMap<&String, &String> = loc.core_roots.ids.iter().collect();
        for h in &s.handles {
            if let Some(r) = loc.handles.get(h) {
                rp.extend(r.modules.iter());
                roots.extend(r.roots.ids.iter());
            }
        }
        let rp_set: BTreeSet<&String> = rp.keys().copied().collect();
        let ref_set: BTreeSet<&String> = ref_ids.iter().collect();
        let mut never: BTreeMap<&'static str, Vec<&String>> = BTreeMap::new();
        let mut bundleable: BTreeSet<&String> = BTreeSet::new();
        for id in &ref_set {
            match graph.status(id) {
                Status::Bundle(_) => {
                    bundleable.insert(id);
                }
                Status::Excluded(x) => never.entry(x.label()).or_default().push(id),
                Status::Missing => never.entry("no file").or_default().push(id),
            }
        }
        let hit = bundleable.iter().filter(|id| rp_set.contains(*id)).count();
        let cov = pct(hit, bundleable.len());
        let srvbx: BTreeSet<&String> = ref_set.iter().filter(|id| !mix.contains(**id)).copied().collect();
        let extras: Vec<&&String> = rp_set.iter().filter(|id| !ref_set.contains(*id)).collect();
        let bytes: usize = rp.values().filter_map(|f| std::fs::metadata(loc.dir.join(f)).ok()).map(|m| usize::try_from(m.len()).unwrap_or(0)).sum();
        let srvbx_bytes: usize = srvbx
            .iter()
            .filter_map(|id| graph.resolver.file_of(id))
            .filter_map(|f| std::fs::metadata(loc.dir.join(f)).ok())
            .map(|m| usize::try_from(m.len()).unwrap_or(0))
            .sum();
        let includes: Vec<String> = s.handles.iter().filter_map(|h| loc.handles.get(h)).flat_map(|r| r.includes.iter().cloned()).collect();
        let _ = writeln!(out, "\n== {} ({}; with includes: {})", s.name, s.handles.join(" + "), includes.join(" "));
        let _ = writeln!(out, "reference {} ({} ids){}", ref_path.display(), ref_ids.len(), if notes.is_empty() { String::new() } else { format!("; {}", notes.join("; ")) });
        let never_txt: Vec<String> = never.iter().map(|(k, v)| format!("{k} {}", v.len())).collect();
        let _ = writeln!(out, "never bundled per spec: {} ({})", ref_set.len() - bundleable.len(), never_txt.join(", "));
        let _ = writeln!(
            out,
            "coverage {hit}/{} = {cov:.1}%   rustpack {} modules ({} KB), srvBx {} ids ({} KB): ratio {:.2} by count, {:.2} by bytes   extras {}",
            bundleable.len(),
            rp_set.len(),
            bytes / 1024,
            srvbx.len(),
            srvbx_bytes / 1024,
            pct(rp_set.len(), srvbx.len()) / 100.0,
            pct(bytes, srvbx_bytes) / 100.0,
            extras.len()
        );
        let missed: Vec<&&String> = bundleable.iter().filter(|id| !rp_set.contains(**id)).collect();
        let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
        for (i, id) in missed.iter().enumerate() {
            let why = why_missed(id, &ref_set, &rp_set, &parents, &star_alias, &corpus, &t.root);
            *reasons.entry(why.split(':').next().unwrap_or("").to_string()).or_default() += 1;
            if all || i < 40 {
                let _ = writeln!(out, "  miss {id}: {why}");
            }
        }
        if !missed.is_empty() {
            let r: Vec<String> = reasons.iter().map(|(k, v)| format!("{k} {v}")).collect();
            let _ = writeln!(out, "  misses by cause: {}", r.join(", "));
        }
        let ex: Vec<&str> = extras.iter().take(25).map(|s| s.as_str()).collect();
        let _ = writeln!(out, "  extras (first 25): {}", ex.join(" "));
        let _ = writeln!(out, "  roots found in code: {}", roots.len());
        for x in rep.explain {
            let _ = writeln!(out, "  explain {x}: {}", explain(loc, &roots, x));
        }
        if cov < bar {
            failed.push(format!("{} {cov:.1}%", s.name));
        }
        rows.push((
            s.name.clone(),
            cov,
            bundleable.len(),
            ref_ids.len(),
            rp_set.len(),
            srvbx.len(),
            pct(rp_set.len(), srvbx.len()) / 100.0,
            pct(bytes, srvbx_bytes) / 100.0,
            extras.len(),
        ));
    }
    let _ = writeln!(out, "\n| Screen | Coverage | Ref (bundleable/all) | Rustpack | srvBx | Ratio count | Ratio bytes | Extras |");
    let _ = writeln!(out, "|---|---|---|---|---|---|---|---|");
    for (n, c, b, r, p, x, rc, rb, e) in &rows {
        let _ = writeln!(out, "| {n} | {c:.1}% | {b}/{r} | {p} | {x} | {rc:.2} | {rb:.2} | {e} |");
    }
    if failed.is_empty() { Ok(()) } else { Err(Error::Coverage(format!("below {bar}%: {}", failed.join(", ")))) }
}

fn collect_ids(dir: &Path, base: &Path, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.filter_map(Result::ok) {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n != "rustpack") {
                collect_ids(&p, base, out);
            }
        } else if let Ok(rel) = p.strip_prefix(base) {
            let r = rel.to_string_lossy();
            if let Some(id) = r.strip_suffix(".min.js").or_else(|| r.strip_suffix(".js")) {
                out.push(id.to_string());
            }
        }
    }
}

fn why_missed(
    id: &str,
    ref_set: &BTreeSet<&String>,
    rp_set: &BTreeSet<&String>,
    parents: &BTreeMap<String, Vec<String>>,
    star_alias: &BTreeMap<String, Vec<String>>,
    corpus: &[(PathBuf, String)],
    root: &Path,
) -> String {
    let mut names = vec![id.to_string()];
    names.extend(star_alias.get(id).cloned().unwrap_or_default());
    for (p, s) in corpus {
        for n in &names {
            if s.contains(&format!("'{n}'")) || s.contains(&format!("\"{n}\"")) || s.contains(&format!(">{n}<")) {
                let rel = p.strip_prefix(root).unwrap_or(p);
                return format!("named in code: {} (as {n})", rel.display());
            }
        }
    }
    let ps = parents.get(id).cloned().unwrap_or_default();
    let missed_parent = ps.iter().find(|p| ref_set.iter().any(|r| r.as_str() == p.as_str()) && !rp_set.iter().any(|r| r.as_str() == p.as_str()));
    if let Some(p) = missed_parent {
        return format!("dependency of a missed module: {p}");
    }
    if let Some(p) = ps.first() {
        return format!("dependency only of modules not on this page per code: {p} (+{})", ps.len() - 1);
    }
    "not found in code: no source or deployed module names it".to_string()
}
