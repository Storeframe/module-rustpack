//! `rustpack status`: the manifests of a theme and whether their files still match.

use crate::bundle::{self, MANIFEST_FORMAT, Manifest};
use crate::cli::Target;
use crate::error::Error;
use std::io::Write;

pub fn run(t: &Target, out: &mut dyn Write) -> Result<(), Error> {
    let sdir = match &t.out {
        Some(o) => o.join(&t.area).join(&t.theme),
        None => crate::analysis::static_theme_dir(&t.root, &t.area, &t.theme),
    };
    let locales: Vec<String> = if t.locales.is_empty() {
        let mut v: Vec<String> =
            std::fs::read_dir(&sdir).map_err(|e| Error::input(&sdir, e))?.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    } else {
        t.locales.clone()
    };
    let deployed = std::fs::read_to_string(t.root.join("pub/static/deployed_version.txt")).unwrap_or_default();
    let mut bad = 0;
    for l in locales {
        let dir = sdir.join(&l).join("rustpack");
        let p = dir.join("manifest.json");
        let Ok(text) = std::fs::read_to_string(&p) else {
            let _ = match bundle::read_skip(&dir) {
                Some(s) if s.reason == bundle::SKIP_NO_REQUIREJS => writeln!(out, "{l}: no RequireJS on this theme"),
                _ => writeln!(out, "{l}: no manifest"),
            };
            continue;
        };
        let m: Manifest = serde_json::from_str(&text).map_err(|e| Error::input(&p, e))?;
        let mut why = Vec::new();
        if m.format != MANIFEST_FORMAT {
            why.push(format!("manifest format {}", m.format));
        }
        if m.deployed_version != deployed.trim() {
            why.push(format!("deploy version {} != {}", m.deployed_version, deployed.trim()));
        }
        if let Err(e) = bundle::verify(&dir, &m) {
            why.push(e.to_string());
        }
        let _ = writeln!(
            out,
            "{l}: {} — core {} modules, {} handles, binary {}",
            if why.is_empty() { "ok".to_string() } else { why.join("; ") },
            m.core.modules.len(),
            m.handles.len(),
            m.binary_version
        );
        if let Some(tr) = &m.transforms {
            let _ = writeln!(out, "{l}: transforms: {}", crate::transform::describe(tr));
        }
        if !why.is_empty() {
            bad += 1;
        }
    }
    if bad > 0 {
        return Err(Error::Check(format!("{bad} locale(s) do not match their manifest")));
    }
    Ok(())
}
