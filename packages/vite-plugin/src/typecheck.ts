// Which type checkers a project needs, and how to run them over all of it.

import { existsSync, readdirSync, readFileSync } from "node:fs"
import { dirname, extname, join, relative, resolve } from "node:path"

export interface TypeChecker {
  name: string
  /** Its command, in a `node_modules/.bin`. */
  bin: string
  args: string[]
  /** The config it checks the files of. */
  config: string
}

export interface TypeChecks {
  checkers: TypeChecker[]
  /** What none of them checks, and why. */
  unchecked: string[]
}

/** The files only a framework's own checker reads. Each checker reads `.ts` files as well. */
const FRAMEWORKS = [
  { ext: ".svelte", name: "svelte-check" },
  { ext: ".vue", name: "vue-tsc" },
]

/**
 * `tsc`'s arguments for one config, and `vue-tsc`'s. Each config is checked on its own, and not
 * with `-b`: that has no `--noEmit` before TypeScript 5.6, refuses it (TS6310) where a config with
 * files of its own has `references`, and writes `.tsbuildinfo` files. The last three options keep
 * those from being written here; `tsBuildInfoFile` alone is an error (TS5069) before 5.6.
 */
const tscArgs = (config: string) => [
  ...["--noEmit", "-p", config],
  ...["--composite", "false", "--incremental", "false", "--tsBuildInfoFile", "null"],
]

/** `dir` and each folder above it. */
function upFrom(dir: string): string[] {
  const above = dirname(dir)
  return above === dir ? [dir] : [dir, ...upFrom(above)]
}

/** Parse JSON that may have comments and trailing commas, as a `tsconfig.json` may. */
export function parseJsonc(text: string): unknown {
  // A string is matched first, and kept, so what looks like a comment in one stays.
  const kept = (s: string, what: RegExp) => s.replace(what, (_, string?: string) => string ?? "")
  const plain = kept(text.trim(), /("(?:\\.|[^"\\])*")|\/\*[^]*?\*\/|\/\/[^\n]*/g)
  return JSON.parse(kept(plain, /("(?:\\.|[^"\\])*")|,(?=\s*[}\]])/g))
}

/**
 * The config at `path` and all those its `references` lead to, without any that has no files of
 * its own and is there for its references, as Vite's templates have.
 */
function configs(path: string, seen = new Set<string>()): string[] {
  if (seen.has(path)) return []
  seen.add(path)
  const text = readFileSync(path, "utf-8")
  let config: { extends?: unknown; files?: unknown[]; include?: unknown; references?: { path: string }[] }
  try {
    config = (parseJsonc(text) ?? {}) as typeof config
  } catch (e) {
    throw new Error(`types not checked: ${path}: ${(e as Error).message}`)
  }
  const references = (config.references ?? []).map((r) => {
    const at = resolve(dirname(path), r.path)
    return at.endsWith(".json") ? at : join(at, "tsconfig.json")
  })
  // One that extends another may have that one's `include`.
  const bare = config.files?.length === 0 && !config.include && !config.extends && references.length > 0
  return [...(bare ? [] : [path]), ...references.flatMap((r) => configs(r, seen))]
}

/** The extensions of the files in `dir` and the folders in it, but for hidden ones and packages. */
function extensions(dir: string, found = new Set<string>()): Set<string> {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.name.startsWith(".") || entry.name === "node_modules") continue
    if (entry.isDirectory()) extensions(join(dir, entry.name), found)
    else found.add(extname(entry.name))
  }
  return found
}

/**
 * What to run to check the types of the project in `root`, whose Vite config is in `viteDir`: over
 * the nearest `tsconfig.json` from the one up to the other, and each config it refers to, the
 * checker of each framework that has files beside the config, else `tsc`. Throws if there's a
 * `tsconfig.json` and no `tsc`, since passing would say the types are right.
 */
export function typeChecks(root: string, viteDir: string): TypeChecks {
  const above = upFrom(resolve(root))
  const end = above.indexOf(resolve(viteDir))
  const dirs = end < 0 ? [above[0], resolve(viteDir)] : above.slice(0, end + 1)
  const tsconfig = dirs.map((d) => join(d, "tsconfig.json")).find(existsSync)
  if (!tsconfig) return { checkers: [], unchecked: [`no tsconfig.json in ${dirs.join(" or ")}`] }

  const checkers: TypeChecker[] = []
  const unchecked = new Set<string>()
  /** The frameworks' extensions met beside a config, each checked or in `unchecked`. */
  const met = new Set<string>()
  const named = (dir: string) => relative(process.cwd(), dir) || "."
  for (const config of configs(tsconfig)) {
    const dir = dirname(config)
    const installed = (name: string) =>
      [...upFrom(dir), ...above].map((d) => join(d, "node_modules", ".bin", name)).find(existsSync)
    const has = extensions(dir)
    let own = false
    for (const { ext, name } of FRAMEWORKS.filter((f) => has.has(f.ext))) {
      met.add(ext)
      const bin = installed(name)
      if (!bin) {
        unchecked.add(`the ${ext} files in ${named(dir)}, since ${name} isn't installed`)
        continue
      }
      own = true
      const args = name === "svelte-check" ? ["--workspace", dir, "--tsconfig", config] : tscArgs(config)
      checkers.push({ name, bin, args, config })
    }
    if (own) continue
    const bin = installed("tsc")
    if (!bin) throw new Error(`types not checked: ${config} is there, but typescript isn't installed`)
    checkers.push({ name: "tsc", bin, args: tscArgs(config), config })
  }
  // A config kept apart from its files (`config/tsconfig.app.json`, with `../src`) had only `tsc`.
  const has = extensions(dirname(tsconfig))
  for (const { ext, name } of FRAMEWORKS.filter((f) => has.has(f.ext) && !met.has(f.ext))) {
    unchecked.add(`the ${ext} files in ${named(dirname(tsconfig))}, since ${name} runs only for a config in a folder above them`)
  }
  return { checkers, unchecked: [...unchecked] }
}
