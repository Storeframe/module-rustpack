//! `rustpack build`.

use crate::analysis::{Analysis, Options};
use crate::bundle::{BrReuse, Build, Seen};
use crate::cli::Target;
use crate::error::Error;
use crate::features::Features;
use crate::{carry, dedupe, transform};
use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

pub fn run(t: &Target, handles: &[String], previous: Option<&Path>, split: Option<&Path>, dev_symlinks: bool, out: &mut dyn Write) -> Result<(), Error> {
    let start = Instant::now();
    let out_static = match &t.out {
        Some(o) => o.clone(),
        None => t.root.join("pub/static"),
    };
    let prev = match previous {
        Some(p) => {
            let d = carry::previous_dir(p, &t.root, &out_static)?;
            if d.is_none() {
                let _ = writeln!(out, "carry-forward: no previous release static folder at {}, nothing carried", p.display());
            }
            d
        }
        None => None,
    };
    if !crate::analysis::loads_requirejs(&t.root, &t.area, &t.theme)? {
        return skip_theme(t, out);
    }
    let features = Features::load(&t.root, &t.features)?;
    let switches = switches(t)?;
    let now = read_split(split.filter(|_| t.area == ADMIN_AREA))?;
    let a = Analysis::run(&Options { root: &t.root, area: &t.area, theme: &t.theme, locales: &t.locales, handles, threads: t.threads, features, dev_symlinks })?;
    let cache = Seen::default();
    // earlier .br files: the area's other rustpack/ folders of this release (themes built before
    // this one) and the previous release's folder of each locale
    let area_dirs: Vec<std::path::PathBuf> =
        dedupe::rustpack_dirs(&out_static.join(&t.area)).into_iter().filter(|d| !d.starts_with(out_static.join(&t.area).join(&t.theme))).collect();
    let analysed = start.elapsed();
    let deployed_version = deployed_version(&t.root)?;
    for l in &a.locales {
        let out_dir = super::locale_out(t, &l.locale);
        let mut handles: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>> =
            l.handles.iter().map(|(h, r)| (h.clone(), r.modules.clone())).collect();
        let parts = split_later(&l.graph, &mut handles, &now);
        let plan = transform::plan(&l.graph, &switches, &l.core, &handles, transform::ALL);
        std::fs::create_dir_all(&out_dir).map_err(|e| Error::io(&out_dir, e))?;
        let b = Build {
            graph: &l.graph,
            area: t.area.clone(),
            theme: t.theme.clone(),
            locale: l.locale.clone(),
            deployed_version: deployed_version.clone(),
            core: l.core.clone(),
            handles,
            out_dir: out_dir.clone(),
            previous: prev.as_ref().map(|p| p.join(&t.area).join(&t.theme).join(&l.locale).join("rustpack")),
            features,
            transforms: &plan,
            br: BrReuse {
                cache: &cache,
                dirs: prev.as_ref().map(|p| p.join(&t.area).join(&t.theme).join(&l.locale).join("rustpack")).into_iter().chain(area_dirs.iter().cloned()).collect(),
            },
            threads: t.threads,
        };
        let (m, carried) = b.run()?;
        let (files, bad) = l.graph.file_counts();
        let total: usize = m.handles.values().map(|e| e.bytes).sum::<usize>() + m.core.bytes;
        let total_br: usize = std::iter::once(&m.core).chain(m.handles.values()).filter_map(|e| e.br_bytes).sum();
        let _ = writeln!(
            out,
            "{}/{}/{}: {files} js files ({bad} unparsable), core {} modules ({} KB), {} handle bundles, {} KB total ({} KB br) -> {}\n{}/{}/{}: transforms: {}",
            t.area,
            t.theme,
            l.locale,
            m.core.modules.len(),
            m.core.bytes / 1024,
            m.handles.len(),
            total / 1024,
            total_br / 1024,
            out_dir.join("rustpack").display(),
            t.area,
            t.theme,
            l.locale,
            transform::describe(&plan.applied)
        );
        if split.is_some() {
            let _ = writeln!(out, "{}/{}/{}: split: {parts} handle bundle(s) got a later part", t.area, t.theme, l.locale);
        }
        if prev.is_some() {
            say_carried(out, t, &l.locale, &carried);
        }
    }
    say_dedupe(out, &t.area, &out_static.join(&t.area));
    say_flags(out, features);
    say_work(out, &cache, analysed, start, &a);
    Ok(())
}

