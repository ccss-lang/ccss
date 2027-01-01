---
title: Plugin options
description: What the Vite plugin takes.
---

```ts title="vite.config.ts"
import { ccss } from "@ccss-lang/vite-plugin"

ccss({ extraSrcDirs: ["../ui/src"] })
```

Every option is optional.

| Option | Default | |
|---|---|---|
| `srcDir` | `src` | Where the plugin looks for `.ccss` files and the components that use them. |
| `extraSrcDirs` | none | More folders to compile with it, such as a package of shared components. |
| `themes` | none | The variant each theme axis starts in, so that [the first frame](/docs/themes/#the-first-frame) has it. |
| `appLayer` | `"base"` | The name of the [layer](/docs/order/#layers) under every ccss class. `false` for none. |
| `daemon` | `true` | In dev, keep one compiler running between saves, so that a save reads only the files that changed. |
| `cacheDir` | `node_modules/.cache/vite-plugin-ccss` | Where generated files go. |
| `binary` | the installed one | The compiler to run. It has to be the plugin's own version. |
| `debug` | `false` | Log what the plugin does. |

What isn't specific to Vite, such as theme axes and class name prefixes, is in
[`ccss.json`](/docs/ccss-json/), where the editor reads it too.
