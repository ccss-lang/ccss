// The project's Tailwind generator, if `ccss.json` names one: when its sheets are made, and where
// they go. `tailwind.ts` makes them.

import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import type { ModuleNode, ViteDevServer } from "vite"
import type { Cache } from "./cache.js"
import { compileError } from "./diagnostics.js"
import { readIfExists, realPath, writeIfChanged } from "./files.js"
import type { Messages } from "./messages.js"
import type { CCSSOptions } from "./options.js"
import type { Project } from "./project.js"
import { TailwindGenerator, generatedFolder } from "./tailwind.js"

/** A generator, and where what it makes goes. */
interface Sheets {
  generator: TailwindGenerator
  layer: string
  reference: string
  page: string
  /** Where the names it has go, for the editor. */
  names: string
}

export class TailwindSheets {
  /** `ccss.json`'s generator; none where it names none. */
  sheets: Sheets | null = null
  /** The page sheet has been written since the browser was last given it. */
  private pageStale = false
  private naming: NodeJS.Timeout | undefined

  constructor(
    private readonly appLayer: CCSSOptions["appLayer"],
    private readonly project: Project,
    private readonly cache: Cache,
    private readonly messages: Messages,
  ) {}

  /** Read the `generators` of the project's `ccss.json`. Nothing of one is loaded here. */
  configure(): void {
    this.sheets = this.readGenerators()
    if (this.sheets) this.project.allow(dirname(this.sheets.page))
  }

  private readGenerators(): Sheets | null {
    const path = this.project.configPath()
    if (!path) return null
    let named: Record<string, { entry?: unknown } | null> | undefined
    try {
      named = JSON.parse(readFileSync(path, "utf-8"))?.generators
    } catch {
      // The project's configure has said why.
    }
    // The compiler says what's wrong with one that's written wrong.
    if (typeof named !== "object" || named === null) return null
    const unknown = Object.keys(named).find((name) => name !== "tailwind")
    if (unknown !== undefined) throw new Error(`${path}: there's no generator '${unknown}': the plugin has 'tailwind'`)
    const entry = named.tailwind?.entry
    if (typeof entry !== "string") return null
    const folder = generatedFolder(realPath(dirname(path)))
    // In the app's layer, under every ccss rule and under what the app puts in that layer itself.
    const layer = this.appLayer === false ? "tailwind" : `${this.appLayer ?? "base"}.tailwind`
    return {
      generator: new TailwindGenerator(resolve(dirname(path), entry), layer),
      layer,
      reference: resolve(folder, "tailwind.css"),
      page: resolve(folder, "tailwind.page.css"),
      names: resolve(folder, "tailwind.names.json"),
    }
  }

  /** Whether `file` is Tailwind's entry, or one it imports. */
  isFrom(file: string): boolean {
    return this.sheets?.generator.isFrom(file) ?? false
  }

  /**
   * Write the generator's sheets for what `files` (and `saved`, with its new text) ask for, before
   * they're compiled: the compiler reads the reference. Its text is part of the cache's fingerprint,
   * since what a file compiles to depends on it. Throws the `CompileError` of an entry
   * Tailwind can't compile.
   */
  async generate(files: string[], saved?: { file: string; source: string }): Promise<void> {
    if (!this.sheets) return
    const { generator, reference, page } = this.sheets
    generator.note(files, saved)
    const sheets = await generator
      .sheets()
      .catch((e: Error) => {
        // Sent again once it compiles: an update is what takes the error off the page.
        this.pageStale = true
        throw compileError("Tailwind couldn't compile the generator's entry", e.message)
      })
      // One it imports may be what's to mend.
      .finally(() => this.project.server?.watcher.add(generator.imports()))
    writeIfChanged(reference, sheets.reference)
    if (writeIfChanged(page, sheets.page)) this.pageStale = true
    this.cache.noteReferences(sheets.reference)
  }

  /** Take the page sheet as the browser's: at a build's start, no page has been served. */
  pageServed(): void {
    this.pageStale = false
  }

  /** The page sheet's modules, for a hot update, when it has changed since the last. */
  stalePage(server: ViteDevServer): ModuleNode[] {
    if (!this.sheets || !this.pageStale) return []
    this.pageStale = false
    const modules = [...(server.moduleGraph.getModulesByFile(this.sheets.page) ?? [])]
    for (const module of modules) server.moduleGraph.invalidateModule(module)
    return modules
  }

  /**
   * Write the names the editor completes, if they're not those the entry has. An app builds without them,
   * so what stops this is only logged.
   */
  async writeNames(): Promise<void> {
    if (!this.sheets) return
    const { generator, names } = this.sheets
    const t0 = performance.now()
    try {
      const text = await generator.names(readIfExists(names))
      if (text !== null) writeIfChanged(names, text)
      this.messages.log(`names: ${text === null ? "none to write" : "written"} in ${(performance.now() - t0).toFixed(0)}ms`)
    } catch (e) {
      this.messages.log(`names: ${(e as Error).message}`)
    }
  }

  /** {@link writeNames}, a second after the last call: it holds up a save that comes meanwhile. */
  writeNamesSoon(): void {
    clearTimeout(this.naming)
    this.naming = setTimeout(() => void this.writeNames(), 1000).unref()
  }

  dispose(): void {
    clearTimeout(this.naming)
  }
}
