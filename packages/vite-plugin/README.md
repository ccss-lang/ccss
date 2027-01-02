# @ccss-lang/vite-plugin

The Vite plugin for [ccss](https://github.com/ccss-lang/ccss#readme): CSS with variants, composition
and themes, compiled to plain CSS and typed TypeScript.

```sh
npm install @ccss-lang/runtime
npm install --save-dev vite @ccss-lang/vite-plugin typescript
```

```ts
// vite.config.ts
import { defineConfig } from "vite"
import { ccss } from "@ccss-lang/vite-plugin"

export default defineConfig({
  plugins: [ccss()],
})
```

Each class in a `.ccss` file is an export of it. One with variants is a function of them, typed:

```css
/* src/button.ccss */
.button {
  padding: 0.5rem 1rem;

  @variants {
    intent {
      primary { background: #2557d6; }
      danger { background: #c62828; }
    }
  }
}
```

```ts
import { buttonStyles } from "./button.ccss"

element.className = buttonStyles({ intent: "danger" })
```

For TypeScript to find the types, add two lines to `tsconfig.json`'s `compilerOptions`, and run
`ccss-types` before `tsc` on a fresh checkout:

```json
"allowArbitraryExtensions": true,
"rootDirs": ["src", "node_modules/.cache/vite-plugin-ccss/types"]
```

`ccss-check` compiles every `.ccss` file, finds two classes your code puts together in both orders,
says which theme files are out of date and runs your project's own type checker, for CI or a commit
hook: it exits 1 if anything but a warning is found.

The [README](https://github.com/ccss-lang/ccss#readme) has the rest: the language, themes, the
plugin's options, Tailwind and editor setup.

It needs Vite 8 or later, Node 20.19+ or 22.12+, and Linux (glibc) or macOS.

## For coding agents

`npx skills add ccss-lang/ccss` installs a skill on writing ccss. The same text is in this package,
at `skills/ccss/SKILL.md`.

ccss is experimental: the language, the output and the plugin's options can change from one release to
the next.