/// What the manifest key and the bundle name of a handle's "later" part end with. No layout handle
/// and no configuration section can end like this (neither holds a `-`).
pub const LATER_SUFFIX: &str = ".rp-later";

type Ids = std::collections::BTreeSet<String>;

/// The `--split` file: manifest key → the ids its pages used while loading. No file: nothing.
fn read_split(path: Option<&Path>) -> Result<std::collections::BTreeMap<String, Ids>, Error> {
    let Some(p) = path else { return Ok(std::collections::BTreeMap::new()) };
    let text = std::fs::read_to_string(p).map_err(|e| Error::input(p, e))?;
    serde_json::from_str(&text).map_err(|e| Error::input(p, e))
}

/// Splits the bundle of every handle `now` names: the named ids and what they load from the same
/// bundle stay, the rest moves to `<handle>.rp-later` (the whole bundle when no id is named in it).
/// Unnamed handles, empty lists and bundles whose ids all stay are untouched. Returns the count.
fn split_later(
    graph: &crate::graph::Graph,
    handles: &mut std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    now: &std::collections::BTreeMap<String, Ids>,
) -> usize {
    let mut parts = 0;
    for (h, ids) in now {
        let later_key = format!("{h}{LATER_SUFFIX}");
        if ids.is_empty() || h.ends_with(LATER_SUFFIX) || handles.contains_key(&later_key) {
            continue;
        }
        let Some(mods) = handles.get(h).filter(|m| !m.is_empty()) else { continue };
        let mut keep = Ids::new();
        let mut stack: Vec<String> = ids.iter().cloned().collect();
        while let Some(id) = stack.pop() {
            if mods.contains_key(&id) && keep.insert(id.clone()) {
                stack.extend(graph.edges(&id).iter().cloned());
            }
        }
        if keep.len() == mods.len() {
            continue;
        }
        let (stay, later): (std::collections::BTreeMap<_, _>, std::collections::BTreeMap<_, _>) =
            mods.iter().map(|(k, v)| (k.clone(), v.clone())).partition(|(k, _)| keep.contains(k));
        if stay.is_empty() {
            handles.remove(h);
        } else {
            handles.insert(h.clone(), stay);
        }
        handles.insert(later_key, later);
        parts += 1;
    }
    parts
}

/// The area the behaviour features (`transform`) belong to.
const ADMIN_AREA: &str = "adminhtml";

/// The deploy version of the release at `root`.
fn deployed_version(root: &Path) -> Result<String, Error> {
    let f = root.join("pub/static/deployed_version.txt");
    std::fs::read_to_string(&f).map(|s| s.trim().to_string()).map_err(|e| Error::input(&f, e))
}

/// The behaviour feature switches of this build. They are admin features: a storefront build
/// applies none of them, whatever the switches say.
fn switches(t: &Target) -> Result<std::collections::BTreeMap<String, bool>, Error> {
    if t.area != ADMIN_AREA {
        return Ok(transform::names(transform::ALL).into_iter().map(|n| (n.to_string(), false)).collect());
    }
    let env = std::env::var(SWITCHES_ENV).ok();
    transform::switches(&t.root, env.as_deref(), &t.transforms, transform::ALL)
}

/// A theme whose pages do not load `RequireJS`: no bundles; each of its locale folders gets the skip
/// marker, so the module can say why there is no manifest.
fn skip_theme(t: &Target, out: &mut dyn Write) -> Result<(), Error> {
    let version = deployed_version(&t.root)?;
    let locales: Vec<String> = if t.locales.is_empty() {
        let sdir = crate::analysis::static_theme_dir(&t.root, &t.area, &t.theme);
        let mut v: Vec<String> = std::fs::read_dir(&sdir)
            .map_err(|e| Error::input(&sdir, e))?
            .filter_map(Result::ok)
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    } else {
        t.locales.clone()
    };
    for l in &locales {
        crate::bundle::write_skip(&super::locale_out(t, l), &version, crate::bundle::SKIP_NO_REQUIREJS)?;
    }
    let _ = writeln!(out, "{}/{}: no RequireJS on this theme, nothing built ({} locale folder(s) marked)", t.area, t.theme, locales.len());
    Ok(())
}

