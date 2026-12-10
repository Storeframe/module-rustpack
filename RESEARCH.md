# Rustpack: what was tried

Every idea below was meant to make the Magento admin or storefront faster while keeping RequireJS, Knockout and extension compatibility. Each one was measured, or estimated where the estimate already fell below its bar; the ones that did not clear their bar were dropped.

Unless noted, numbers come from a heavy admin (Mage-OS 3.6, many extensions), warm browser, with and without Rustpack measured in the same hour. "Usable" is the time from opening a page until it can be used.

## Where the time goes

Before building anything: on the admin product edit page, the server answered in 0.75 s but the page became usable at 2.45 s. The browser loaded 474 script files (all from its cache) and Knockout built 521 components, 81% of them in closed sections. About 1.2 s of building happened after the last file arrived.

So the browser is the slow part: first the chain of small RequireJS requests, then Knockout's work. Everything below targets one of the two.

## Loading the scripts

| Idea | Result | Kept? |
|---|---|---|
| **One shared bundle plus one per page type**, found by reading the shop's code | Product edit −18 to −22%, customer grid −28%, order grid −18%, product grid −9 to −20%. Scripts on product edit 474 → 84 | **Yes**, the core of Rustpack |
| Register bundles through RequireJS's own `bundles` setting | −17 to −20% on product edit; no change to how modules are defined | **Yes**, the loading method |
| Templates inside the bundles | Template requests 32–70 → 0–2 per page; helps most on slower networks | **Yes** |
| Compressed copies and preload links | Shared bundle on the wire 832 KB → 180 KB, from the brotli `.br` copy the build writes next to each bundle. That size is reached only when the web server sends the `.br` file as it is (for nginx, `brotli_static on`); otherwise the server compresses on the fly or not at all | **Yes** |
| Show the page first, then run the bundles | Not slower anywhere, a small gain; fixed light screens that were 6–9% slower at "HTML visible" | **Yes** |
| Fetch the next deploy's bundles while the browser is idle | Open tabs keep working across a deploy | **Yes** |
| Preload every module from its declaration | Product edit 2.38 s → 2.73–2.82 s | No, slower |
| One bundle for the whole configuration screen | 1.6 × the size of what the page needs | No, split per section instead |
| Faster scheduling (microtasks), or a synchronous loader | Page errors on every load | No |
| Preload links for the files outside the bundles | Usable 0.16–0.30 s sooner on desktop, but first paint 0.35–1.2 s later | No |
| Bundles at higher download priority | 0.5–0.7 s gain on a realistic phone line (bar 1.5 s), first paint 0.4 s later | No |
| More libraries in the shared bundle | Shared bundle +51%, phone pages 1.6–2.5 s later | No |
| Find page contents by visiting pages in a browser (the MagePack way) | Works, but needs a browser on each shop, an admin login for admin pages, and a new recording whenever the shop's code changes. MagePack itself records a few storefront pages once and builds a common bundle plus one per page type; Node is needed to build, the browser only to record | No: reading the code finds the same and covers pages nobody visited |

**Mixins are the trap.** Once one module that an extension changes through a mixin is inside a bundle, every mixin on that page stops working (seen on 5 of 5 product grid and 11 of 11 product edit loads). Those modules are now never bundled, and every test checks the list of active mixins.

**A safety net is required.** Without one, a page with a missing bundle hangs for good (3 of 3). With the browser fallback it recovers at normal speed (5 of 5). A bundle that arrives cut in half breaks the page silently, so the server checks every file's fingerprint before adding bundles.

## Knockout and the UI components

| Idea | Result | Kept? |
|---|---|---|
| Skip the template check that almost always fails | CMS page edit about −17% in one run, product grid −4.5%. 0 differences from stock in 14,000 calls | **Yes** (`template_guard`) |
| Page Builder starts when it comes into view | Spinner gone 0.28 s sooner warm, 0.54 s sooner on a first visit | **Yes** (`pagebuilder_on_open`) |
| Build closed form sections only when opened | Only 43 ms sooner (bar 100 ms); work moves rather than disappears, and an early save loses fields | No (see also "Knockout 2.0" below) |
| Templates prepared at deploy | At most 77–103 ms of script time (bar 200 ms); templates are already bundled | No |
| A greyed form skeleton from the server | Shown from first paint but removed 0.1–0.3 s too early; layout jump and speed unchanged | No |
| An admin that never reloads the page | −16 to −28%, but forms doubled their fields and memory grew from 33 to 80 MB in 10 visits | No |
| Prepare the next admin page before the click | Back from a form: 1.5 s → 0.15 s | **Yes** (`prerender`), with server rules so only harmless pages are prepared |
| Back/forward cache in the admin | Blocked by Magento's no-store header, a security choice | No |

