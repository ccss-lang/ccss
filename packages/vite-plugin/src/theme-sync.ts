// Theme sync: the project's `@<axis>[<variant>]` blocks kept up to date with its `@inject`s, and
// the plugin's own writes to those files told from an author's edits.

import { resolve } from "node:path"
import { execFileAsync } from "./compile.js"
import type { Compiler } from "./compiler.js"
import type { Messages } from "./messages.js"
import type { Project } from "./project.js"
import { parseThemeManifest } from "./themes.js"

export class ThemeSync {
  /**
   * Absolute paths of the `.ccss` files {@link run} wrote. In scoped mode each one's watcher event
   * takes its path out: that hot update compiles the file again, since its CSS changed, and doesn't
   * sync again, which would change nothing.
   */
  private readonly recentlySynced = new Set<string>()

  /**
   * The theme syncs running or queued, one after another: the last's promise, until it ends. The
   * watcher's event for a sync's write can come while that sync is still running, before its
   * paths are in {@link recentlySynced}. A hot update waits for this before asking, or it would
   * take the write for an author's edit, sync again, and leave the path behind for the file's
   * next edit to skip its sync.
   */
  private syncing: Promise<void> | null = null

  /**
   * The hot updates' builds that sync themes, each until it has noted what it synced (the files'
   * source hashes in the manifest): a theme source's event can be its own write, and waits for them
   * before comparing ({@link sources}).
   */
  private readonly building = new Set<Promise<void>>()

  /**
   * Files theme sync may rewrite: those the theme manifest names (its last whole read) and those a
   * build synced. Kept from the reads of themes.json the plugin already makes, not re-read for
   * each event.
   */
  readonly sources = new Set<string>()

  constructor(
    private readonly project: Project,
    private readonly compiler: Compiler,
    private readonly messages: Messages,
  ) {}

  /** Take the sources `raw`, a read of themes.json, names. */
  noteSources(raw: string | null): void {
    if (!raw) return
    try {
      JSON.parse(raw)
    } catch {
      return // read mid-write: keep what's known
    }
    const { axes, alwaysOn } = parseThemeManifest(raw)
    for (const variants of Object.values(axes)) {
      for (const ref of Object.values(variants)) this.sources.add(resolve(this.project.srcDir, ref))
    }
    for (const ref of alwaysOn) this.sources.add(resolve(this.project.srcDir, ref))
  }

  /**
   * Regenerate every `@<axis>[<variant>]` block under the project's `srcDir` from its
   * `@inject` registry (`ccss --theme-sync`). The compiler preserves
   * filled-in values, adds new variables as `unset`, and drops orphans still `unset`. Paths it
   * rewrote are recorded in {@link recentlySynced} so their own change events
   * don't re-trigger sync. A no-op (or missing config) writes nothing. Syncs run
   * one at a time, in the order asked ({@link syncing}).
   */
  run(): Promise<void> {
    const once = () => this.runOnce()
    // After the one before, however that ended.
    const run = (this.syncing ?? Promise.resolve()).then(once, once)
    this.syncing = run
    const done = () => {
      if (this.syncing === run) this.syncing = null
    }
    run.then(done, done)
    return run
  }

  private async runOnce(): Promise<void> {
    const config = this.project.configPath()
    if (!config) return
    try {
      const { stdout } = await execFileAsync(this.compiler.binary, [
        "--theme-sync",
        "--src-dir",
        this.project.srcDir,
        "--config",
        config,
      ])
      const lines = stdout.split("\n").filter((line) => line && line !== "theme sync: already up to date")
      const wrote = (line: string) => line.startsWith("synced ")
      for (const line of lines.filter(wrote)) this.recentlySynced.add(resolve(line.slice(7).trim()))
      this.messages.saySync(lines.filter((line) => !wrote(line)))
    } catch (e: unknown) {
      const msg = e instanceof Error ? (e as any).stderr?.toString() ?? e.message : String(e)
      console.warn(`[ccss] theme sync failed:\n${msg}`)
    }
  }

  /** The files a sync would rewrite (`ccss --theme-sync --check`). Throws if it can't run. */
  async outOfDate(): Promise<string[]> {
    const config = this.project.configPath()
    if (!config) return []
    try {
      await execFileAsync(this.compiler.binary, ["--theme-sync", "--check", "--src-dir", this.project.srcDir, "--config", config])
      return []
    } catch (e: unknown) {
      const stderr = String((e as { stderr?: unknown }).stderr ?? "")
      const listed = /out of date[^\n]*:\n((?: {2}[^\n]+\n?)+)/.exec(stderr)
      if (!listed) throw new Error(`theme sync: ${stderr.trim().replace(/^error: /, "") || (e as Error).message}`)
      return listed[1].trimEnd().split("\n").map((line) => resolve(line.trim()))
    }
  }

  /**
   * Keep theme blocks current with `@inject` for a hot update of `file`, whose text is read after.
   * Resolves to the config its build syncs themes with: global mode's, when the project has a
   * `ccss.json`.
   *
   * There, where the build syncs themes itself, there's no separate sync and no guard: a theme
   * source's event may be a build's own write, so it waits for the builds in flight to note what
   * they synced, then compares its text with the manifest's, as any file's. The same text was
   * built; another is the author's, and builds.
   *
   * In scoped mode, a source edit may have added or removed an `@inject`, so this syncs, and the
   * rewritten theme files fire their own events. One of those only recompiles its file. A sync
   * still running may be the one that wrote this file: its paths are recorded only when it ends,
   * so wait for it before asking.
   */
  async beforeUpdate(file: string): Promise<string | undefined> {
    const config = this.project.global ? this.project.configPath() : null
    if (config) {
      if (this.building.size > 0 && this.sources.has(file)) await Promise.allSettled([...this.building])
      return config
    }
    if (this.syncing) await this.syncing
    if (!this.recentlySynced.delete(file)) await this.run()
    return undefined
  }

  /** Run `build`, a hot update's build that syncs themes and notes what it synced, as one of {@link building}. */
  async whileBuilding<T>(build: () => Promise<T>): Promise<T> {
    let noted!: () => void
    const noting = new Promise<void>((r) => (noted = r))
    this.building.add(noting)
    try {
      return await build()
    } finally {
      this.building.delete(noting)
      noted()
    }
  }
}