/// The switches as the module read them from the shop's merged configuration (`name=0|1,…`).
pub const SWITCHES_ENV: &str = "RUSTPACK_SWITCHES";

/// The last lines of a build: how much brotli work the previous release saved, the time the
/// analysis and the whole build took, and where that time went.
fn say_work(out: &mut dyn Write, seen: &Seen, analysed: std::time::Duration, start: Instant, a: &Analysis) {
    let (compressed, taken) = seen.brotli_counts();
    let _ = writeln!(out, "brotli: {compressed} bundles compressed now, {taken} taken from an earlier folder (the previous release or another theme of this deploy)");
    let _ = writeln!(
        out,
        "analysis {:.2}s, total {:.2}s; templates not found: {}; unreadable XML files: {}",
        analysed.as_secs_f64(),
        start.elapsed().as_secs_f64(),
        a.missing_templates,
        a.xml_errors.len()
    );
    let _ = writeln!(out, "time by kind of work (summed over threads): {}", crate::timing::line());
}

fn say_flags(out: &mut dyn Write, f: Features) {
    let _ = writeln!(
        out,
        "features: template_pack {}, shapes {}, preload {}, idle_prefetch {}",
        onoff(f.template_pack),
        onoff(f.shapes),
        onoff(f.preload),
        onoff(f.idle_prefetch)
    );
}

fn onoff(b: bool) -> &'static str {
    if b { "on" } else { "off" }
}

/// How many bundle names a log line spells out.
const NAMED: usize = 8;

/// `a, b, c (+N more)`.
fn some_names(keys: &[String]) -> String {
    let mut s = keys.iter().take(NAMED).cloned().collect::<Vec<_>>().join(", ");
    if keys.len() > NAMED {
        let _ = write!(s, " (+{} more)", keys.len() - NAMED);
    }
    s
}

/// What the previous release meant for one theme/locale: which bundles differ from it (those are
/// the ones that had to be compressed again), and which of its files were kept for pages that
/// were served before this deploy.
fn say_carried(out: &mut dyn Write, t: &Target, locale: &str, c: &carry::Carried) {
    let ctx = format!("{}/{}/{locale}", t.area, t.theme);
    if let Some(why) = &c.none {
        let _ = writeln!(out, "{ctx}: carry-forward: {why}, nothing carried");
        return;
    }
    let mut diff = format!("{} bundles unchanged, {} changed, {} new, {} gone", c.same, c.changed.len(), c.added.len(), c.gone.len());
    for (label, keys) in [("changed", &c.changed), ("new", &c.added), ("gone", &c.gone)] {
        if !keys.is_empty() {
            let _ = write!(diff, "; {label}: {}", some_names(keys));
        }
    }
    let _ = writeln!(out, "{ctx}: against the previous release: {diff}");
    let _ = writeln!(
        out,
        "{ctx}: carry-forward: {} files ({} KB) of gone or changed bundles kept for pages served before this deploy, {} skipped",
        c.files,
        c.bytes / 1024,
        c.skipped
    );
}

/// Hardlinks equal files of the area; a failure leaves plain copies and does not fail the build.
fn say_dedupe(out: &mut dyn Write, area: &str, area_dir: &Path) {
    let _ = match crate::timing::time(crate::timing::Phase::Dedupe, || dedupe::area(area_dir)) {
        Ok(r) => writeln!(
            out,
            "dedupe {area}: {} files, {} linked now, {} plain copies, {} KB on disk for {} KB of files",
            r.files,
            r.linked,
            r.copies,
            r.unique_bytes / 1024,
            r.total_bytes / 1024
        ),
        Err(e) => writeln!(out, "dedupe {area}: not done, files stay plain copies: {e}"),
    };
}