## Replacing the libraries with faster versions

The bolder idea: keep the same API, so every extension still works, but swap what runs underneath. A "Knockout 2.0", a "RequireJS 2.0", and slim versions of the older libraries built on what browsers now do natively.

| Idea | Result | Kept? |
|---|---|---|
| **Knockout 2.0: compile each template string once** | The hottest spot in the admin is Magento's template helper: 138 ms on product edit, from running `eval` on every call (74 ms) and a `JSON.parse` that throws (60 ms). Compiling once saves 74–90 ms, with byte-equal saved data | **Yes**, part of `template_guard` |
| Knockout 2.0: create closed sections later | −158 ms (simple product), −44 ms (complex); mostly moves work, and saving early loses fields | No |
| The same, safe on save: every save button waits until the remaining sections exist | Data equal on every save path (22 of 22 settled loads, 6 of 6 early saves). Gain 25–46 ms on "usable", inside the spread of two identical runs (up to 128 ms); all parts exist 0.2–0.7 s later and total script time rises by about 0.1 s | No: work moves, it does not disappear |
| Knockout 2.0: precompiled bindings | 10–20 ms; Knockout already caches them | No |
| Knockout 2.0: adopt prebuilt HTML instead of drawing it | Looks ready 0.7–1.2 s sooner, but works only 30–65 ms sooner (at most 75–215 ms). Not shareable between products or logins. Showing it and then redrawing is slower and causes script errors | No |
| RequireJS 2.0: a ready-made id → URL table and mixins merged at build time | Estimated under 0.2 s and sensitive to timing | No |
| RequireJS 2.0: faster scheduling (microtasks) or a synchronous loader | Page errors on every product edit load | No |
| RequireJS: let its own `bundles` setting do the work | Standard API, no fork, −17 to −20% on product edit | **Yes**, the loading method |
| Time-zone data (737 KB, about 40 KB compressed) on the browser's built-in `Intl` | The biggest library candidate on paper. Measured: 5–10 ms to compile and run, and order create never loads it (bar 50 ms) | No |
| A lighter `moment` on `Date` and `Intl` (storefront) | Estimated about 17 ms on a first visit | No, below the bar |
| Small helpers on native APIs (cookies, storage, media queries, query strings, an old chart polyfill) | Estimated 1–10 ms each | No, below the bar |
| jQuery and jQuery UI | Nearly every Magento and extension script depends on them; a rewrite would be a compatibility risk for a few KB | No, kept as they are |
| Prototype (admin, 219 KB, 63 KB compressed) | Changes built-in browser objects and has hundreds of call sites in core; it cannot be swapped like the others. A native rewrite with the same API is possible in principle but was not tried | Not tried |

The lesson: these libraries are already in the browser's cache and compile in milliseconds. What costs time is the chain of requests and Knockout's work on the page, not the size of the libraries. Only the template helper was a real hot spot, and it is fixed without replacing anything.

### Why the small gains were not added up

Each small idea fell below its own bar, but together they are not nothing. Added up for the heaviest admin screen, product edit (usable in about 1.8–2.4 s warm):

| Group | Combined gain | Problem |
|---|---|---|
| Safe pieces: precompiled bindings, time-zone data, cookie and storage helpers | about 20–35 ms (1–2%) | None in behaviour, but every replaced library must match the original's behaviour for every extension, through every Magento upgrade |
| Plus an address table and mixins merged at build time (RequireJS 2.0) | up to about 200 ms more, estimated only | The closest attempt (faster scheduling) broke the page; the rest is unmeasured |
| Plus later section creation and prebuilt HTML | about 75–220 ms more | Both change behaviour: fields lost on an early save, script errors on redraw |

On the storefront the slim library pieces add up to about 25 ms on a first visit, against 1–2 s on desktop and 15–21 s on a slow phone.

So it is risk against gain, plus proof:

