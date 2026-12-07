# rustpack (Rust source)

The command-line program behind the Magento module `Storeframe_Rustpack`. At a shop's static content deploy it reads the shop's code and writes per-page RequireJS bundles plus a manifest. It reads files only; it never crawls pages and never talks to the network.

How the whole thing works, every setting and how to switch it off are in the module's own `README.md` (`README.md` at the root of this repository). What was tested and with what result is in `RESEARCH.md` next to it.

## Commands

All run in a capped throwaway container, so the host stays responsive.

| Task | Command (from this folder) |
|---|---|
| Tests | `dev/cargo.sh test test --locked` |
| Formatting check (`rustfmt.toml`; without `--check` it rewrites the files) | `dev/cargo.sh clippy fmt --check` |
| Lints, warnings refused | `dev/cargo.sh clippy clippy --locked --all-targets -- -D warnings` |
| Debug build | `dev/cargo.sh dev build --locked` |
| Dependency and `unsafe` check | `dev/depcheck.sh` |
| Release binaries, x86_64 and aarch64 (glibc 2.34 or newer on the host) | `dev/release.sh <out-dir>` |

`dev/release.sh` writes `rustpack-x86_64` and `rustpack-aarch64`, each with a `.sha256`. These four files are what the module ships in its `bin/` folder; the module accepts exactly one version string (`Model/Binary.php`), so bump both together.

## What a build prints

One `rustpack build` handles one area and theme with all its languages. Besides the lines per language it prints:

| Line | Meaning |
|---|---|
| `against the previous release: N bundles unchanged, N changed, N new, N gone` | only with `--previous`. A bundle counts as changed when its bytes differ: a source file, its module list or a behaviour switch changed. The first names are listed. |
| `carry-forward: N files … kept for pages served before this deploy` | files of gone or changed bundles of the previous release, copied in so that a page served before the deploy still finds them. An unchanged shop carries 0 files; that is the normal case, not a failure. |
| `brotli: N bundles compressed now, N taken from an earlier folder` | compression is the costly step. A bundle whose bytes the previous release (or another theme of this deploy) already has is not compressed again; its `.br` is taken only after it decompresses to the same bytes. |
| `time by kind of work (summed over threads): …` | where the time went: discover, read, parse, scan, graph, render, check, hash, brotli, write, verify, carry, dedupe. Phases that run on several threads add up their threads. |

## How a build stays fast

Every bundle is still made from the source files of each build; nothing of an earlier build is trusted except a `.br` that decompresses to the same bytes. What is avoided is doing the same work twice inside one run:

- an answer that depends only on a file or an id is worked out once (the status and the dependencies of a module id, the file of a PHP class, the strings a PHP file names, the folders that hold UI component files);
- a JS source is parsed once per distinct text, whatever number of language folders hold it;
- a bundle that is made from the same ids and the same source bytes as one already made in this run is not put together, parsed, hashed and compressed again: the new folder gets hardlinks to the finished files. The first copy was read back from disk and hashed; a linked name is checked by being that same file;
- the dependency closures of the language folders are worked out side by side, and within one folder the bundles are put together and compressed on `--threads` threads; the folders themselves are written one after another. Equal files are looked for only among files of equal size.

None of this changes the output. With every behaviour switch off the bundles are those of 0.7.0 for the same input, plus the credit line each bundle carries since 0.10.8: `tests/build_cli.rs` pins their names for the fixture shop, and a name holds the hash of the bundle's bytes. Sharing work between folders changes no byte of the manifest (`src/bundle/tests.rs`).

## Rules

- Generic for every Magento 2 / Mage-OS shop: no theme, extension or page names in code. Behaviour is derived from the shop's own files.
- The dependency list is closed (`dev/depcheck.sh`).
