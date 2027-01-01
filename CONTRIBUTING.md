# Contributing to ccss

## Layout

```
compiler/            the compiler, `ccss` (Rust): parser (ccss.pest), lowering, output, the
                     dev daemon, the language server and the formatter
crates/theme/        ccss-theme: the reader of theme blocks, used by the compiler (no deps)
packages/
  runtime/           @ccss-lang/runtime: the resolver the generated code calls, and the
                     theme runtime
  vite-plugin/       @ccss-lang/vite-plugin: compiles .ccss imports in Vite, and the
                     `ccss-types` and `ccss-check` bins
  ccss/              @ccss-lang/compiler: finds the installed compiler binary, and a `ccss` launcher
  platforms/*/       @ccss-lang/compiler-<platform>: the compiler binary for one platform
  lang-ccss/         @ccss-lang/codemirror: CodeMirror 6 language support (a Lezer grammar)
examples/            small apps: vite/ is the README's quick start, and one for each framework
editors/             editor setup for the language server
  vscode/            the VS Code extension: a TextMate grammar, and a client for the language server
  helix/, zed/       a Helix configuration and a Zed extension, with their queries for tree-sitter-ccss
tree-sitter-ccss/    a tree-sitter grammar
tools/               packing, the tarball check, and measurement scripts
```

## How the pieces fit

The plugin finds every `.ccss` file under its `srcDir` and has the compiler build them as one
project (`ccss --build`, or in dev a long-running `ccss --daemon`). For each file the compiler
writes a TypeScript module (one export per class), its declarations, and its CSS. The plugin serves
these in place of the `.ccss` import, and writes the declarations into a mirror of `src/` for
TypeScript. A class with variants exports a function that calls `createResolver` from
`@ccss-lang/runtime`. Theme blocks become CSS files: `virtual:ccss-themes`, served by the
plugin, imports those a page can start in and loads the rest through the runtime's
`createThemeRuntime`.

In a production build the compiler plans the whole tree at once: short class names, classes that
always appear together merged, and one stylesheet.

## Building

You need Rust 1.88 or later (CI uses 1.99.0), Node 20.19+ or 22.12+, and pnpm.

```sh
cargo build --release          # the compiler: target/release/ccss
pnpm install
pnpm -r build                  # the plugin's dist/, the runtime's dist/, lang-ccss's parser
pnpm --filter @ccss-lang/codemirror run dist
```

Inside this repository the plugin runs `target/release/ccss`, or `target/debug/ccss` when there's
no release build.

## Testing

```sh
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test --locked --manifest-path tree-sitter-ccss/Cargo.toml   # needs Rust 1.90
cargo build --release --locked -p ccss --bin ccss   # the plugin's tests run it
pnpm -r typecheck
pnpm -r test
```

The editor grammars, tree-sitter-ccss, lang-ccss and the VS Code extension's, are tested on every
`.ccss` file in the repository; `CCSS_CORPUS=<dir>` adds an app's to each. After a change to
`tree-sitter-ccss/grammar.js`, run `tree-sitter generate` (0.25.8) there and commit `src/`. Helix and
Zed fetch the grammar at a commit: once the change is on main, put its commit in
`editors/helix/languages.toml` and `editors/zed/extension.toml`.

`node tools/vscode-check.mjs` runs the VS Code extension in an installed VS Code, with no window: run it
after a change to the extension or to the language server.

A pre-commit hook runs the Rust and JS tests, and commit messages follow
[Conventional Commits](https://www.conventionalcommits.org) (commitlint checks them).

## Packing

`tools/pack.sh` packs every package as a tarball, with a platform package for each binary you
give it, through pnpm (which applies each package's `publishConfig`; npm doesn't, and the packages'
`prepack` refuses it):

```sh
cargo build --release
tools/pack.sh ../ccss-tarballs linux-x64-gnu=target/release/ccss
```

The platform names are `linux-x64-gnu`, `linux-arm64-gnu`, `darwin-x64` and `darwin-arm64`. The
release binaries are built by `tools/release-build.sh <platform> <target dir>`: on Linux it links
against glibc 2.17's symbol versions with zig and cargo-zigbuild (the versions are in
`.github/workflows/ci.yml`), so the binary runs on older systems than the one that built it.