- **Risk.** A swapped library is used by code nobody here has read: every extension, every custom theme. A small difference in behaviour shows up as a broken checkout or a form that saves wrong data, on some shop, later. The bundles carry no such risk: the code that runs is the original code.
- **Proof.** Gains of 5–20 ms are smaller than the spread between two identical runs (20–30 ms on these screens). They cannot be shown one by one, only estimated.
- **Upkeep.** Each replacement is a second copy of a library to keep equal to the original with every Magento release.

What would change the answer: one combined package of the safe pieces, measured as a whole against a single bar (for example 100 ms on product edit). It has not been built; on the numbers above it would land around 30 ms.

## The server side

| Idea | Result | Kept? |
|---|---|---|
| Grids building their rows twice | Confirmed on product and order grids; 0.45–0.6 s of server work saved on a product grid | **Yes** (`grid_data_once`) |
| Grid rows requested as soon as filters and sorting are known | Request leaves 75–176 ms earlier | **Yes** (`grid_rows_early`) |
| Grid rows handed over at once from a cache | Data 11 ms later or 96 ms sooner (bar 300 ms); the browser's own work still gates the rows by 1.2–1.5 s | No |
| Start the grid request before the grid exists | Filters and paging are not known yet: wrong rows, then a second request | No |
| Cache the product form description between loads | Would save 0.23 s, but no two descriptions were ever equal (0 of 13 similar products) | No |
| Cache only the field description, per attribute set | It is 23–27% of the page's server time, but 0 of 49 product pairs in a set had the same description once values were removed: it changes with the product's websites, store-view values and locale. Cacheable part at most 89–107 ms | No |
| Shrink the data inside the page | 20–25 KB on the wire, 3.5 ms to parse | No |
| Record which bundled modules each page really uses, and split bundles by it | Counts were exact, but no build change ever showed a gain from them | No, removed |

## The storefront

| Idea | Result | Kept? |
|---|---|---|
| Same bundles for storefront pages | Usable 1.3–3.7 s sooner on desktop, about 1 s of 15–21 s on a slow phone; first paint unchanged | **Yes** |
| Detect themes without RequireJS (Hyvä and similar) and leave them alone | Detected from the theme's own layout, no theme names | **Yes** |
| Step back when another extension rewrites the page | Checked before sending (0.3 ms per page) and in the browser | **Yes** |
| Prepare the next storefront page on hover | Usable 30 ms after the click if finished, but needs about 3 s in the background; after a normal hover the page came 1.0–1.5 s later | No |
| Start bundle downloads after the stylesheets | No gain on the phone | No |
| Hold scripts from other hosts until the visitor's first input, or 5 s after load | Phone score +8 to +12 points, blocked main-thread time about 7.5 s → about 1 s; see "After the bundles" below | **Yes**, as a setting; on by default since 0.10.6 |
| Modern image formats, HTTP/2, server cache tuning | Real gains, but server or content work, not a module | No, out of scope |

On a slow phone the checkout is usable about 5.5 s sooner, but its first paint comes about 0.8 s later and the layout moves a bit more while loading. The remaining phone time is mostly pictures (about 2 MB) and third-party scripts (about 1 MB), against 0.4 MB of the shop's own JavaScript.

One stylesheet per page type was also measured, after the bundles: on HTTP/2 the phone's first paint came 0.28–0.35 s later than with the separate files, so it was dropped. The earlier estimate of a 0.2–0.6 s gain assumed HTTP/1.1.

## In production

Measured on a production shop from its server logs, the days before against the days after, real visitors only:

| What | Before | After |
|---|---|---|
| Storefront: script files per page view | 56–57 | 16 |
| Storefront: first visit with an empty browser cache | 213 files, 366 KB | 62 files, 196 KB |
| Admin: script files per page view | 21 | 6 |
| Admin: first visit with an empty browser cache | 132 files | 26 files (same total size, about 465 KB) |
| Admin: order grid, server time | 0.49 s | 0.33 s |
| Fallbacks and step-backs | – | 0 once the shop was set up (see below) |

What the logs cannot show is when a page became visible or usable for a real visitor: no real-user timing was collected. On that same shop the server time of uncached storefront pages rose by about 60 ms (0.90–0.93 s → 0.98 s) with the release that brought Rustpack. That release changed other modules too, Rustpack's own check per page measures 0.25–0.5 ms, and the cause is not found.

