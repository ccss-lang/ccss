---
title: Command line
description: The ccss, ccss-check and ccss-types commands.
---

The Vite plugin compiles for you, so most projects need only the first two of these.

| Command | |
|---|---|
| `ccss-check` | [Check the whole project](#check-a-project): styles, theme files and types. |
| `ccss-types` | Write the types of every `.ccss` file, without a build. Run it before `tsc` in CI. |
| `ccss src/card.ccss --format` | Format a file in place. `--print-width <n>` sets the line length. |
| `ccss --theme-sync --src-dir src --config ccss.json` | Bring the [theme variables](/docs/theme-variables/) in your theme files up to date. With `--check`, write nothing, and exit 1 if any file is out of date. |
| `ccss --lsp` | The [language server](/docs/editors/), on stdin and stdout. |
| `ccss --guide` | Print how to write ccss, on one page. |
| `ccss --help` | List everything, including the commands the plugin uses. |

Run them with `npx`, or from a script in `package.json`.

## Check a project

`ccss-check` is for CI, a commit hook or a coding agent. It changes none of your files. In one run, it:

- compiles every `.ccss` file and lists all the errors and warnings, each with its file and line. While any
  file fails to parse, it lists only the parse errors
- finds two classes your code [puts together in both orders](/docs/order/#what-the-compiler-checks), since
  only one can be kept. It reads the order in your components, as a build does
- names the [theme files](/docs/theme-variables/) that are out of date
- runs your type checker, which finds a variant that doesn't exist or a class that's gone: `vue-tsc` where
  you have `.vue` files, `svelte-check` where you have `.svelte` files, otherwise `tsc`

It exits 1 if it finds anything but a [warning](/docs/order/#what-the-compiler-checks). If it can't check some types, because there's no
`tsconfig.json` or `vue-tsc` isn't installed, it says which, and that alone doesn't fail it.

```text
src/toast.ccss:4:14: error: unknown composed class 'crad' in '.toast'; did you mean `card`? …
[ccss-check] 12 .ccss files: 1 error, 0 warnings
[ccss-check] types not checked: fix what's above first
```

## With pnpm

pnpm links only the commands of packages you list yourself. `ccss` comes with the plugin, so add it first:
`pnpm add -D @ccss-lang/compiler`. Without that, `npx ccss` asks npm for an unrelated package with the same
name. `ccss-check` and `ccss-types` are the plugin's own, so they work as they are.
