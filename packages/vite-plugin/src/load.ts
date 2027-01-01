// What the package's commands share: the project's own ccss plugin, from its Vite config, so that
// `binary`, `srcDir`, `cacheDir` and the rest are the ones the app uses.

import { dirname, resolve } from "node:path"
import { loadConfigFromFile, type Plugin } from "vite"
import type { CCSSPluginApi } from "./options.js"

export interface Loaded {
  /** Has the entry asked for. */
  api: CCSSPluginApi
  /** The Vite config's own root, else the folder given. */
  root: string
  /** The folder the Vite config is in. */
  viteDir: string
}

/** The value after `flag` in `argv`. */
export function arg(argv: string[], flag: string): string | undefined {
  const i = argv.indexOf(flag)
  return i === -1 ? undefined : argv[i + 1]
}

/**
 * The ccss plugin, which has to have `entry`, of the Vite config in `--root` (by default the
 * working folder) or at `--config`.
 */
export async function loadPlugin(argv: string[], entry: keyof CCSSPluginApi): Promise<Loaded> {
  const root = resolve(arg(argv, "--root") ?? process.cwd())
  const configFile = arg(argv, "--config")
  const loaded = await loadConfigFromFile(
    { command: "build", mode: "production" },
    configFile ? resolve(root, configFile) : undefined,
    root,
  )
  if (!loaded) throw new Error(`no vite config found under ${root}`)

  // Plugins may be nested arrays, promises or falsy (conditional plugins): flatten like Vite.
  const flatten = async (xs: unknown[]): Promise<unknown[]> => {
    const all = await Promise.all(xs.map(async (x) => ((x = await x), Array.isArray(x) ? flatten(x) : [x])))
    return all.flat()
  }
  const isCcss = (p: unknown): p is Plugin =>
    typeof p === "object" && p !== null && (p as Plugin).name === "vite-plugin-ccss"
  const ccss = (await flatten(loaded.config.plugins ?? [])).find(isCcss)
  if (!ccss) throw new Error(`vite-plugin-ccss is not in the plugins of ${loaded.path}`)
  if (typeof (ccss.api as Partial<CCSSPluginApi> | undefined)?.[entry] !== "function") {
    throw new Error(
      `the vite-plugin-ccss in ${loaded.path} predates ${entry} — rebuild the plugin (pnpm build in packages/vite-plugin)`,
    )
  }
  return {
    api: ccss.api as CCSSPluginApi,
    root: loaded.config.root ? resolve(root, loaded.config.root) : root,
    viteDir: dirname(loaded.path),
  }
}
