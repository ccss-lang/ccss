// The `handleHotUpdate` hook: what a save compiles in dev, and what it sends the browser.
//
// A full reload re-executes the entire app, so it's kept for changes that add/remove a *value*
// export (the binding graph changed). Editing an existing class's variants/values keeps the export
// names stable and is handled by granular HMR + React Fast Refresh — no reload.

import { existsSync } from "node:fs"
import type { HmrContext, ModuleNode, ViteDevServer } from "vite"
import { syncDts, toViteImportPath } from "./artifacts.js"
import { artifactHashes, diffArtifacts } from "./cache.js"
import type { BatchResult } from "./compile.js"
import { compileError, type CompileError } from "./diagnostics.js"
import { readIfExists, sha1, walkCcssFiles } from "./files.js"
import type { Parts } from "./parts.js"

/** What a hot update's build made. */
interface Built {
  results: BatchResult
  /** The source hash of each file its theme sync rewrote. */
  synced: Map<string, string>
}

/** What a save changed, for the browser. */
interface Changes {
  /** The modules whose artifacts changed. */
  modules: ModuleNode[]
  /** The theme sheets that did: each one's URL, and its CSS now. */
  themeSheets: { key: string; css: string }[]
  /** A file's value exports changed. */
  mustReload: boolean
}

/**
 * Build again for a save of `file`, and resolve to the modules it changed; undefined where it's
 * Vite's to handle.
 *
 * It runs before other plugins' hooks: Tailwind's reloads the page for a file with no module, as a
 * theme's is, unless this has answered for it. Vue's then answers for a `.vue` file with that file's
 * modules alone, so the stylesheets such a save changes are sent from here, not returned.
 */
export async function hotUpdate(parts: Parts, { file, server, read, modules }: HmrContext): Promise<ModuleNode[] | undefined> {
  const { project, messages, cache, sync, themes, tailwind, order } = parts
  // Tailwind's entry, or a file it imports, can change any composed utility: every file is
  // built again, and what else the app does with the entry goes on (`modules`).
  const isEntry = tailwind.isFrom(file)
  if (file.startsWith(project.cacheDir)) return undefined
  // So can a source that puts classes together in a way none did: the same, if it does.
  const isUse = !isEntry && (await order.changedBy(file, read))
  if (!file.endsWith(".ccss") && !isEntry && !isUse) return undefined

  messages.log(`handleHotUpdate: ${file}`)

  const syncConfig = await sync.beforeUpdate(file)
  // From read(), to get the saved content: it avoids a race with editor saves.
  const source = await read()
  const sourceHash = sha1(source)
  if (cache.entries[file]?.sourceHash === sourceHash) {
    messages.log(`handleHotUpdate: content unchanged, skipping`)
    return []
  }

  const t0 = performance.now()
  // Whole-program rebuild: re-resolve and re-emit the entire tree so cross-file
  // effects (contextual @compose, cross-file identity resolution) propagate.
  // A file whose output is the same is answered SKIP and gets no HMR; the others are compared with
  // the manifest for what changed in them.
  const files = walkCcssFiles(project.srcDir)
  if (isEntry) tailwind.sheets?.generator.refresh()
  try {
    await tailwind.generate(files, isEntry || isUse ? undefined : { file, source })
  } catch (e) {
    server.ws.send({ type: "error", err: e as CompileError })
    return isEntry || isUse ? modules : []
  }
  if (isEntry) tailwind.writeNamesSoon()

  const built = await build(parts, files, syncConfig)
  messages.log(`handleHotUpdate: rebuilt ${files.length} files in ${(performance.now() - t0).toFixed(0)}ms`)

  // The edited file's own failure is the primary error to surface; if it was
  // deleted since, there's nothing to show (its unlink event cleans up).
  const edited = built.results.get(file)
  if (edited?.ok === false) {
    if (existsSync(file)) server.ws.send({ type: "error", err: compileError(`ccss compile error in ${file}`, edited.error) })
    return []
  }

  // If the build changed themes.json, write the typed declaration again and invalidate the
  // virtual module.
  themes.refresh(server)

  const changes = takeChanges(parts, server, files, { file, sourceHash }, built)
  if (changes.themeSheets.length > 0) sendThemeSheets(parts, server, changes.themeSheets)
  sayAll(parts, files, built.results)
  cache.write()

  if (changes.mustReload) {
    // A value export was added or removed: importers' bindings changed, and only a full reload
    // binds them again.
    server.ws.send({ type: "full-reload" })
    return []
  }
  const changed = [...changes.modules, ...tailwind.stalePage(server)]
  if (isUse) {
    await Promise.all(changed.map((m) => server.reloadModule(m)))
    return undefined
  }
  return isEntry ? [...modules, ...changed] : changed
}

/**
 * Build `files`, syncing themes by `syncConfig` if given. The source hash of each file the sync
 * rewrote is of the text the build compiled (not re-read: the author may have edited it
 * since), and is noted in the cache too, so the file's own event finds it built.
 */
async function build(
  { cache, compiler, messages, sync, order }: Parts,
  files: string[],
  syncConfig: string | undefined,
): Promise<Built> {
  const run = async () => {
    const results = await compiler.build(files, order.keys, syncConfig)
    const synced = new Map<string, string>()
    for (const [f, text] of results.synced ?? []) {
      const h = sha1(text)
      synced.set(f, h)
      sync.sources.add(f)
      if (cache.entries[f]) cache.entries[f] = { ...cache.entries[f], sourceHash: h }
    }
    messages.saySync(results.syncSaid ?? [])
    if (results.syncErrors?.length) console.warn(`[ccss] theme sync failed:\n${results.syncErrors.join("\n")}`)
    return { results, synced }
  }
  return syncConfig ? sync.whileBuilding(run) : run()
}

