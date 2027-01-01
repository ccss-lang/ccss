// The Vite plugin: its hooks, each a call into the module that does the work.
//
// NOTE: after editing the plugin, run `pnpm build` to update dist/.
// Vite loads from dist/ per package.json exports — editing src/ alone has no effect
// until rebuilt.

import type { Plugin } from "vite"
import { pluginApi } from "./api.js"
import { buildStart } from "./build-start.js"
import { finishBundle, withFirstPaint } from "./bundle.js"
import { hotUpdate } from "./hot-update.js"
import { Modules } from "./modules.js"
import type { CCSSOptions } from "./options.js"
import { configureParts, createParts } from "./parts.js"
import { watch } from "./watch.js"

export type { Diagnostic } from "./diagnostics.js"
export type { CCSSOptions, CCSSPluginApi, Checked, Problem, ThemeStart } from "./options.js"

export function ccss(options: CCSSOptions = {}): Plugin {
  // The resolution is `ccss.json`'s, which the language server reads too.
  // So is the prefix of a production build's names, which the compiler reads there.
  for (const key of ["resolution", "prefix"]) {
    if (key in options) {
      const was = JSON.stringify((options as Record<string, unknown>)[key])
      throw new Error(`\`${key}\` isn't an option of the plugin's: set it in ccss.json, { "${key}": ${was} }`)
    }
  }
  const parts = createParts(options)
  const modules = new Modules(parts)

  return {
    name: "vite-plugin-ccss",
    enforce: "pre",
    api: pluginApi(parts),

    configResolved(config) {
      configureParts(parts, config)
    },

    async buildStart() {
      await buildStart(parts, this)
    },

    resolveId(id, importer) {
      return modules.resolveId(this, id, importer)
    },

    load(id) {
      return modules.load(this, id)
    },

    // Without the `themes` option there's nothing to add, and
    // SvelteKit, which has no index.html, warns of a plugin with this hook.
    transformIndexHtml:
      Object.keys(parts.themes.start).length === 0 ? undefined : { order: "pre", handler: (html) => withFirstPaint(parts, html) },

    generateBundle: {
      order: "post",
      handler(_outputOptions, bundle) {
        finishBundle(parts, bundle)
      },
    },

    configureServer(server) {
      watch(parts, server)
    },

    handleHotUpdate: {
      order: "pre",
      handler: (context) => hotUpdate(parts, context),
    },

    // Kill the daemon when the dev server / build tears down so no orphan process
    // is left behind. Both hooks are best-effort; whichever fires disposes once.
    closeWatcher() {
      parts.tailwind.dispose()
      parts.order.dispose()
      parts.compiler.dispose()
    },

    closeBundle() {
      parts.compiler.dispose()
    },
  }
}
