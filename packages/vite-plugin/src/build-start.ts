// The `buildStart` hook: every `.ccss` file compiled before any is loaded.
//
// If any file's source hash has changed, or its artifacts are missing, the whole tree is compiled,
// in a single process; else nothing is.

import { existsSync } from "node:fs"
import { resolve } from "node:path"
import type { Rolldown } from "vite"
import { cleanStaleMirrorDts, syncDts } from "./artifacts.js"
import { artifactHashes } from "./cache.js"
import { compileError, type CompileError } from "./diagnostics.js"
import { readIfExists, realPath, sha1, writeIfChanged } from "./files.js"
import type { Parts } from "./parts.js"

/** What it uses of the hook's `this`. The `ccss-types` command, which has no Vite, has no resolver. */
export interface BuildContext extends Partial<Pick<Rolldown.PluginContext, "resolve" | "environment">> {
  error(e: string | CompileError): never
  warn(message: string): void
}

export async function buildStart(parts: Parts, context: BuildContext): Promise<void> {
  const { project, messages, cache, compiler, sync, themes, tailwind, order } = parts
  compiler.check()
  await order.scan(context)
  cache.read()

  // Populate @<axis>[<variant>] blocks from the @inject registry before the
  // tree is walked/compiled, so synced theme files are seen as stale here and
  // compile with their up-to-date variables.
  await sync.run()

  const files = project.files()
  project.wholeTree = new Set(files.map(realPath))
  cleanStaleMirrorDts(project.typesDir, project.srcDir)

  if (files.length === 0) {
    console.warn(`[ccss] buildStart: no .ccss files found under ${project.srcDir}`)
    return
  }

  messages.log(`buildStart: pre-compiling ${files.length} files`)
  const t0 = performance.now()

  if (tailwind.sheets) {
    try {
      await tailwind.generate(files)
    } catch (e) {
      if (!project.dev) context.error(e as CompileError)
      console.warn(`[ccss] ${(e as CompileError).message}`)
      // Every module imports it, whatever comes of the entry.
      if (!existsSync(tailwind.sheets.page)) writeIfChanged(tailwind.sheets.page, "\n")
    }
    tailwind.pageServed()
    cache.read()
    messages.log(`buildStart: Tailwind's sheets made in ${(performance.now() - t0).toFixed(0)}ms`)
    if (project.dev) tailwind.writeNamesSoon()
  }

  const { sourceHashes, anyStale } = readSources(parts, files)
  messages.log(`buildStart: ${anyStale ? `rebuilding all ${files.length}` : "fully cached"}`)
  if (anyStale) {
    await buildAll(parts, context, files, sourceHashes)
  } else {
    // Every file cached: its warnings, as its last compile gave them.
    for (const file of files) messages.sayWarnings(file, cache.entries[file]?.warnings ?? [], (w) => context.warn(w))
  }

  if (!project.dev) messages.sayLeftOut(files, cache.entries)

  // For every file, compiled or cached: a mirror that was deleted is filled again from a warm
  // cache. One that's up to date isn't written.
  for (const file of files) syncDts(project.paths(file))

  cache.write()
  // A build writes the project-wide themes.json. When everything is cached there's none, so it's
  // emitted directly. Then derive the typed declaration. No server yet, so no virtual-module
  // invalidation.
  if (!anyStale) await compiler.emitThemeManifest()
  themes.refresh()
  for (const error of themes.errors()) {
    if (!project.dev) context.error(error)
    console.warn(`[ccss] ${error}`)
  }
  messages.log(`buildStart: done in ${(performance.now() - t0).toFixed(0)}ms (${files.length} files)`)
}

/**
 * The source hash of each of `files`, and whether anything is stale (a source changed, or artifacts
 * are missing). Because resolution is whole-program (cross-file @compose / identity), any
 * stale file can change another file's output, so the WHOLE tree is rebuilt
 * rather than just the stale subset — but skipped entirely on a fully warm cache.
 */
function readSources({ project, cache, compiler }: Parts, files: string[]): { sourceHashes: Map<string, string>; anyStale: boolean } {
  const sourceHashes = new Map<string, string>()
  let anyStale = false
  for (const file of files) {
    const p = project.paths(file)
    const sourceHash = sha1(readIfExists(file) ?? "")
    sourceHashes.set(file, sourceHash)
    if (!(cache.entries[file]?.sourceHash === sourceHash && existsSync(p.ts) && existsSync(p.utilities))) anyStale = true
    // A production build's output is the whole tree's: the shared sheets and each file's own.
    if (!project.dev && !existsSync(p.sheets)) anyStale = true
  }
  const whole = compiler.whole()
  if (whole && !existsSync(resolve(whole.sheetOut, "ccss.layers.css"))) anyStale = true
  return { sourceHashes, anyStale }
}

/** Compile `files` and note each in the cache. A failure is an error in production; dev says it and goes on. */
async function buildAll(parts: Parts, context: BuildContext, files: string[], sourceHashes: Map<string, string>): Promise<void> {
  const { project, messages, cache, compiler, order } = parts
  const warn = (w: string) => context.warn(w)
  const results = await compiler.build(files, order.keys)
  // Dev's failures, by payload: a project-wide one (an import cycle, a class defined in two
  // files) is every job's, and is said once.
  const failed = new Map<string, string[]>()
  for (const file of files) {
    const outcome = results.get(file)
    if (!outcome || outcome.ok === false) {
      const payload = outcome && outcome.ok === false ? outcome.error : ""
      if (project.dev) {
        failed.set(payload, [...(failed.get(payload) ?? []), file])
      } else {
        // Production builds must fail hard so broken CSS never ships.
        const heading = `[ccss] failed to pre-compile ${file}`
        context.error(payload ? compileError(heading, payload) : heading)
      }
      continue
    }
    const warnings = results.warnings?.get(file) ?? []
    cache.entries[file] = {
      sourceHash: sourceHashes.get(file)!,
      ...artifactHashes(project.paths(file)),
      warnings: warnings.length ? warnings : undefined,
      leftOut: results.leftOut?.get(file),
    }
    messages.sayWarnings(file, warnings, warn)
  }
  messages.sayUnbuilt(results, files, warn)
  order.sayUnmet(results, warn)
  for (const [payload, files] of failed) {
    const heading = `[ccss] failed to pre-compile ${files.length === 1 ? files[0] : `${files.length} files`}`
    console.warn(payload ? compileError(heading, payload).message : heading)
  }
}
