// The plugin's `api`, for the `ccss-types` and `ccss-check` commands: a build's work outside Vite.

import { isAbsolute, resolve } from "node:path"
import type { ResolvedConfig } from "vite"
import { cleanStaleMirrorDts, syncDts } from "./artifacts.js"
import { buildStart } from "./build-start.js"
import { readDiagnostic, type CompileError } from "./diagnostics.js"
import type { CCSSPluginApi, Checked, Problem } from "./options.js"
import { configureParts, type Parts } from "./parts.js"

export function pluginApi(parts: Parts): CCSSPluginApi {
  return {
    generateTypes: (root = process.cwd()) => generateTypes(parts, root),
    check: (root = process.cwd(), find) => check(parts, root, find),
  }
}

/**
 * A build's config for both, which have no Vite: only what the plugin reads when it's resolved,
 * `command: "build"` so artifacts land in the build cache and a compile
 * failure throws (dev mode only warns), and an `fs.allow` list for it to push onto.
 */
function buildConfig(root: string): ResolvedConfig {
  const config = { command: "build", root: resolve(root), server: { fs: { allow: [] as string[] } } }
  return config as unknown as ResolvedConfig
}

/** See {@link CCSSPluginApi.generateTypes}: `configResolved` and `buildStart`, run outside Vite. */
async function generateTypes(parts: Parts, root: string): Promise<void> {
  configureParts(parts, buildConfig(root))
  await buildStart(parts, {
    error(e: string | CompileError): never {
      throw new Error(typeof e === "string" ? e : e.message)
    },
    warn(message: string): void {
      console.warn(`[ccss] warning: ${message}`)
    },
  })
  await parts.tailwind.writeNames()
}

/** See {@link CCSSPluginApi.check}. */
async function check(parts: Parts, root: string, find?: (source: string, from: string) => Promise<string | undefined>): Promise<Checked> {
  const { project, compiler, sync, themes, tailwind, order } = parts
  configureParts(parts, buildConfig(root))
  compiler.check()
  // Beside a build's cache, not in it: a build trusts what its own manifest says of the files there.
  project.cacheDir = resolve(project.cacheDir, "check")

  const files = project.files()
  const checked: Checked = { files: files.length, errors: [], warnings: [], misordered: [], outOfDate: [] }
  // A deleted file's declaration would let its imports typecheck.
  cleanStaleMirrorDts(project.typesDir, project.srcDir)
  // An error of the whole project (a class in two files) is every file's: it's said once.
  const said = new Set<string>()
  const say = (to: Problem[], text: string) => {
    if (said.has(text)) return
    said.add(text)
    const read = readDiagnostic(text)
    to.push(read && isAbsolute(read.file) ? read : { message: text })
  }

  if (files.length === 0) {
    say(checked.errors, `no .ccss files under ${project.srcDir}`)
    return checked
  }
  if (tailwind.sheets) {
    try {
      await tailwind.generate(files)
    } catch (e) {
      // Under a heading, its errors, each at its place; or, with no place, what stopped it.
      const { id, message } = e as CompileError
      const [heading, ...lines] = message.split("\n")
      for (const error of id ? lines : [[heading, ...lines].join(" ")]) say(checked.errors, error)
      return checked
    }
  }
  if (find) order.resolveWith(async (source, from) => (await find(source, from)) ?? null)
  await order.scan({})
  const results = await compiler.build(files, order.keys)
  for (const file of files) {
    const outcome = results.get(file)
    if (outcome?.ok) syncDts(project.paths(file))
    else for (const error of (outcome?.error || `${file}: the compiler said nothing of it`).split("\t")) say(checked.errors, error)
  }
  for (const warnings of results.warnings?.values() ?? []) for (const w of warnings) say(checked.warnings, w)
  if (checked.errors.length) return checked

  for (const { at, message } of order.unmet(results)) say(checked.misordered, `${resolve(project.root, at)}: ${message}`)
  themes.refresh()
  for (const error of themes.errors()) say(checked.errors, error)
  try {
    checked.outOfDate = await sync.outOfDate()
  } catch (e) {
    say(checked.errors, (e as Error).message)
  }
  return checked
}
