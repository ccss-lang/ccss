#!/usr/bin/env node
// `ccss-types` — write every `.ccss` declaration without running Vite.
//
// Meant as a `pretypecheck` script: a fresh checkout has an empty
// `node_modules/.cache/vite-plugin-ccss`, so every `import './x.ccss'` and the
// `virtual:ccss-themes` reference fail typechecking until a build or dev run has
// filled it. This loads the project's `vite.config`, finds the ccss plugin (so the
// `binary`/`srcDir`/`cacheDir`/`resolution` options are the ones the app uses) and
// runs its type generation directly.
//
// Usage: ccss-types [--root <dir>] [--config <vite.config>]

import { loadPlugin } from "./load.js"

async function main(): Promise<void> {
  if (process.argv.includes("--help") || process.argv.includes("-h")) {
    console.log("Usage: ccss-types [--root <dir>] [--config <vite.config>]")
    return
  }
  const { api, root } = await loadPlugin(process.argv, "generateTypes")
  const t0 = performance.now()
  await api.generateTypes(root)
  console.log(`[ccss-types] declarations written in ${(performance.now() - t0).toFixed(0)}ms`)
}

main().catch((e: unknown) => {
  console.error(`[ccss-types] ${e instanceof Error ? e.message : String(e)}`)
  process.exit(1)
})