/**
 * Diff every file with the cache, and note it there; collect the modules whose artifacts actually
 * changed. A full reload is required iff any file's *value export* set changed (binding-graph
 * shift); otherwise each change takes the cheapest granular path:
 *   tsChanged  → the .ccss JS module (class strings / variant types changed)
 *   cssChanged → the .utilities.css module (clean CSS hot-swap)
 * The JS module is never returned for a CSS-only edit: doing so pulls a value
 * change onto the JS HMR graph, where a side-effect `.ccss` import with no
 * Fast-Refresh boundary makes Vite escalate to a full page reload.
 */
function takeChanges(
  { project, cache, themes }: Parts,
  server: ViteDevServer,
  files: string[],
  edited: { file: string; sourceHash: string },
  { results, synced }: Built,
): Changes {
  const changes: Changes = { modules: [], themeSheets: [], mustReload: false }
  const change = (module: ModuleNode) => {
    server.moduleGraph.invalidateModule(module)
    changes.modules.push(module)
  }
  const themeFiles = themes.files()
  for (const f of synced.keys()) themeFiles.add(f)

  for (const f of files) {
    const outcome = results.get(f)
    if (!outcome) continue
    if (outcome.ok === false) {
      if (f !== edited.file) sayFailed(server, f, outcome.error)
      continue
    }
    const sourceHash = f === edited.file ? edited.sourceHash : (synced.get(f) ?? sha1(readIfExists(f) ?? ""))
    if (!outcome.changed) {
      // SKIP: output identical, nothing rewritten — leave its module untouched.
      // Keep the edited file's manifest source-hash current so the next save's
      // short-circuit still works; other unchanged files need no manifest update.
      if (f === edited.file && cache.entries[f]) cache.entries[f] = { ...cache.entries[f], sourceHash }
      continue
    }
    const p = project.paths(f)
    const { result, entry } = diffArtifacts(sourceHash, cache.entries[f], artifactHashes(p))
    cache.entries[f] = entry
    syncDts(p)
    if (result.exportNamesChanged) changes.mustReload = true
    if (result.tsChanged) {
      const module = server.moduleGraph.getModuleById(f)
      if (module) change(module)
    }
    if (!result.cssChanged || !existsSync(p.utilities)) continue
    const cssModules = server.moduleGraph.getModulesByFile(p.utilities) ?? []
    if (!themeFiles.has(f)) {
      for (const module of cssModules) change(module)
      continue
    }
    // A theme's sheet: hand the client the fresh CSS to swap in place (keyed by
    // the same chunk URL the generated module owns its <style> under), rather than return its
    // module — Vite's HMR for the runtime's dynamically-imported theme chunks is unreliable.
    changes.themeSheets.push({ key: toViteImportPath(p.utilities, project.root), css: readIfExists(p.utilities) ?? "" })
    // Also drop Vite's cached transform for the chunk AND its `?inline`
    // variant (same file, different module ids) so a page reload / fresh
    // navigation re-reads the new CSS. Without this Vite serves the stale
    // transform until a server restart.
    for (const module of cssModules) server.moduleGraph.invalidateModule(module)
  }
  return changes
}

/** Show the error of `file`, which isn't the one saved. */
function sayFailed(server: ViteDevServer, file: string, error: string): void {
  if (existsSync(file)) {
    server.ws.send({ type: "error", err: compileError(`ccss compile error in ${file}`, error) })
  } else {
    // Deleted between the walk that listed it and the build: not an error to
    // show (an error overlay makes the client reload on its first update), one
    // line in the terminal. Its unlink event cleans up.
    console.warn(`[ccss] ${file} was deleted during the rebuild; skipped`)
  }
}

/** Broadcast the fresh CSS of theme sheets, so the client swaps each one's managed <style> in place, with no reload. */
function sendThemeSheets({ themes }: Parts, server: ViteDevServer, chunks: Changes["themeSheets"]): void {
  // `server.hot` is `server.ws`, unless something has set another channel there: then it's sent
  // on both.
  const payload = { type: "custom" as const, event: "ccss:theme-update", data: { chunks } }
  const hot = (server as unknown as { hot?: { send: (p: typeof payload) => void } }).hot
  if (hot) hot.send(payload)
  if (server.ws && server.ws !== (hot as unknown)) server.ws.send(payload)
  // Reload fallback: drop the cached virtual module so a page reload
  // regenerates it with new mtime-versioned chunk URLs (fresh CSS) — otherwise
  // Vite serves the stale cached transform until a server restart.
  themes.invalidate(server)
}

/**
 * Say each file's warnings, when they've changed: a save of one file says nothing of the
 * rest's. A file that failed keeps those last said, for its next build to compare with.
 */
function sayAll({ messages, cache, order }: Parts, files: string[], results: BatchResult): void {
  for (const f of files) {
    if (!results.get(f)?.ok) continue
    const warnings = results.warnings?.get(f) ?? []
    messages.sayWarnings(f, warnings)
    if (cache.entries[f]) cache.entries[f].warnings = warnings.length ? warnings : undefined
  }
  messages.sayUnbuilt(results, files)
  order.sayUnmet(results)
  order.sayUnorderedSoon()
}
