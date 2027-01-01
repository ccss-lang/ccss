// Which project a `.ccss` file is part of, and which ccss compiler that project has.
import { existsSync, realpathSync } from "node:fs"
import { homedir } from "node:os"
import { delimiter, dirname, join, resolve } from "node:path"
import { PACKAGES } from "@ccss-lang/compiler"

/** `dir` and every folder above it, nearest first. */
function upwards(dir: string): string[] {
  const parent = dirname(dir)
  return parent === dir ? [dir] : [dir, ...upwards(parent)]
}

/**
 * The folder of the project `file` is in, whose `.ccss` files are built together: the nearest above
 * it with a `ccss.json`; else, within the workspace `folder` it's in, the nearest with a
 * `package.json`; else `folder`. Undefined for a file in no workspace folder and under no
 * `ccss.json`, since the server reads every `.ccss` file in a project's folder, and the file's own
 * could be the home folder.
 */
export function projectRoot(file: string, folder: string | undefined): string | undefined {
  const above = upwards(dirname(file))
  const configured = above.find((dir) => existsSync(join(dir, "ccss.json")))
  if (configured || !folder) return configured
  const inside = above.slice(0, above.indexOf(folder) + 1)
  return inside.find((dir) => existsSync(join(dir, "package.json"))) ?? folder
}

/** Where the package `name` is for code in `from`, as Node looks for it; its real path, since pnpm links it. */
function packageDir(from: string, name: string): string | undefined {
  const found = upwards(from).map((dir) => join(dir, "node_modules", name)).find((dir) => existsSync(dir))
  return found && realpathSync(found)
}

/** The compiler installed in the project at `root`: the Vite plugin's, else its own. */
function installed(root: string): string | undefined {
  const key = `${process.platform}-${process.arch}${process.platform === "linux" ? "-gnu" : ""}`
  const platform: string | undefined = PACKAGES[key as keyof typeof PACKAGES]
  if (!platform) return undefined
  // Each package is looked for from the one that depends on it: pnpm links it there alone.
  for (const from of [packageDir(root, "@ccss-lang/vite-plugin"), root]) {
    const ccss = from && packageDir(from, "@ccss-lang/compiler")
    const dir = ccss && packageDir(ccss, platform)
    if (dir && existsSync(join(dir, "bin", "ccss"))) return join(dir, "bin", "ccss")
  }
  return undefined
}

/**
 * The compiler for the project at `root`, in the order the Vite plugin looks: the one named
 * (`setting`, where the plugin has its `binary` option), `CCSS_BINARY`'s, the one installed, then
 * `ccss` on `PATH`. A path that's named is used whether or not there's a file at it, so that a
 * wrong one is reported.
 */
export function findCompiler(root: string, setting: string, env: NodeJS.ProcessEnv = process.env): string | undefined {
  if (setting) return resolve(root, setting.replace(/^~(?=\/)/, homedir()))
  if (env.CCSS_BINARY) return env.CCSS_BINARY
  const onPath = (env.PATH ?? "").split(delimiter).filter(Boolean).map((dir) => join(dir, "ccss"))
  return installed(root) ?? onPath.find((file) => existsSync(file))
}
