use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "rustpack", bin_name = "rustpack", disable_version_flag = true)]
pub struct Cli {
    /// Print the binary version and the manifest format it writes
    #[arg(long, short = 'V')]
    pub version: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// A value that becomes one folder or file name (`--locale`, `--handle`): it must be a single plain
/// path segment. A locale is joined into the folder whose `rustpack/` is replaced and a handle
/// starts a bundle file name, so a separator, `.` or `..` would point either outside that folder.
fn plain_segment(v: &str) -> Result<String, String> {
    let plain = !v.is_empty() && v != "." && v != ".." && !v.contains(['/', '\\', '\0']);
    if plain { Ok(v.to_string()) } else { Err("not a single plain name (no `/`, `\\`, `.` or `..`)".into()) }
}

/// Which release, area, theme and locales.
#[derive(Args, Debug)]
pub struct Target {
    /// Magento release root (holds app/, vendor/, pub/static/)
    #[arg(long)]
    pub root: PathBuf,
    /// `adminhtml` or `frontend`
    #[arg(long, value_parser = ["adminhtml", "frontend"])]
    pub area: String,
    /// `Vendor/theme`
    #[arg(long)]
    pub theme: String,
    /// Locale folder(s); all deployed locales when omitted
    #[arg(long = "locale", value_parser = plain_segment)]
    pub locales: Vec<String>,
    /// Write `rustpack/` under `<out>/<area>/<Vendor>/<theme>/<locale>/` instead of the release
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Parser threads
    #[arg(long, default_value_t = 2)]
    pub threads: usize,
    /// `<flag>=on|off` for this run (`template_pack`, `shapes`, `preload`, `idle_prefetch`); wins over
    /// `app/etc/config.php` `system/default/rustpack/build/<flag>`
    #[arg(long = "feature")]
    pub features: Vec<String>,
    /// `<switch>=on|off` for this run (`template_guard`, `grid_data_once`, `grid_rows_early`,
    /// `pagebuilder_on_open`);
    /// wins over `RUSTPACK_SWITCHES` and `app/etc/config.php` `system/default/rustpack/admin/<switch>`.
    /// Admin only: a `frontend` build applies none of them
    #[arg(long = "transform")]
    pub transforms: Vec<String>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Compute and write core + page-handle bundles and the manifest
    Build {
        #[command(flatten)]
        target: Target,
        /// Only these page handles (default: every page handle of the area)
        #[arg(long = "handle", value_parser = plain_segment)]
        handles: Vec<String>,
        /// The previous release's `pub/static` folder: its bundle files that this build does not
        /// produce are copied in (not listed in the new manifest). Missing: nothing is carried.
        #[arg(long)]
        previous: Option<PathBuf>,
        /// JSON file `{"<handle>": ["<module id>", …]}`: ids most recorded views used while loading.
        /// Those and what they load stay in `<handle>`, the rest goes to `<handle>.rp-later`.
        /// Admin only. No file, or a handle it does not name: the bundle is written as one
        #[arg(long)]
        split: Option<PathBuf>,
        /// Developer mode: a deployed file that is a symlink is bundled when its real target is a
        /// regular file with the same extension below a `web/` folder of `<root>/app/code`,
        /// `<root>/app/design` or `<root>/vendor`, or below `<root>/lib/web`; `rustpack/dev-sources.json`
        /// lists every file the build examined, by size and modification time
        #[arg(long)]
        dev_symlinks: bool,
    },
    /// Show the manifests and check their files
    Status {
        #[command(flatten)]
        target: Target,
    },
    /// Compare the module sets of screens with reference sets measured in a browser
    Coverage {
        #[command(flatten)]
        target: Target,
        /// Reference folder (`bundles/<screen>.ids.json` or `<screen>.ids.json`); repeatable
        #[arg(long = "reference", required = true)]
        references: Vec<PathBuf>,
        /// JSON list of the mixin targets the reference run left out (`srvBx`)
        #[arg(long)]
        mixtargets: Option<PathBuf>,
        /// `screen=handle,handle`; replaces the built-in admin screen list
        #[arg(long = "screen")]
        screens: Vec<String>,
        /// Minimum coverage per screen, percent
        #[arg(long, default_value_t = 95.0)]
        bar: f64,
        /// Print every missed id (default: the first 40 per screen)
        #[arg(long)]
        all: bool,
        /// Show how the code reaches this id on each screen (root source and dependency path)
        #[arg(long = "explain")]
        explain: Vec<String>,
    },
}