Three things came up only in production:

| What happened | Cause | Answer |
|---|---|---|
| Home and content pages served without bundles (step-back) | An extension that defers scripts moved Rustpack's inline tag below RequireJS, and on some pages copied it | One line in that extension's ignore list; see "Extensions that move scripts" in the README. The step-back did its job: pages stayed correct |
| Admin bundles failed on a shop | A script that RequireJS did not load called `define()` without a name | Fixed in 0.10.2: the fallback gives such a definition its own module |
| Rustpack did nothing after a deploy | The shop's cached event configuration was older than the deploy, so the new observers never ran | A cache matter outside the module: clean the compiled configuration cache as part of the deploy |

## After the bundles: what still holds a phone page back

Measured on a real shop with a custom theme, the bundles already on, with Lighthouse's simulated slow phone (4× slower processor), three runs per state. Lab numbers from two different harnesses did not agree with each other (first paint 2.5 s in one, 9.8 s in the other), so every comparison below is within one harness.

**Where the main thread goes.** On the home page the browser spent about 10.8 s running scripts. By owner: a chat widget about 3.9 s, tag and analytics scripts about 3.5 s, the shop's own scripts about 7.5 s (the loader about 4 s, jQuery about 1.6 s, inline page scripts about 2 s; the parts overlap in Lighthouse's accounting). The longest single tasks all belonged to scripts from other hosts.

