---
title: Editors and agents
description: Completion, errors, rename and formatting, and a guide for coding agents.
---

The compiler is also a language server. In any editor below you get:

- completion for classes, custom properties, variants and theme axes, and [Tailwind's
  utilities](/docs/tailwind/) if you use them
- the build's errors and warnings as you type, with quick fixes
- hover, go to definition, find references and an outline
- rename, for custom properties and theme variants
- formatting, and color swatches

| Editor | |
|---|---|
| VS Code | The extension in [`editors/vscode`](https://github.com/ccss-lang/ccss/tree/main/editors/vscode). It isn't in the marketplace yet. |
| Neovim | Set it up as in [`editors/`](https://github.com/ccss-lang/ccss/tree/main/editors). |
| Helix | [`editors/helix`](https://github.com/ccss-lang/ccss/tree/main/editors/helix) |
| Zed | [`editors/zed`](https://github.com/ccss-lang/ccss/tree/main/editors/zed) |
| CodeMirror 6 | The `@ccss-lang/codemirror` package: highlighting, folding and completion, without the language server. |

Any other editor that speaks the language server protocol can run `npx ccss --lsp`. The grammar for
tree-sitter is in [`tree-sitter-ccss`](https://github.com/ccss-lang/ccss/tree/main/tree-sitter-ccss).

## Coding agents

ccss comes with a one-page guide written for agents. Install it as a skill:

```sh
npx skills add ccss-lang/ccss
```

Or have the agent run `npx ccss --guide`, which prints the same page.
