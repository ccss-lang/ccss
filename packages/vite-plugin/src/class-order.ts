// The order of the classes the app puts together on one element: read from its code for each
// build, and, in dev, the pairs the pages show that the code didn't.

import { createIdResolver, type Rolldown, type ViteDevServer } from "vite"
import type { Cache } from "./cache.js"
import { useKey, type BatchResult } from "./compile.js"
import type { Compiler } from "./compiler.js"
import type { Messages } from "./messages.js"
import { MET_EVENT, askUnordered } from "./met.js"
import type { Project } from "./project.js"
import { ClassUses, type Use } from "./uses.js"

export type ResolveImport = (source: string, from: string) => Promise<string | null>

export class ClassOrder {
  /** The app's sources, read for the classes they put together on one element; none in scoped mode. */
  private classUses: ClassUses | null = null
  /** The pairs they do, as last read. */
  private uses: Use[] = []
  /** A source added or removed since says something of classes. */
  private moved = false
  /** The build context's resolver, until there's a dev server's. */
  private resolveImport: ResolveImport | undefined

  /** The class lists the dev server's pages have sent (see `MET_CLIENT`). */
  private readonly met = new Set<string>()
  private asking: ReturnType<typeof setTimeout> | undefined

  constructor(
    private readonly project: Project,
    private readonly compiler: Compiler,
    private readonly cache: Cache,
    private readonly messages: Messages,
  ) {}

  configure(): void {
    const { global, root, srcDir, extraSrcDirs } = this.project
    this.classUses = global
      ? new ClassUses(root, [srcDir, ...extraSrcDirs], async (source, from) => {
          const { server } = this.project
          const found = server ? (await server.pluginContainer.resolveId(source, from))?.id : await this.resolveImport?.(source, from)
          return found ?? null
        })
      : null
  }

  /** Whether the app's classes are read: not in scoped mode. */
  get isRead(): boolean {
    return this.classUses !== null
  }

  /** The pairs, as the compiler takes them. */
  get keys(): string[] {
    return this.uses.map(useKey)
  }

  /** Find imports with `find`, for the `ccss-check` command: it has no hook's context to do it. */
  resolveWith(find: ResolveImport): void {
    this.resolveImport = find
  }

  /** Read the app's sources whole, for a build that starts. `context` is the hook's, which may have no resolver. */
  async scan(context: Partial<Pick<Rolldown.PluginContext, "resolve" | "environment">>): Promise<void> {
    if (!this.classUses) return
    this.useResolver(context)
    const t = performance.now()
    this.classUses.scan()
    this.messages.log(`uses: sources read in ${(performance.now() - t).toFixed(0)}ms`)
    await this.read()
  }

  private useResolver(context: Partial<Pick<Rolldown.PluginContext, "resolve" | "environment">>): void {
    if (typeof context.resolve !== "function") return
    const own: ResolveImport = async (source, from) => (await context.resolve!(source, from, { skipSelf: true }))?.id ?? null
    this.resolveImport = own
    // An import can be one file in the page and another on the server (`browser` in a package's
    // `exports`). A server build reads the page's: what it renders carries the names in the
    // page's CSS, and which classes meet decides those.
    const { environment } = context
    const { config } = this.project
    if (config && environment?.config.consumer === "server") {
      const inPage = config.createResolver()
      const here = createIdResolver(config)
      this.resolveImport = async (source, from) => {
        const file = await inPage(source, from)
        return file === (await here(environment, source, from)) ? own(source, from) : (file ?? null)
      }
    }
  }

  /**
   * Read again which classes meet, for the next build to order. Whether they're not those of the last:
   * they're part of the cache's fingerprint, since every file's layers can depend on them.
   */
  private async read(): Promise<boolean> {
    if (!this.classUses) return false
    const t0 = performance.now()
    const was = this.keys.join("\n")
    this.moved = false
    this.uses = await this.classUses.uses()
    const now = this.keys.join("\n")
    this.cache.noteUses(now)
    this.messages.log(`uses: ${this.uses.length} pairs of classes in ${(performance.now() - t0).toFixed(0)}ms`)
    return now !== was
  }

  /** Whether `file`, as saved, puts classes together in a way none did. */
  async changedBy(file: string, read: () => string | Promise<string>): Promise<boolean> {
    if (!this.classUses?.reads(file)) return false
    return (this.classUses.note(file, await read()) || this.moved) && (await this.read())
  }

  /** Note that `file` was added or removed: its pairs, if it has any, are read with the next save. */
  noteMoved(file: string): void {
    if (this.classUses?.reads(file) && this.classUses.moved(file)) this.moved = true
  }

  /** The pairs of classes the build couldn't put in the order the app has them in: where, and why. */
  unmet(results: BatchResult): { at: string; message: string }[] {
    return (results.unmet ?? []).map((key) => {
      const [over, under] = key.split("\t")
      const at = this.uses.find((u) => useKey(u) === key)!.at
      const other = this.uses.find((u) => u.over === under && u.under === over)?.at
      const why = other
        ? `${other} puts them the other way round. Put them in the same order in both places, or, in one of them, use a class that composes the two`
        : `${under} is over it elsewhere, by a @compose or another use`
      return { at, message: `${over} can't win over ${under} here: ${why}` }
    })
  }

  /** Say them. */
  sayUnmet(results: BatchResult, warn?: (message: string) => void): void {
    this.messages.sayWarnings("uses", this.unmet(results).map(({ at, message }) => `${at}: ${message}`), warn)
  }

  /** Take the class lists `server`'s pages send. */
  listen(server: ViteDevServer): void {
    if (!this.classUses) return
    server.ws.on(MET_EVENT, (lists: unknown) => {
      if (!Array.isArray(lists)) return
      for (const list of lists) if (typeof list === "string") this.met.add(list.trim().split(/\s+/).join(" "))
      this.sayUnorderedSoon()
    })
  }

  /**
   * Say which of the pages' classes nothing orders, once a second passes with no new list or save:
   * each pair once a session.
   */
  sayUnorderedSoon(): void {
    clearTimeout(this.asking)
    if (this.met.size === 0) return
    this.asking = setTimeout(() => void this.sayUnordered(), 1000)
    this.asking.unref()
  }

  private async sayUnordered(): Promise<void> {
    const { srcDir, extraSrcDirs } = this.project
    const args = [...this.compiler.layerArgs, ...[srcDir, ...extraSrcDirs].flatMap((d) => ["--src-dir", d])]
    try {
      for (const { later, earlier, prop, list } of await askUnordered(this.compiler.binary, args, this.keys, this.met)) {
        const other = this.uses.find((u) => u.over === earlier && u.under === later)?.at
        const why = other
          ? `${other} puts ${earlier} over ${later}, and that order holds for every element`
          : `ccss found no place in your code that puts ${later} over ${earlier}, so nothing orders them, and a ` +
            `production build may draw the element differently. It reads a class passed to a resolver or in ` +
            `a component's class prop, or joined with the other in one list`
        this.messages.sayWarnings(`met ${later} ${earlier}`, [
          `an element has ${later}' class after ${earlier}', and both set ${prop}, but ${why}. Its classes: ${list}`,
        ])
      }
    } catch (e) {
      this.messages.log(`the page's class lists weren't checked: ${e instanceof Error ? e.message : String(e)}`)
    }
  }

  dispose(): void {
    clearTimeout(this.asking)
  }
}
