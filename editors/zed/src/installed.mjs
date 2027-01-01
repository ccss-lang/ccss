// Prints the path of the ccss compiler installed in the project at the folder given last, or nothing:
// the Vite plugin's, else the project's own.
import { existsSync, realpathSync } from "node:fs"
import { dirname, join } from "node:path"
import { pathToFileURL } from "node:url"

/** Where the package `name` is for code in `dir`, as Node looks for it; its real path, since pnpm links it. */
function packageDir(dir, name) {
  const at = join(dir, "node_modules", name)
  if (existsSync(at)) return realpathSync(at)
  return dirname(dir) === dir ? undefined : packageDir(dirname(dir), name)
}

const root = process.argv.at(-1)
for (const from of [packageDir(root, "@ccss-lang/vite-plugin"), root]) {
  const ccss = from && packageDir(from, "@ccss-lang/compiler")
  const path = ccss && (await import(pathToFileURL(join(ccss, "index.js")))).binaryPath()
  if (path) {
    process.stdout.write(path)
    break
  }
}
