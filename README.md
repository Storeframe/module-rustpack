# Rustpack: faster Magento admin and storefront JavaScript, keeping RequireJS and Knockout

JavaScript bundler for the Magento 2 and Mage-OS admin and storefront, with its build step written in Rust. Bundles RequireJS and Knockout per page type after every static content deploy, without replacing RequireJS, Knockout or extensions. An alternative to Baler, MagePack and Advanced Bundling.

Module `Storeframe_Rustpack`. The result of a long series of experiments, each measured or, where an estimate already fell below its bar, estimated: what survived is in this module, what did not is in [RESEARCH.md](https://github.com/Storeframe/module-rustpack/blob/main/RESEARCH.md) in the module repository (not part of the installed package).

Rustpack makes the Magento 2 / Mage-OS admin and storefront load their JavaScript much faster, **without replacing RequireJS, Knockout or the UI components**. Extensions need no changes: their code runs as shipped, and a script an extension changes through a mixin is never bundled. Where the module does change behaviour (scripts from other sites start later, see "Settings") or can still fail (see "Known limits"), this README says so.

It is a normal Magento module with a small helper program (written in Rust) inside it. The program prepares script bundles during the deploy; the module puts them on the pages. Each bundle carries a one-line credit comment; the code in it stays that of Magento and the extensions.

## The problem

A Magento page does not load its JavaScript once. RequireJS discovers it piece by piece: a script loads, says it needs three more, those load and ask for more. A product edit page in a busy admin needs close to 500 files this way. Even from the browser cache, that chain of small requests, plus Knockout building hundreds of UI components, is where most of the time goes. The server is usually not the slow part.

## The ways to make it faster

| Approach | What it does | Why it is not enough, or not for everyone |
|---|---|---|
| Magento's own JS bundling | Packs all scripts into size-based chunks | No choice per page: every page downloads nearly everything, which is often slower in practice |
| Magento's JS merging | Glues the files listed in the page head together | The RequireJS modules, which are the bulk, still load one by one |
| MagePack | Records what a few sample storefront pages load in a headless browser, then builds a common bundle plus one bundle per recorded page type | Storefront only. Needs a browser to record (once, and again when the shop's code changes) and Node to build the bundles. Modules a sample page did not load stay single files |
| Baler | Bundles from a static scan | Storefront only, one bundle per theme, never finished |
| A new storefront (Hyvä and similar) | Drops RequireJS and Knockout from the storefront | The fastest storefront, but a rebuild of the theme, and extensions need compatible versions. The admin is unchanged |
| A new admin (server-rendered, or a single-page app) | Replaces the admin UI | Fastest admin, but breaks every extension that adds admin screens, grids or form fields |
| Faster versions of Knockout, RequireJS, jQuery or Prototype with the same API | Swaps the libraries underneath, extensions unchanged | Tried piece by piece: only Magento's template helper was a real hot spot (fixed in Rustpack). The libraries themselves compile in milliseconds, so slimmer versions gained 1–20 ms; see RESEARCH.md in the module repository |
| **Rustpack** | Reads the shop's own code at deploy and builds one shared bundle plus one bundle per page type, for admin and storefront | Keeps the existing stack, so it cannot remove Knockout's own work on the page; see "Where the ceiling is" |

Rustpack keeps RequireJS, Knockout and the extensions as they are; what that leaves on the table is in "Where the ceiling is". Going further means replacing the frontend itself. No head-to-head speed test against MagePack or Baler was run.

## What it changes

- **Hundreds of files become a few bundles.** The admin product edit page goes from about 470 script requests to about 80.
- **Each page type gets its own bundle**, worked out from layout files, UI component files, templates and the RequireJS configuration. No page is visited, no browser is needed, and a page nobody tested still gets a correct bundle. It is not an exact fit: some files stay single (on a storefront page about 55, such as mixin targets and small libraries kept out on purpose), and on admin pages 27–47% of the bundled modules did not run during load. Both are explained in RESEARCH.md.
- **A few admin tasks no longer happen twice or too early**: grids stop building their rows twice, Page Builder starts when it comes into view, and a template check that almost always fails is skipped.
- **The next admin page can be ready before you click** (Chrome and Edge): pressing Back on a form shows the list almost at once.

Measured on a heavy admin (many extensions), warm browser:

| Screen | Faster by |
|---|---|
| Customer grid | 28% |
| Product edit | 18–22% |
| Order grid | 18% |
| Product grid | 9–20% |
| Back from a form to its list, page prepared | 1.5 s → 0.15 s |

On the storefront, pages were usable 1.3 to 3.7 seconds sooner on desktop and about 1 second sooner on a slow phone. First paint was unchanged on most pages measured; on a slow phone the checkout painted about 0.8 seconds later.

On a light admin with few extensions there is nothing to gain: the stock loading is already fast enough.

## Where the ceiling is

- **Knockout still builds every component.** After the scripts are in, a heavy product form still spends about a second building its parts. Making that faster means changing how Knockout and the UI components work, which breaks extensions.
- **On a phone, pictures and other sites' scripts dominate.** A typical storefront page carries about 2 MB of pictures and 1 MB of third-party scripts against 0.4 MB of its own JavaScript. Rustpack leaves pictures alone. Third-party scripts are held until the visitor's first input by `rustpack/storefront/outside_later`, which is on by default (see below).
- **First paint does not get earlier.** It waits for the stylesheets and the few scripts in the page head, which Rustpack does not remove.

What was tried for each of these, with the numbers, and what did not work: [RESEARCH.md](RESEARCH.md).

## Safety

- **A problem means normal loading.** Before adding bundles to a page, the module checks the settings, that the bundles belong to this deploy and that no file was changed. In the browser a small safety script reloads a missing, broken or very late bundle as single files. One known exception is listed under "Known limits": a shared admin bundle more than 30 seconds late.
- **Extensions keep their changes.** A script that an extension changes through a RequireJS "mixin" is never put in a bundle.
- **Scripts loaded outside RequireJS stay apart.** A script added with a plain `<script>` tag that calls `define()` without a name (common in UMD library builds) would otherwise be mistaken by RequireJS for the next module that loads. The safety script gives it its own private name and runs it, so neither it nor the page's modules break.
- **It steps back by itself** when another extension moves or rewrites its output, per page type, until the next deploy or cache flush. The code names no theme and no extension; see "Extensions that move scripts" below for the fix. It does name a few scripts of Magento's own admin, for the admin speed features (see "Admin speed features and Magento's scripts").
- **No Magento or extension file is changed.** Only plugins, observers and settings. The admin speed features change the copy of a script inside a bundle, never the file itself.
- **Follows Magento's mode.** In production mode the deploy builds the bundles. In developer and default mode a static content deploy or `bin/magento rustpack:build` builds them, and an edited script is never hidden behind an old bundle (see "Developer mode").

## Requirements

- Magento Open Source 2.4.7 or newer, or Mage-OS 3.6 or newer (composer floors: the module versions of Magento 2.4.7).
- PHP 8.1 to 8.5, as the Magento or Mage-OS version allows.
- A Linux server on x86_64 or ARM64 with glibc 2.34 or newer (Debian 12, Ubuntu 22.04 and later; not Alpine).
- No Rust toolchain. The helper program ships ready-built in `bin/` for both processor types, and no build step runs at install. To build it yourself, the source is in the repository's [`rust/`](https://github.com/Storeframe/module-rustpack/tree/main/rust) folder (Rust 1.99 or newer; `dev/release.sh` builds both programs). The composer package leaves the source out.
- Where it was tested: run on shops with Mage-OS 3.6, 4.0 and 4.1. Speed was measured on a heavy Mage-OS 3.6 admin and a light Magento 2.4.8 admin (see RESEARCH.md). On Magento 2.4.7 (PHP 8.1) the module was only compiled (`setup:di:compile`) and its unit tests run, in a container, not on a shop.

## Install

Install the module (`app/code/Storeframe/Rustpack`, or the composer package `storeframe/module-rustpack`), enable it and run a normal deploy. From the next page load on, every feature is on.

It needs Magento's JS bundling off, JS merging off and static file signing on, in every mode. If one of those does not hold, pages load the normal way.

```
bin/magento rustpack:status     # is it working, and if not, why
```

`rustpack:status` exits with 1 when the admin result is NOT READY (for example with JS bundling on) and with 0 otherwise, also while switched off. `rustpack:build` exits with 0 also when a build failed, so it never fails a deploy; `rustpack:build --strict` exits with 1 when a build failed.

The deploy builds bundles only for the themes and languages that are used, which takes seconds.

### When the bundles are built

| You run | Rustpack |
|---|---|
| `bin/magento setup:static-content:deploy` (every production deploy) | Builds the bundles automatically right after it. Nothing else to run. |
| No static content deploy (developer mode, or another tool prepares `pub/static`) | Run `bin/magento rustpack:build` yourself. |

If the shop uses compiled code (`generated/metadata` present, always in production mode), `setup:di:compile` must run before the build. A normal production deploy already does that.

Where each release has its own folder below `releases/` and a `current` link points at the live one (the layout several deploy tools use), the build also copies the bundle files of the release before into the new one. A page that a cache or an open browser tab still holds from that release then finds the bundles it asks for. In any other layout nothing is carried and nothing else changes.

Rustpack detects Magento's mode by itself and is made for production mode, where the full speed gain shows: the bundles are checked once per deploy and the browser caches them until the next one.

### Developer mode

Supported, so you can try the bundles locally. Caveats:

- After you install a module or edit a script, template or RequireJS configuration, that page loads single files (so you see your change) until you run `rustpack:build` again. `rustpack:status` names the changed file.
- Pages still load far fewer script files, but the server spends extra time per request checking the files the build looked at, most on slow shared folders of a local virtual machine. That cost was not measured again after 0.10.1, which made the check much cheaper.
- With the full page cache on, storefront pages it may store get no bundles. Turn the cache off while editing JavaScript; `rustpack:status` warns about it.
- Static file signing must be on and JS bundling and merging off, as in production. CSS, LESS and grunt are not touched.

### Extensions that move scripts ("defer JavaScript")

Rustpack adds one script tag (attribute `data-rustpack`) at the top of `<head>`. It must stay there, before RequireJS, so RequireJS knows the bundles before it loads anything. Some speed extensions move inline scripts to the end of the page or copy them. When that happens, `rustpack:status` lists a step-back for that page type, for example:

- `bundles-after-requirejs`: the tag was moved below RequireJS.
- `marker-duplicated`: the tag was copied, so it is on the page twice.

Pages still work, but that page type gets no bundles until the next deploy or cache flush. The fix is to tell the extension to leave tags with `data-rustpack` where they are. Most such extensions have an ignore list for this.

Example: Swissup Pagespeed (`swissup/module-pagespeed`) with "Defer Non-Critical JavaScript" on. In Stores > Configuration > Swissup > Pagespeed > Deferring Javascript Settings, add `data-rustpack` on its own line in "Ignore" (`pagespeed/js/defer_ignore`). Keep any lines already there: `config:set` replaces the whole list.

```
bin/magento config:show pagespeed/js/defer_ignore      # see the current list first
bin/magento config:set pagespeed/js/defer_ignore data-rustpack   # only if the list was empty
bin/magento cache:flush                                 # also clears the recorded step-backs
```

Then open the affected pages once and check that `rustpack:status` shows `storefront step-backs since this deploy: 0`. Each page should have the `data-rustpack` tag exactly once, in `<head>`, before `requirejs/require.js`.

## Settings

Stores > Configuration > Advanced > System, groups "Rustpack" and "Rustpack storefront".

| Setting | What it does | On by default |
|---|---|---|
| `rustpack/admin/enabled` | Admin pages use the bundles. Off, all admin features below stop too. | Yes |
| `rustpack/admin/template_guard` | Skips a template check that almost always fails. | Yes |
| `rustpack/admin/grid_data_once` | Grids no longer build their rows twice. | Yes |
| `rustpack/admin/grid_rows_early` | Grids ask for their rows as soon as filters and sorting are known. | Yes |
| `rustpack/admin/pagebuilder_on_open` | Page Builder starts when it comes into view. | Yes |
| `rustpack/admin/paint_first` | The page is shown before the bundles run. | Yes |
| `rustpack/admin/prerender` | The browser prepares the next admin page before the click. | Yes |
| `rustpack/storefront/build` | The deploy also builds storefront bundles. | Yes |
| `rustpack/storefront/enabled` | Storefront pages use the bundles. Per store view. | Yes |
| `rustpack/storefront/exclude_handles` | Page types that always load the normal way. | No |
| `rustpack/storefront/outside_later` | Scripts from other sites start after the page. Per store view. See below. | Yes |
| `rustpack/build/unused` | Also build themes and languages no store uses (for builds against another database). | No |

Turning a setting off works on the next page load. Turning a build-related one back on needs a deploy.

### Admin speed features and Magento's scripts

`template_guard`, `grid_data_once`, `grid_rows_early` and `pagebuilder_on_open` each work on one script of Magento's own admin, and the code names those scripts: Magento's template helper (`mage/utils/template`), the grid data provider (`Magento_Ui/js/grid/provider`) and the Page Builder editor field (`Magento_PageBuilder/js/form/element/wysiwyg`). Where a feature changes a script, it does so at build, in the copy inside the bundle; the file itself stays as Magento ships it.

A feature is applied only when the script's checksum is one of a known Magento version the feature was proven on. Any other content, such as a newer Magento version or a patched file, is bundled unchanged, and `rustpack:status` says that the feature was not applied. A script that an extension changes through a mixin is never in a bundle, so it is never changed either.

### Scripts from other sites start after the page

On by default since 0.10.6 (0 switches it off). This setting is independent of the bundles; it lives in this module because it serves the same goal: a storefront that becomes usable sooner. On, a small inline script at the top of every storefront page holds back scripts from another host until the visitor's first input (touch, click, key, scroll, mouse move) or 5 seconds after the page has loaded. They then start one at a time.

It decides by address and by how a script is loaded, never by name:

- Held: a script on another host that loads without order, either created by script (the usual tag, chat and widget snippets) or written in the page with `async`.
- Left alone: the shop's own host, anything RequireJS loads, a script with `async` switched off, module scripts, and a script written in the page without `async`.

What to know, since it is on by default:

- A visitor who leaves within 5 seconds without any input is not seen by such scripts, so analytics count fewer short visits.
- A consent banner or chat button that comes from another host appears at the first input or after 5 seconds.
- It works with or without the bundles and on any theme. Clean the page cache after switching.

Measured on a real shop with a simulated slow phone: Lighthouse score home 26–35 → 33–42, product 34–37 → 46–50, with first paint unchanged. Lighthouse sends no input, so in the test the scripts wait the full 5 seconds, and part of the gain exists only because they start after the test stops watching. A score gain is therefore not the same as what a visitor feels; see RESEARCH.md, "After the bundles".

### Switch off

```
bin/magento config:set rustpack/admin/enabled 0          # admin
bin/magento config:set rustpack/storefront/enabled 0     # storefront, all store views
bin/magento cache:clean config full_page
```

No deploy needed. The bundle files stay on disk and do no harm.

## Known limits

- The ARM version of the helper program has run in production, but its speed was not measured.
- The helper program needs glibc 2.34 or newer (Debian 12, Ubuntu 22.04 and later). It does not run on Alpine (musl) images. Where it cannot run, nothing is built and pages load the normal way.
- Runs in production, but not yet on a shop with a Hyvä storefront: such themes are detected and get no storefront bundles (their admin still does), and that detection was tested on a stand-in theme only.
- Only Chromium-based browsers were measured; Firefox and Safari were not.
- Stepping back is proven in production with a script-deferring extension, not yet with a one-page-checkout extension.
- If the admin's shared bundle arrives more than 30 seconds late, the product edit page can show script errors.

## For developers

| Path | What |
|---|---|
| `bin/` | the helper program for Intel/AMD and ARM, with checksums |
| `rust/` | its source, tests and build scripts (`rust/README.md`); not part of the installed package |
| `Plugin/BuildBundles.php`, `Console/Command/Build.php` | start the build after the static content deploy, or by hand |
| `Model/Build/BundleBuilder.php` | the build: which themes and languages, the helper program, SRI hashes |
| `Model/Build/SourcePublisher.php` | developer and default mode: links the source files into `pub/static` before the build |
| `Model/SelfCheck.php`, `Model/InUse.php` | every check and setting; which themes and languages are used |
| `Observer/InjectBundles.php` | adds the bundles to a page |
| `Model/Inject/Injector.php` | what is added to a page: the bundle list, the safety script, preload links |
| `view/base/web/js/fallback.js` | the safety script in the browser |
| `Console/Command/Status.php` | `rustpack:status` |

PHP unit tests are PHPUnit tests (PHPUnit 9.6 to 12) in the Magento layout; run them from a Magento or Mage-OS project
that has the module in `app/code/Storeframe/Rustpack` (or in `vendor/`), with Magento's unit test configuration.
The JavaScript tests are plain node scripts:

```
cd dev/tests/unit && ../../../vendor/bin/phpunit -c phpunit.xml.dist ../../../app/code/Storeframe/Rustpack/Test/Unit
cd ../../.. && for f in $(find app/code/Storeframe/Rustpack/Test/Unit -name '*Test.js'); do node "$f"; done
```

A wall-clock check of the page check's cost (group `performance`) depends on the machine and its load, so the
normal run skips it. To run it, from `dev/tests/unit`:

```
RUSTPACK_PERFORMANCE=1 ../../../vendor/bin/phpunit -c phpunit.xml.dist --group performance ../../../app/code/Storeframe/Rustpack/Test/Unit
```

Rules for changes: no theme, extension or page names in the code (the only names are the Magento admin scripts of the admin speed features, each tied to a checksum); never change Magento or extension files; every feature has its own setting; any failure must leave the page loading the normal way.

## Contributing

Issues and pull requests are welcome on [GitHub](https://github.com/Storeframe/module-rustpack). The GitHub repository is a mirror: a pull request is reviewed there, then applied by the maintainers in the main repository with credit to its author, and reaches GitHub with the next release. Pull requests are never merged on GitHub itself.

Please include the Magento or Mage-OS version, the theme, and what `bin/magento rustpack:status` reports. Never post shop URLs, admin paths, keys or customer data in an issue.

## Licence

[Open Software License 3.0](LICENSE.txt) (OSL-3.0), the same licence as Magento itself.

Architected by **Laurentius Judhianto** at [StoreFrame](https://www.storeframe.io).
