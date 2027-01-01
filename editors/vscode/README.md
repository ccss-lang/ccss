# CCSS for VS Code

Highlighting for `.ccss` files, and what the project's own compiler says of them, from the language
server in it (`ccss --lsp`):

- the errors and warnings of the build, as you type, with a fix for each "did you mean"
- completion of classes in `@compose`, custom properties with their values, theme variants and CSS
  properties
- hover, Go to Definition, Find All References, the outline, and Go to Symbol in Workspace
- rename of a custom property or a theme variant, in every `.ccss` file
- a swatch at each `var()` that's one color
- formatting

## The compiler

The extension has no compiler of its own. It runs the one the project's Vite plugin runs, so the
editor and the build agree: the one `CCSS_BINARY` names, else the one installed in the project (with
`@ccss-lang/vite-plugin`), else `ccss` on `PATH`. If your Vite config gives the plugin a
`binary`, give the same path to the setting `ccss.path`, which comes before them all. After installing
or updating a compiler, run **CCSS: Restart Language Server**.

There are compilers for Linux (glibc) and macOS, each on x64 and arm64. On Windows, open the project in
WSL. Until you trust a workspace, its compiler doesn't run, and its files have highlighting alone.

## Projects

Each project has a server of its own. A file's project is the nearest folder above it with a
`ccss.json`; else the nearest with a `package.json`, within the folder you opened; else that folder. A
file in no folder you've opened, with no `ccss.json` above it, has highlighting alone.

## Settings

| Setting | Default | |
|---|---|---|
| `ccss.path` | | The compiler to run: an absolute path, or one from the project's folder. |
| `ccss.format.printWidth` | `80` | The column past which the formatter breaks a comma-separated value into lines. |
| `ccss.trace.server` | `"off"` | `"messages"` or `"verbose"` logs what VS Code and the server send each other, in **CCSS: Show Output**. |

To format on save:

```json
"[ccss]": { "editor.formatOnSave": true }
```
