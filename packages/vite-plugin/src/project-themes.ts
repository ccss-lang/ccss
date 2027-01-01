// The project's themes as they stand: the last compile's `themes.json`, with the `themes` option,
// and the module and declaration made of them.

import { resolve } from "node:path"
import type { ViteDevServer } from "vite"
import { valueExportNames } from "./artifacts.js"
import { readIfExists, sha1, writeIfChanged } from "./files.js"
import type { ThemeStart } from "./options.js"
import type { Project } from "./project.js"
import {
  RESOLVED_THEME_VIRTUAL_ID,
  generateThemeDts,
  generateThemeModule,
  themeChunkArtifact,
  type ThemePathConfig,
} from "./theme-module.js"
import type { ThemeSync } from "./theme-sync.js"
import { mainThemeRefs, parseThemeManifest, themeStartErrors, themeStartShape, type ThemeManifestJson } from "./themes.js"

export class ProjectThemes {
  /**
   * The `themes` option's entries of the shape an axis takes. Another is an error
   * ({@link themeStartErrors}), which dev says and goes on, without it.
   */
  readonly start: Record<string, ThemeStart>

  /**
   * Fingerprint of the last themes.json seen, so the type declaration and the
   * virtual module are refreshed only when the set of axes/variants changes — a
   * value-only theme edit leaves the manifest identical and must not reset the
   * runtime singleton or trigger needless invalidation.
   */
  private hash = ""

  constructor(
    private readonly option: Record<string, ThemeStart>,
    private readonly project: Project,
    private readonly sync: ThemeSync,
  ) {
    this.start = Object.fromEntries(Object.entries(option).filter(([axis, start]) => !themeStartShape(axis, start)))
  }

  private get json(): string {
    return resolve(this.project.cacheDir, "themes.json")
  }

  /** The project's axes as last compiled, and which of their sheets go in the page's main CSS. */
  read(): { manifest: ThemeManifestJson; cfg: ThemePathConfig; main: Set<string> } {
    const { srcDir, cacheDir, root } = this.project
    const manifest = parseThemeManifest(readIfExists(this.json))
    const hasClasses = (ref: string): boolean =>
      valueExportNames(readIfExists(this.project.paths(resolve(srcDir, ref)).dts) ?? "").length > 0
    return { manifest, cfg: { srcDir, cacheDir, root }, main: mainThemeRefs(manifest, this.start, hasClasses) }
  }

  /** The source files the last compile's themes are in. */
  files(): Set<string> {
    const { axes, alwaysOn } = parseThemeManifest(readIfExists(this.json))
    const refs = [...Object.values(axes).flatMap((variants) => Object.values(variants)), ...alwaysOn]
    return new Set(refs.map((ref) => resolve(this.project.srcDir, ref)))
  }

  /** What the `themes` option gives wrong or names that the project doesn't have. */
  errors(): string[] {
    return themeStartErrors(this.option, this.read().manifest)
  }

  /**
   * Regenerate the theme type declaration from the current `themes.json` and, when
   * the manifest changed, invalidate the `virtual:ccss-themes` module so consumers
   * re-evaluate with the new axes/variants. No-op when the manifest is byte-stable.
   */
  refresh(server?: ViteDevServer): void {
    const raw = readIfExists(this.json)
    this.sync.noteSources(raw)
    const h = sha1(raw ?? "")
    if (h === this.hash) return
    this.hash = h
    const dts = generateThemeDts(parseThemeManifest(raw))
    // The one path for dev and build: the one an app references.
    writeIfChanged(resolve(this.project.typesDir, "ccss-themes.d.ts"), dts)
    // And a copy in this mode's own cache folder (`dev/` in dev).
    writeIfChanged(resolve(this.project.cacheDir, "ccss-themes.d.ts"), dts)
    if (server) this.invalidate(server)
  }

  /** Drop the server's cached copy of the module. */
  invalidate(server: ViteDevServer): void {
    const mod = server.moduleGraph.getModuleById(RESOLVED_THEME_VIRTUAL_ID)
    if (mod) server.moduleGraph.invalidateModule(mod)
  }

  /**
   * The `virtual:ccss-themes` module: every manifest source ref mapped to its compiled CSS. From
   * themes.json as it is now, since a build can have rewritten it.
   */
  moduleCode(): string {
    const { manifest, cfg, main } = this.read()
    // Each variant's compiled CSS, which the module's `inlineCss` gives a server to inline.
    const inlineCssByRef: Record<string, string> = {}
    const refs = new Set<string>(manifest.alwaysOn)
    for (const variants of Object.values(manifest.axes)) for (const ref of Object.values(variants)) refs.add(ref)
    for (const ref of refs) {
      const css = readIfExists(themeChunkArtifact(ref, cfg))
      if (css) inlineCssByRef[ref] = css
    }
    return generateThemeModule(manifest, cfg, this.project.dev, inlineCssByRef, main, this.start)
  }
}
