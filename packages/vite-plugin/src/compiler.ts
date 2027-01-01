// The project's compiler: its binary, how it's asked to build, and which way a build is run.

import { execFile } from "node:child_process"
import { resolve } from "node:path"
import { checkBinary, resolveBinary, type Binary } from "./binary.js"
import { compileBatch, compileFile, type BatchJob, type BatchResult, type GlobalConfig, type WholeConfig } from "./compile.js"
import { CompilerDaemon } from "./daemon.js"
import type { Messages } from "./messages.js"
import type { CCSSOptions } from "./options.js"
import type { Project } from "./project.js"

export class Compiler {
  /** The flags for the app's layer (none: the compiler's default, `base`). */
  readonly layerArgs: string[]
  private readonly found: Binary
  /** `checkBinary` has passed: it runs once, at the first buildStart. */
  private checked = false

  private readonly daemonEnabled: boolean
  /**
   * Long-lived incremental compiler for dev (global mode). Lazily spawned; nulled on failure so
   * the next build respawns.
   */
  private daemon: CompilerDaemon | null = null
  /** A daemon failed before its first answer: the compiler can't serve one, and isn't asked again. */
  private daemonUnavailable = false

  /** Throws where there's no binary for this machine. */
  constructor(
    { binary, appLayer, daemon }: CCSSOptions,
    private readonly project: Project,
    private readonly messages: Messages,
  ) {
    this.found = resolveBinary(binary)
    this.layerArgs = appLayer === undefined ? [] : appLayer === false ? ["--no-app-layer"] : ["--app-layer", appLayer]
    this.daemonEnabled = daemon ?? true
  }

  get binary(): string {
    return this.found.path
  }

  /** Refuse a binary that doesn't run, or of another version than the plugin's. */
  check(): void {
    if (!this.checked) checkBinary(this.found)
    this.checked = true
  }

  /**
   * The resolution config handed to every compile, computed from the resolved
   * `srcDir`. `null` in scoped mode; `{ srcDir }` in global mode so the compiler
   * scans the same tree this plugin pre-compiles.
   */
  private global(): GlobalConfig {
    const { global, srcDir, extraSrcDirs, cacheDir } = this.project
    return global ? { srcDir, extraSrcDirs, manifestOut: cacheDir } : null
  }

  /** The shared sheets of a production build; none in dev. */
  whole(): WholeConfig {
    return this.project.dev ? undefined : { sheetOut: resolve(this.project.cacheDir, "sheet") }
  }

  private getDaemon(): CompilerDaemon | null {
    const { dev, global, srcDir, cacheDir } = this.project
    if (!this.daemonEnabled || !dev || !global || this.daemonUnavailable) return null
    this.daemon ??= new CompilerDaemon(this.binary, srcDir, cacheDir, dev, this.layerArgs)
    return this.daemon
  }

  /**
   * Compile `files`, ordering the classes the app puts together as `uses` has them, and first
   * syncing themes by `syncThemes` (a `ccss.json`) if given. The one way buildStart and a hot
   * update build: the daemon when eligible, else a one-shot `--build`.
   */
  async build(files: string[], uses: string[], syncThemes?: string): Promise<BatchResult> {
    const jobs: BatchJob[] = files.map((file) => ({ ccssFile: file, paths: this.project.paths(file) }))
    const daemon = this.getDaemon()
    if (daemon) {
      try {
        return await daemon.build(jobs, syncThemes, uses)
      } catch (e) {
        // The daemon is a pure optimization — on any failure fall back to a
        // one-shot --build and force a respawn next time; one that never answered isn't respawned.
        // Either way the terminal says so: the slower path shouldn't go unnoticed.
        const why = e instanceof Error ? e.message : String(e)
        this.messages.log(`daemon failed, falling back to --build: ${why}`)
        if (!daemon.answered) {
          this.daemonUnavailable = true
          console.warn(`[ccss] ${why} before its first answer: hot updates build with a one-shot --build for this session, which is slower`)
        } else {
          console.warn(`[ccss] ${why}: this build is a one-shot --build, and the next starts the daemon again`)
        }
        this.daemon = null
      }
    }
    return compileBatch(jobs, this.binary, this.project.dev, this.global(), this.whole(), this.layerArgs, syncThemes, uses)
  }

  /** Compile `file` by itself, apart from the project's build. Resolves to its warnings. */
  buildAlone(file: string): Promise<string[]> {
    return compileFile(file, this.binary, this.project.paths(file), this.project.dev, this.global(), this.layerArgs)
  }

  /**
   * Emit the project-wide theme manifest (`themes.json` + `themes.d.ts`) without
   * compiling any file. Spawns the compiler in batch+global mode with empty stdin:
   * it still walks `srcDir`, builds the registry, and writes the manifest.
   *
   * For a `buildStart` with every file cached: a build writes the manifest too, but there
   * nothing is built.
   */
  async emitThemeManifest(): Promise<void> {
    const g = this.global()
    if (!g) return
    const args = ["--batch", "--global", "--src-dir", g.srcDir]
    for (const d of g.extraSrcDirs) args.push("--src-dir", d)
    args.push("--manifest-out", g.manifestOut)
    if (this.project.dev) args.push("--dev")
    const child = execFile(this.binary, args)
    await new Promise<void>((res, rej) => {
      child.on("error", rej)
      child.on("close", () => res())
      child.stdin?.end("")
    })
  }

  /** Stop the daemon, so no process is left behind. */
  dispose(): void {
    this.daemon?.dispose()
    this.daemon = null
  }
}
