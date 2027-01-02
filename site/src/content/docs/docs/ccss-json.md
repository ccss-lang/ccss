---
title: ccss.json
description: The project settings that the build and the editor share.
---

Put it beside `vite.config.ts` or in `src/`. Every key is optional, and a key that isn't listed here is an
error.

```json title="ccss.json"
{
  "themeAxes": { "palette": ["background", "color"] },
  "references": ["./outside.css"]
}
```

| Key | Default | |
|---|---|---|
| `themeAxes` | none | Which theme axis each property that an `@inject` names belongs to. See [theme variables](/docs/theme-variables/). |
| `references` | none | Stylesheets you didn't write in ccss, whose custom properties and classes you use. |
| `generators` | none | Programs that write such stylesheets. There's one, [`tailwind`](/docs/tailwind/). |
| `inline` | `"none"` | `"injected"` writes the values of `@inject`'s variables into the production CSS where the theme doesn't change them. See [theme variables](/docs/theme-variables/#leaving-the-variables-out-of-production). |
| `prefix` | two characters from your package's name | Starts every class name in production, so that two builds on one page don't collide. `""` for none. |
| `resolution` | `"global"` | How class names are shared. See below. |

## `references`

ccss reads these sheets and never writes them out, so the page has to load them itself. Their custom
properties count as declared, and [`@compose`](/docs/composition/) can take their classes. Each entry is one
of:

- a path from `ccss.json`: `"./outside.css"`
- a file in a package: `"some-ui/dist/vars.css"`
- a sheet that goes with certain versions of a package. If another version is installed, the build and the
  editor say so:

```json
{ "sheet": "./kobalte.css", "package": "@kobalte/core", "versions": ["0.13"] }
```

## `resolution`

- `"global"`: one set of class names for the whole project. Any file can compose any class.
- `"scoped"`: a file composes only its own classes and those of files it names with
  `@import "./other.ccss";`. Two files can use the same class name. In dev each class is written with a
  tag for its file after it, as in `title_tfK9MB`, so take a class from the file's export. Names of
  `@keyframes` and of `@inject`'s variables are still shared by the whole page.