| Idea | Result | Kept? |
|---|---|---|
| Block every script from another host in the test browser (a ceiling, not a feature) | Blocked time 5.3–6.9 s → 1.6–2.0 s; score home 26 → 29–30, product 26 → 32–42 | Shows the size of the prize |
| Merge the stylesheets (Magento's own setting) | 21 → 7 stylesheet requests, score unchanged (home 28/29/29 before, 23/29/27 after) | No |
| Hold other hosts' scripts and release them at the `load` event | Home 28–29 → 28–32, product 34–37 → 39–41 | No: too little |
| Hold them until the first input, or 5 s after `load` | Home 28–29 → 40–41, product 34–37 → 47–48; blocked time 7–10 s → 1.2–1.6 s | **Yes**: `rustpack/storefront/outside_later` |
| The released setting on the shop, not injected by the test | Home 26–35 → 33–42, product 34–37 → 46–50; observed first paint unchanged | Confirms the lab |
| Load the first large picture eagerly with high priority | No change in the simulated largest-paint time | No |
| Move every script of the page, in order, to the end of the body so the head does not block first paint (rewritten in the test browser) | Score home 39–47 → 40–41, product 44–50 → 41–45; first paint later, not sooner (simulated 2.5–2.7 s → 3.3 s, observed 0.5–0.6 s → 0.75–0.85 s); no script errors | No |
| The same, plus stylesheets from other hosts made non-blocking | Same as the row above within the spread | No |
| Put the shop's remaining single script files into the bundles | Not possible or already rejected, see below | No |

**How the setting separates scripts.** By address and by how a script is loaded, never by name. Held: a classic script on another host that loads without order, created by script or written with `async`. Left alone: the shop's own host, anything RequireJS loads (`data-requiremodule`), a script with `async` switched off, module scripts, and a script written without `async` (code after it may depend on it). The script intercepts the `src` setter and `setAttribute`, and takes a parser-written `async` script out before it starts. Checked in Chromium, Firefox and WebKit: nothing runs twice, order among held scripts is kept, the first tap stays quick (41–76 ms to the next frame against 36 ms without the setting).

**What the setting costs.** A visitor who leaves within 5 s without any input is never seen by analytics. A chat button or consent banner from another host appears at the first input or after 5 s. It was off by default for that reason until 0.10.6, when every proven feature was switched on by default so the module works fully at install; set it to 0 to switch it off. The gain is real work moved out of the loading phase, but part of the score gain exists because the scripts start after the test stops watching; do not read the score as the visitor's gain.

**Why the remaining single files stay single.** After the bundles a page still loads about 55 of the shop's own script files one by one. Compared with the list a real browser loaded (`rustpack coverage`): about 20 can never be bundled (mixin targets, files that are not one `define`, shims), about 25 are small UMD libraries kept out of the shared bundle on purpose (see "More libraries in the shared bundle" above: phone pages came 1.6–2.5 s later), and the rest are dependencies of those or Page Builder widgets chosen while the page runs.

**What holds the score now.** With other hosts' scripts waiting, the score is lost on the simulated largest paint (12.4 s on a home page with a script-driven slider, 7.8 s on a product page; really observed in the same runs: 1.4 s and 0.8 s), on first paint (Lighthouse estimates 3.5–4 s for the five script files in the head, the stylesheets and a font stylesheet from another host) and, on that home page, on a layout shift from a slider picture without a size. None of these is the bundles' doing. Moving the scripts out of the head did not help (table above): the page then waits for the same stylesheets, and the scripts start later.

**Not tested for this setting.** Consent banners, payment buttons that come from another host on cart and checkout (the checkout itself was walked as a guest: all payment methods appeared), real Safari on a phone, and how sluggish the first tap feels on a slow real phone when everything is released at once.

## Found by review

An independent review of the code found defects that no test and no shop had shown. All are fixed; they are listed so the next reader knows where this code was weak.

| Defect | Effect | Fix |
|---|---|---|
| A backslash before a non-ASCII character inside a JavaScript string split the character | The parser thread died; the build reported success and silently left out that thread's share of the files | The character is skipped whole; a dead thread fails the build |
| The check for a foreign `bundles` map read string contents as code | Page text such as "two bundles: one price" in an inline script switched a page type back to normal loading until the next deploy | String contents are ignored |
| Check results stayed cached after a later `rustpack:build` | `rustpack:status` said ready while pages got no bundles | The build cleans them |
| The bundle folder was removed before the new one was renamed in | A failure in between left no bundles | The old folder is renamed aside and restored on failure |
| `--locale` was joined into paths unchecked | A crafted value could point the folder swap elsewhere | One plain path segment only |

## Developer mode

Bundles were first built for production mode only. In developer and default mode Magento serves source files through links, and they change between requests.

| Idea | Result | Kept? |
|---|---|---|
| Bundles in developer mode, checked against their source files | Works: a changed source file means the page loads without that bundle until the next build | **Yes** (0.10.0) |
| Check every bundle's own source list on each request | The admin dashboard took 2.5 s longer on the server | No |
| One deduplicated source list per theme and language, checked once per request | Removes most of that cost; the cost is server time, the page in the browser is not slower | **Yes** (0.10.1) |
| Bundles on pages that the full page cache stores, in developer mode | A cached page would keep pointing at bundles that no longer match | No: those pages get no bundles in developer mode |

Production output is byte-identical to the release before developer mode (2,124 files compared).

## Learning from real use (profile-guided bundles)

Compilers get faster code by watching how a program really runs and feeding that into the next build: profile-guided optimisation. We tried the same for bundles.

| Step | What it did | Result | Kept? |
|---|---|---|---|
| Record real use | Each admin page reported, when closed, which bundled modules ran at load, ran later, or never ran | Counts were exact (9 of 9 pages), and the next page was only 13 ms slower. 27–47% of the modules in a page's bundles never ran during load | No, removed |
| Split by recorded use | The next deploy kept in a page's bundle only what most real visits used at load; the rest loaded later | Built and tested, never shown to gain anything | No, removed |
| Retune between deploys | A background job rebuilt only the page types whose recorded use had changed, without a deploy | Built and tested, never shown to gain anything | No, removed |
| Counts in Redis instead of the database | No database write per page view, one view in ten sampled | Worked, but only fed the two steps above | No, removed |

Why it failed: the modules that never run are already in the browser cache and cost milliseconds to compile. Moving them out of the first bundle saves almost nothing, and loading them later adds a request when they are needed. Reading the code at deploy already gets the bundles right; real use had nothing left to correct. It was also a second moving part (records, retention, a background job) for no measured gain, so it went.

## The big ideas, in plain words

Four ways of thinking about the problem, and what became of each:

| Idea | In plain words | What we tried | What happened |
|---|---|---|---|
| **Keep it, do not rebuild it on every request** | Build a page's heavy parts once and reuse them, instead of building them again for every click | A cached product form between loads; prebuilt screen HTML the page adopts; an admin that never reloads | No two forms were ever equal, so nothing could be reused. Prebuilt HTML looked ready sooner but worked only 30–65 ms sooner. The never-reloading admin was 16–28% faster but leaked memory and doubled its forms |
| **Varnish for the admin** | Serve a ready page from a cache, as Varnish does for the storefront | Same tests as above; the browser's back/forward cache | Admin pages differ per user, per session and per record, and Magento marks them "never store". What did work is the browser preparing the next page just before the click (`prerender`): Back from a form went from 1.5 s to 0.15 s |
| **Redis for JavaScript** | Keep computed results around so the next page does not compute them again | Recording real use across pages; fetching the next deploy's bundles while the browser is idle; storing identical bundles once | The browser cache already keeps compiled scripts, so most of this was done for us. What stayed is the delivery side: idle prefetch, and one stored copy per identical bundle (disk per release 592 MB → 17.5 MB) |
| **Work like Alpine.js** | Do less at start: build only what is on screen, bind to HTML that is already there | Closed form sections built when opened; Page Builder when it comes into view; adopting prebuilt HTML | Page Builder when seen stayed (spinner 0.3–0.5 s sooner). Building sections later mostly moved the work and lost fields on an early save. Knockout cannot take over finished HTML without a rewrite. That is the step Hyvä (storefront) and Nebula (admin) take by replacing the stack |

## What this says about Magento

Magento's frontend engineering is better than its reputation. RequireJS gave Magento on-demand modules years before browsers had native modules. Knockout gave it declarative data binding before React and Vue were mainstream. The UI components build screens in the browser from a description the server sends, which is the same idea modern frameworks are built on.

The ideas are right. What makes it slow is how they are delivered: hundreds of small requests discovered one by one, a screen description of up to a megabyte built on every page, and every component created at start whether it is visible or not. Rustpack fixes the delivery and leaves the ideas alone. Replacing the ideas is a rebuild, which is what Hyvä and Nebula do.

## Light admins

On an admin with few extensions (Magento 2.4.8, 245 scripts on product edit) no screen gained in both runs. Rustpack is for heavy admins; on light ones it is neutral, never incorrect.

## The build

| Idea | Result | Kept? |
|---|---|---|
| Run the build inside Magento's static content deploy | No separate step to remember | **Yes** |
| Store identical bundles once | Disk per release 592 MB → 17.5 MB | **Yes** |
| Look up each module once, run work in parallel | Same output, about 6 × faster (286 s → 44 s on a large shop) | **Yes** |
| Build only the themes and languages that are used | About 21 s on that shop, a few seconds on a small one | **Yes** |
| Ship the helper program in the server image instead of the module | A bad build would reach every installation at once | No: it ships inside the module |

## Other tools considered

| Tool | Why not used |
|---|---|
| Magento's built-in bundling | Size-based chunks, no per-page choice |
| MagePack | Storefront only; needs a headless browser to record sample pages (again when the code changes) and Node to build; modules no sample page loaded stay single files |
| Baler | Storefront only, one bundle per theme, never left alpha |
| A Rust command-line tool for Magento | Copies Magento's size-based bundling, no per-page bundles |
| A new admin UI, or another platform | Breaks extensions; the slow part is the admin's browser code, which a new server does not change |

No head-to-head speed test against MagePack or Baler was run; the comparison is by design.

## Lessons about measuring

- Measure on a realistic network. With the test browser next to the server, network delay is zero and the first-visit gain is hidden.
- The browser's built-in throttle overstated gains; a real shaped line (1.6 Mbit/s, 150 ms) gave a third of the number.
- Some screens run at two speeds even without Rustpack. Judge them on pooled runs, with and without Rustpack in the same hour.
- A fresh browser for every load understates the gain: the browser's code cache never warms.
- Check that "off" is really off, and check the list of active mixins, not only that the page renders.
- Leave a pause between loads; a busy server distorts the result.

## Open questions

- The ARM program has run in production, but its speed was not measured. Firefox and Safari: not measured yet.
- A shop with a Hyvä storefront: detection tested on a stand-in theme only.
- Checkout payment and shipping steps: not measured.
- Stepping back is proven in production with a script-deferring extension; not yet with a one-page-checkout extension.
- A late shared admin bundle (over 30 s) can still leave script errors on product edit.
- Real-user timing (when the page is visible and usable for real visitors) before and after: not collected.
- The 60 ms rise in uncached server time on one production shop: cause not found.
- Developer mode: the remaining server cost per request has not been re-measured after 0.10.1.
- Ideas for after scripts: fonts that do not make the page jump. One stylesheet per page type was measured and dropped.
