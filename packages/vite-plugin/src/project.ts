// The project the plugin serves: its folders, its `ccss.json`, and how Vite runs it.

import { existsSync, readFileSync } from "node:fs"
import { basename, dirname, relative, resolve } from "node:path"
import type { ResolvedConfig, ViteDevServer } from "vite"
import { artifactPaths, type ArtifactPaths } from "./artifacts.js"
import { realPath, walkCcssFiles } from "./files.js"
import type { CCSSOptions } from "./options.js"

export class Project {
  readonly debug: boolean
  private readonly srcDirOption: string
  private readonly extraSrcDirsOption: string[]
  private readonly cacheDirOption: string

  // The working folder's until Vite resolves the project's root ({@link configure}).
  root = process.cwd()
  srcDir: string
  extraSrcDirs: string[]
  cacheDir: string
  /**
   * Stable mirror for generated `*.ccss.d.ts` (declarations are mode-independent,
   * so this is NOT under the dev/ subdir). Consumers add it to tsconfig `rootDirs`.
   */
  typesDir: string

  dev = false
  /** `ccss.json`'s resolution ({@link readResolution}) is `"global"`. */
  global = true
  config: ResolvedConfig | undefined
  server: ViteDevServer | undefined

  /**
   * The files a production build compiled together in `buildStart` (short names, the shared
   * sheet), by their real paths. Any other `.ccss` that's loaded is compiled alone.
   */
  wholeTree = new Set<string>()

  constructor(options: CCSSOptions) {
    this.debug = options.debug ?? false
    this.srcDirOption = options.srcDir ?? "src"
    this.extraSrcDirsOption = options.extraSrcDirs ?? []
    this.cacheDirOption = options.cacheDir ?? "node_modules/.cache/vite-plugin-ccss"
    this.srcDir = resolve(this.root, this.srcDirOption)
    this.extraSrcDirs = this.extraSrcDirsOption.map((d) => resolve(this.root, d))
    this.cacheDir = resolve(this.root, this.cacheDirOption)
    this.typesDir = resolve(this.cacheDir, "types")
  }

  /** Take the config Vite resolved. Throws where `ccss.json` can't be read. */
  configure(config: ResolvedConfig): void {
    this.config = config
    this.dev = config.command === "serve"
    this.root = config.root
    this.srcDir = resolve(this.root, this.srcDirOption)
    // By their real paths, as Vite names the modules in them (a linked workspace package), so
    // the whole-tree compile writes their artifacts where `load` looks.
    this.extraSrcDirs = this.extraSrcDirsOption.map((d) => realPath(resolve(this.root, d)))
    this.global = this.readResolution() === "global"
    // Dev and prod artifacts use separate cache subdirectories so switching
    // between `vite serve` and `vite build` never loads stale artifacts.
    const baseDir = resolve(this.root, this.cacheDirOption)
    this.cacheDir = this.dev ? resolve(baseDir, "dev") : baseDir
    // Declarations are mode-independent — one stable mirror shared by dev + build.
    this.typesDir = resolve(baseDir, "types")
    this.allow(this.cacheDir)
  }

  /**
   * Let the dev server serve files in `folder`. Pushed to the already-resolved allow list so
   * Vite's default entries (workspace root, project root) are preserved. Returning server.fs.allow
   * from config() would clobber those defaults because Vite uses
   *   `server.fs?.allow ?? [searchForWorkspaceRoot(root)]`
   * which skips the default when the plugin has already set the key.
   */
  allow(folder: string): void {
    this.config?.server.fs.allow.push(folder)
  }

  /** Every `.ccss` file of the project. */
  files(): string[] {
    return [...new Set([this.srcDir, ...this.extraSrcDirs].flatMap((d) => walkCcssFiles(d)))]
  }

  /** Where the compiler writes what it makes of `ccssFile`, and where its declaration goes. */
  paths(ccssFile: string): ArtifactPaths {
    const p = artifactPaths(ccssFile, this.cacheDir, this.root)
    // Relocate the declaration out of the source tree into the stable mirror,
    // keyed relative to srcDir so a `rootDirs: [srcDir, typesDir]` overlay resolves
    // it. Files outside srcDir (rare) bucket by stem and aren't overlay-resolvable.
    const stem = basename(ccssFile, ".ccss")
    const relFromSrc = relative(this.srcDir, dirname(ccssFile))
    const subDir = relFromSrc.startsWith("..") ? stem : relFromSrc
    p.dtsDest = resolve(this.typesDir, subDir, `${stem}.ccss.d.ts`)
    return p
  }

  /**
   * Locate the project's `ccss.json`: {@link srcDir}'s first, then the project root's, so the
   * nearest above the sheets, as the language server and `ccss --theme-sync` look. Returns `null`
   * when none exists: the resolution is then global, and theming-by-`@inject`, which is opt-in,
   * makes every sync a no-op rather than an error.
   */
  configPath(): string | null {
    const atSrc = resolve(this.srcDir, "ccss.json")
    if (existsSync(atSrc)) return atSrc
    const atRoot = resolve(this.root, "ccss.json")
    if (existsSync(atRoot)) return atRoot
    return null
  }

  /**
   * How a file's `@compose` names reach other files' classes: the `resolution` of the project's
   * `ccss.json` ({@link configPath}), read alone. `"global"`, the default, where it has none
   * or there's no `ccss.json`: every `.ccss` file under {@link srcDir} shares one namespace, a
   * file composes any file's class with no `@import`, and a class name is unique across them.
   * `"scoped"`: a file composes only its own classes and those of the files it `@import`s,
   * directly or through them.
   */
  private readResolution(): "global" | "scoped" {
    const path = this.configPath()
    if (!path) return "global"
    let config: unknown
    try {
      config = JSON.parse(readFileSync(path, "utf-8"))
    } catch (e) {
      throw new Error(`${path}: ${(e as Error).message}`)
    }
    const resolution = (config as { resolution?: unknown } | null)?.resolution ?? "global"
    if (resolution !== "global" && resolution !== "scoped") {
      throw new Error(`${path}: 'resolution' must be "global" or "scoped"`)
    }
    return resolution
  }

  /**
   * What the project's `ccss.json` ({@link configPath}) has for `key`, as written; none where it
   * has nothing. The compiler reads and checks it; the plugin keys its cache on it.
   */
  readSetting(key: "prefix" | "inline"): unknown {
    const path = this.configPath()
    if (!path) return undefined
    try {
      return (JSON.parse(readFileSync(path, "utf-8")) as Record<string, unknown> | null)?.[key]
    } catch {
      // readResolution has said why.
      return undefined
    }
  }
}
