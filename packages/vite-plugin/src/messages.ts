// What the plugin says in the terminal, through Vite's logger where there is one.

import type { CacheEntries } from "./cache.js"
import type { BatchResult } from "./compile.js"
import type { Project } from "./project.js"

/** The hook's `this.warn`. */
type Warn = (message: string) => void

export class Messages {
  /** The warnings last said for each file, so a build of the whole tree says only those that changed. */
  private readonly warned = new Map<string, string>()

  constructor(private readonly project: Project) {}

  /** Say `msg` with the `debug` option on. */
  log(msg: string): void {
    if (this.project.debug) console.log(`[ccss] ${msg}`)
  }

  /**
   * Say `file`'s warnings, unless they're the ones last said for it (a set that's become empty is
   * noted, and says nothing). In a build through `warn` (the hook's `this.warn`), in dev through
   * Vite's logger.
   */
  sayWarnings(file: string, warnings: string[], warn?: Warn): void {
    const said = warnings.join("\n")
    if ((this.warned.get(file) ?? "") === said) return
    this.warned.set(file, said)
    const logger = this.project.config?.logger
    for (const w of warnings) {
      if (!this.project.dev && warn) warn(w)
      else if (logger) logger.warn(`[ccss] warning: ${w}`, { timestamp: true })
      else console.warn(`[ccss] warning: ${w}`)
    }
  }

  /**
   * The warnings a build says of a file it didn't build, such as `ccss.json` when a pinned
   * reference sheet's package is at another version: each file's said as {@link sayWarnings} says
   * a built file's, once until they change.
   */
  sayUnbuilt(results: BatchResult, built: string[], warn?: Warn): void {
    const jobs = new Set(built)
    for (const [file, warnings] of results.warnings ?? []) if (!jobs.has(file)) this.sayWarnings(file, warnings, warn)
  }

  /** Say what a theme sync kept and removed: a line each, as the compiler words it. */
  saySync(lines: string[]): void {
    const logger = this.project.config?.logger
    for (const line of lines) {
      const said = `[ccss] theme sync: ${line}`
      if (logger) logger.info(said, { timestamp: true })
      else console.info(said)
    }
  }

  /** Say what composing left out over the whole tree, where it left anything. */
  sayLeftOut(files: string[], entries: CacheEntries): void {
    let declarations = 0
    let bytes = 0
    for (const file of files) {
      declarations += entries[file]?.leftOut?.declarations ?? 0
      bytes += entries[file]?.leftOut?.bytes ?? 0
    }
    if (declarations === 0) return
    const size = bytes < 1000 ? `${bytes} B` : `${(bytes / 1000).toFixed(1)} kB`
    const what = declarations === 1 ? "1 overridden declaration" : `${declarations} overridden declarations`
    // The `ccss-types` command has no Vite, so no logger.
    this.project.config?.logger?.info(`[ccss] composing left out ${what} (${size})`)
  }
}