`tools/tarball-check.sh` packs everything, then installs the tarballs into a copy of
`examples/vite` outside the repository, with npm and with pnpm, and builds, serves and typechecks
it. Every install goes through `tools/registry-guard.mjs`, which refuses any request for a ccss
package's name, so nothing is fetched from the registry under those names: the app overrides each
of them to a tarball (a platform with no binary here, to a stub with its `os` and `cpu`). With
`--keep` it leaves its scratch directory, where `app-npm` and `app-pnpm` are installed apps to copy
the setup from.

`tools/frameworks-check.mjs --tarballs <dir> --out <dir>` installs the packed packages into the React,
Vue, Svelte and Solid apps in `examples/`, typechecks and builds each, and drives it in headless Chrome:
variants, the palette, and edits shown without a reload.

## CI

`.github/workflows/ci.yml` runs the tests above and the tarball check on Linux and macOS, on pushes
to `main` and on pull requests. `.github/workflows/release.yml` builds the four binaries on their
own runners, runs the Linux ones on glibc 2.17 and 2.34 in containers, packs every package, and
runs the tarball check on each platform. Its tarballs are the run's artifacts: it publishes
nothing.

Neither workflow has run yet. Their Linux x64 steps have been run by hand, on an x86_64 laptop;
until the workflows run, these are untested:

- macOS, on x64 and on arm64: no binary has been built or run;
- the Linux arm64 binary on arm64 hardware;
- the Linux binaries on glibc 2.17 and 2.34, in the release workflow's containers;
- the workflow files themselves.

## The contract

A change to the compiler or the plugin is held to six lines. Each needs a corpus that isn't in
this repository: an application of 213 `.ccss` files whose source isn't public ("the application"
below), or a port of a design system written by a script in `tools/` from the system's npm packages:
Spectrum 2 (`s2-port.py`) and Spectrum CSS (`spectrum-port.py`). Times are taken idle on an x86_64 laptop
(AMD Ryzen 7 5700U, 16 threads). An ARM board (Orange Pi Zero 3) is measured too and reported, with
no target.

1. **Bytes on the Spectrum 2 port.** The production output, gzip and brotli, within 1 KB of the
   prototype's on the same port (`tools/s2-check.py`, mode `states-g`: 48,629 B gzip).
2. **Drawing on the Spectrum 2 port.** Cases where the production build draws unlike Spectrum 2:
   no more than the dev build's on the same port (76), counted by `tools/s2-check.py`.
3. **The application and the Spectrum CSS port.** Lines 1 to 3 of `tools/cascade-check.py` at 0 on the
   application: production draws what dev draws, no style depends on which CSS loaded first, and
   every media query takes effect when it matches. On both, production's bytes no more than a class
   per component with short names (`tools/size-check.py`).
4. **Build.** The application's production `--build` within 100 ms median (`tools/build-check.py`). The
   Spectrum CSS port's time is reported, with no target.
5. **Hot reload, fast and accurate** (`tools/hmr-check.mjs`). In a Vite dev server with the plugin,
   in headless Chrome, on the application: from an edited file's write returning to the first frame
   painted with the new computed style, at most 100 ms at p90 over at least 30 edits of each kind
   (a value in one class; a value in a class others compose; a variant's value; a class list
   `@compose` changes; a theme value; with `--tailwind`, a Tailwind utility no file composed before).
   After every edit the page draws what a fresh load of the same sources draws, and no edit reloads
   the page unless it adds or removes a class.
6. **Memory** (`tools/memory-check.py`). The language server and the dev daemon, each driven as
   its client drives it over a copy of the application: over 10,000 edits of one file (6.5 KB, with
   `@inject`), after 200 to warm up, each grows by at most 100 B an edit and holds no more than
   64 MB resident, both when an edit changes a value and when it renames a class.

[`tools/README.md`](tools/README.md) lists every script there: the release's, these, and the
measurements that settled one question each.
