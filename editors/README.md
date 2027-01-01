# Editor support for CCSS

Two independent pieces:

- **A grammar** — syntax highlighting: tree-sitter's (`../tree-sitter-ccss/`) for Neovim, Helix and
  Zed, TextMate's (`vscode/syntaxes/`) for VS Code.
- **Language server** (`ccss --lsp`) — completion, navigation, rename, diagnostics and formatting.

They compose: the grammar colours the buffer, the LSP answers completion and
reports the build's errors and warnings. The same `ccss --lsp` binary serves every editor.

## What the language server does

Run over stdio as JSON-RPC (`ccss --lsp`). Current capabilities:

- **Completion**, context-aware. Variable completions also carry their
  per-variant values, so you see what a var resolves to (and whether it's set)
  before picking it, and one that's a color is marked as a color, for the
  editor's swatch.
  | You type inside…        | You get                                  |
  | ----------------------- | ---------------------------------------- |
  | `@compose { … }`        | component class names (the project's `*Styles`), a reference sheet's classes with their rules, and Tailwind's utilities and variants |
  | `var( … )`              | declared custom properties (`--…`) + their values, a reference sheet's too |
  | `@inject { … }`         | CSS property names                        |
  | `@<axis>[ … ]`          | that axis's variants (e.g. `cobalt-dark`) |
  | property position       | CSS property names                        |
  | value position          | CSS-wide keywords (`inherit`, `unset`, …) |
- **Hover** — introspection for whatever's under the cursor:
  | Hover over…             | You see                                  |
  | ----------------------- | ---------------------------------------- |
  | a `@compose` token / class | the component's source preview; for a reference sheet's class, its rules, the comment above it, the sheet and the package's version |
  | a `var(--x)`            | every declaration of `--x` and its value per variant, with a reference sheet's comment above it |
  | an `@inject` property   | the `--<owner>-<prop>` variable it mints, and its values |
  | a `@<axis>[<variant>]`  | the axis/variant it names                 |
- **Tailwind** — with the `tailwind` generator in `ccss.json`, the names completed are the ones Tailwind
  lists for your entry, which the dev server or `ccss-types` writes to a file: the language server runs
  no Tailwind. They're completed after the variants typed (`dark:hover:bg-`), a utility's opacities after
  its `/`, up to 200 at a time, nearest first. A listed utility the project hasn't composed before has a
  note until the file is saved. A changed `ccss.json`, reference sheet or list is read within a second,
  and a project's first `ccss.json` at the next change to a `.ccss` file.
- **Go-to-definition** — jump from a `@compose` token to the component's `.ccss` or the reference sheet
  that has the class, or from a `var(--x)` to its declaration(s) (one target per declaring variant),
  in a reference sheet too.
- **References** (`textDocument/references`) — every place the project's `.ccss` files write a name: a
  class in a `@compose` or a selector; a custom property at its declarations, its `var()`s and the
  `@inject` that mints it; a theme variant at its blocks and in `[data-theme-<axis>="…"]`. What
  TypeScript imports isn't read.
- **Rename** (`textDocument/rename`) — a custom property or a theme variant, in every `.ccss` file at
  once. Code that sets the property or picks the variant from outside `.ccss` files is left for you to
  change. Refused, with the reason: a class, whose name TypeScript imports; a variable an `@inject`
  mints; a name a reference sheet has; a name already taken; and any while a file that has the name
  doesn't parse.
- **Outline** (`textDocument/documentSymbol`) — a file's classes with their state blocks, nested rules
  and variants, its theme, `@media` and `@keyframes` blocks, and its custom properties.
  `workspace/symbol` finds a class or a theme variant of the project by name.
- **Colors** (`textDocument/documentColor`) — a swatch at each `var(--x)` that is
  one color: every value it's declared with is that color, or another property's
  `var()` that is. One whose theme variants differ has none. A color sRGB doesn't
  have is shown as the nearest it has.
- **Diagnostics** — the errors and warnings `ccss --build` reports, at the same
  places in the same words: after each change the server builds the project as
  the build does. A change to one file updates every other file whose errors it
  adds or removes (an unknown `@compose` class, say). A file follows the
  `resolution` of the `ccss.json` nearest above it: with `"scoped"`, it's checked
  as `ccss <file>` checks it, with only the files it imports, and `@compose`
  completion, hover and go-to-definition reach only their classes. While a file
  doesn't parse, it shows only its parse error. Beyond the build, a `var(--x)` declared nowhere
  (no theme, `:root`, or `@constants` block, project-wide) is an error with a
  precise span; `unset` is normal authoring state and is never flagged. Only a
  `var()`'s name is read as a use, and nothing in a comment or a string is read.
- **Quick fixes** — a diagnostic that asks "did you mean `x`?" changes the name
  to `x` as a code action: an unknown property, an unknown `@compose` class, a
  `var(--x)` declared nowhere, and a compound's unknown variant or option. The
  name offered is the nearest one ccss knows, one edit away for a name of four
  characters or fewer and two for a longer one. A custom property in quotes
  (`"--brand"`) or without its `var()` (`color: --brand`) becomes
  `var(--brand)`, a missing `;` is added, and an extra one is removed.
- **Formatting** (`textDocument/formatting`) — the document as `ccss --format` writes it: two-space
  indents whatever the editor's tabs, and a comma-separated value broken into lines past column 80,
  or past another with `ccss --lsp --print-width <n>`. Only what changes is sent, so the cursor stays
  where it is in the text. A file that doesn't parse is left as it is.

All of this reads from one shared, position- and value-aware project index
(`compiler/src/index.rs`) built on the same in-memory incremental project the dev
daemon uses, so it stays current as you edit. Static CSS vocabulary is vendored
from `mdn-data` (see `compiler/src/css_vocab.rs`).

The server discovers `.ccss` files from the workspace root sent in `initialize`
(recursively, skipping `node_modules` and dot-dirs). Pass `--src-dir <dir>` to
seed a specific directory eagerly instead.

## Neovim

Requires Neovim 0.11+ for built-in LSP completion. Build the binary first
(`cargo build --release` in the repo), then point at
`target/release/ccss`.

```lua
-- Treat .ccss as its own filetype (also what the tree-sitter grammar keys on).
vim.filetype.add({ extension = { ccss = "ccss" } })

-- Start the CCSS language server for .ccss buffers.
vim.api.nvim_create_autocmd("FileType", {
  pattern = "ccss",
  callback = function(args)
    local root = vim.fs.root(args.buf, { "ccss.json", "package.json", ".git" })
      or vim.fn.getcwd()
    vim.lsp.start({
      name = "ccss-lsp",
      -- the binary's path, unless it's on $PATH
      cmd = { "ccss", "--lsp" },
      root_dir = root,
    }, { bufnr = args.buf })
  end,
})

-- Auto-trigger completion (Neovim 0.11+).
vim.api.nvim_create_autocmd("LspAttach", {
  callback = function(args)
    local client = vim.lsp.get_client_by_id(args.data.client_id)
    if client and client.name == "ccss-lsp" then
      vim.lsp.completion.enable(true, client.id, args.buf, { autotrigger = true })
    end
  end,
})
```

To format on save:

```lua
vim.api.nvim_create_autocmd("BufWritePre", {
  pattern = "*.ccss",
  callback = function(args)
    vim.lsp.buf.format({ bufnr = args.buf, name = "ccss-lsp" })
  end,
})
```

With conform.nvim, `lsp_format = "fallback"` does the same, with no formatter set for `ccss`.

With a completion plugin (nvim-cmp / blink.cmp), add the standard
`nvim_lsp` source — the server needs no special configuration.

## VS Code

Install [CCSS](https://marketplace.visualstudio.com/items?itemName=ccss.ccss) from the Marketplace:

```sh
code --install-extension ccss.ccss
```

Its source is in [`vscode/`](vscode/), whose README says what it does and how it finds the compiler. To
install it from a clone of this repository, package it and install the file:

```sh
pnpm install
cd editors/vscode
pnpm dlx @vscode/vsce package --no-dependencies   # writes ccss-<version>.vsix
code --install-extension ccss-*.vsix
```

## Helix

Requires Helix 25.07 or later. From a clone of this repository:

1. Copy the tables of [`helix/languages.toml`](helix/languages.toml) to
   `~/.config/helix/languages.toml`. Its `ccss` is the one on `PATH`: put a path there for another.
2. Link the queries, which have the colors and the indentation:

   ```sh
   mkdir -p ~/.config/helix/runtime/queries
   ln -s "$PWD/editors/helix/queries/ccss" ~/.config/helix/runtime/queries/ccss
   ```

3. Fetch the grammar and build it, which takes a C compiler. Without this line, first in
   `languages.toml`, Helix fetches every grammar it knows:

   ```toml
   use-grammars = { only = ["ccss"] }
   ```

   ```sh
   hx --grammar fetch
   hx --grammar build
   ```

`hx --health ccss` says what's found. The server's project is the topmost folder above a file that has a
`ccss.json`, up to the repository's; else the repository. To format on save, add `auto-format = true` to
the `[[language]]` table. A project can name its own compiler in its `.helix/languages.toml`:

```toml
[language-server.ccss]
command = "node_modules/.bin/ccss"
```

(npm puts it there with the Vite plugin; pnpm, only with `@ccss-lang/compiler` in the project's own
`package.json`.)

## Zed

The extension is in [`zed/`](zed/). It isn't in Zed's registry yet: with [Rust](https://rustup.rs)
installed, run `zed: install dev extension` from the command palette and choose `editors/zed` in a clone
of this repository. The first time, Zed also downloads the C compiler it builds grammars with.

It has no compiler of its own. It runs the one the project's Vite plugin runs: the one `CCSS_BINARY`
names, else the one installed in the project, else `ccss` on `PATH`. To run another, name it in Zed's
settings, with the argument that makes it a language server:

```json
"lsp": { "ccss": { "binary": { "path": "/path/to/ccss", "arguments": ["--lsp"] } } }
```

The server's project is the folder you open, so open a project's own folder, not one with several.

## Regenerating the CSS property list

`compiler/src/css_vocab.rs` carries a vendored list of standard CSS properties.
The regeneration command lives in that file's module docs. The pseudo-class and
CSS-wide keyword lists alongside it are hand-curated.
