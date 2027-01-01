// The `resolveId` and `load` hooks: what a `.ccss` import, and the plugin's own virtual modules, are.

import { existsSync, readFileSync, rmSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { transformWithOxc, type Rolldown } from "vite"
import { isStyleOnly, readSheets, syncDts, toViteImportPath } from "./artifacts.js"
import { VERSION } from "./binary.js"
import { artifactHashes } from "./cache.js"
import { compileError, type CompileError } from "./diagnostics.js"
import { readIfExists, realPath, sha1 } from "./files.js"
import { MET_CLIENT, MET_ID, RESOLVED_MET_ID } from "./met.js"
import type { Parts } from "./parts.js"
import { RESOLVED_THEME_VIRTUAL_ID, THEME_VIRTUAL_ID } from "./theme-module.js"

export class Modules {
  /** `@ccss-lang/runtime` has resolved from the app once: generated code imports it. */
  private runtimeFound = false
  /** The files compiled apart from the whole tree in a production build, once each, with a warning. */
  private readonly compiledAlone = new Set<string>()

  constructor(private readonly parts: Parts) {}

  resolveId(context: Rolldown.PluginContext, id: string, importer: string | undefined) {
    const { root } = this.parts.project
    if (id === THEME_VIRTUAL_ID) return RESOLVED_THEME_VIRTUAL_ID
    if (id === MET_ID) return RESOLVED_MET_ID
    // The code ccss generates and the themes module import the runtime as the app's own
    // dependency (it's this plugin's peer): said here, once, if the app doesn't have it.
    if (!this.runtimeFound && (id === "@ccss-lang/runtime" || id.startsWith("@ccss-lang/runtime/"))) {
      return context.resolve(id, importer, { skipSelf: true }).then((r) => {
        if (!r) {
          context.error(
            `${id} doesn't resolve from ${importer ?? root}: the code ccss generates imports it, ` +
              `so the app depends on it beside @ccss-lang/vite-plugin (npm install @ccss-lang/runtime@${VERSION})`,
          )
        }
        this.runtimeFound = true
        return r
      })
    }
    if (id.endsWith(".ccss") && importer && !id.startsWith("#") && !id.startsWith("\0")) {
      // A leading "/" is a Vite root-relative URL, not an FS-absolute path —
      // resolve it against the project root so it matches the absolute id used
      // elsewhere (and doesn't mis-bucket the artifact under its bare stem).
      const abs = id.startsWith("/") && !existsSync(id) ? resolve(root, "." + id) : resolve(dirname(importer), id)
      // Style-only files (tokens/themes/keyframes — no value exports) resolve
      // directly to their `.utilities.css` artifact so Vite's native CSS HMR
      // hot-swaps them in place; their empty JS wrapper never enters the graph.
      // Requires the artifact to already exist (compiled by buildStart); if it
      // doesn't yet, fall through to the JS module, which load() will compile.
      // See {@link isStyleOnly}. Component files keep their JS module — it
      // exports the resolvers importers destructure.
      const p = this.parts.project.paths(abs)
      // Not from a whole-tree production build: its module imports the layer order before
      // the file's rules, which a bare CSS module would skip. Nor with a generator, whose page
      // sheet comes before every file's rules in the same way.
      if (!this.parts.tailwind.sheets && isStyleOnly(p) && existsSync(p.utilities) && !existsSync(p.sheets)) return p.utilities
      return abs
    }
  }

  /**
   * The module `id` is, transformed, from the artifacts buildStart or a hot update compiled.
   *
   * It runs the compiler itself only for a file with no artifacts (the cache was cleared, or the
   * file was just created) and for one outside a production build's tree.
   */
  async load(context: Rolldown.PluginContext, id: string): Promise<string | undefined> {
    const { project, messages, themes } = this.parts
    if (id === RESOLVED_THEME_VIRTUAL_ID) return themes.moduleCode()
    if (id === RESOLVED_MET_ID) return MET_CLIENT

    let file = id.split("?")[0]
    if (!file.endsWith(".ccss")) return

    // Vite may hand us a *root-relative* URL id ("/src/foo.ccss") rather than an
    // absolute FS path — e.g. a browser `?import` re-request or the dev CSS
    // collector. As it is, that's a path outside the root, whose artifacts would be looked for
    // under its bare stem, and a file that doesn't exist. Map such ids back onto the root first.
    if (file.startsWith("/") && !existsSync(file)) {
      const abs = resolve(project.root, "." + file)
      if (existsSync(abs)) file = abs
    }

    const p = project.paths(file)
    const alone = this.isAlone(file)
    if (alone) rmSync(p.sheets, { force: true })
    if (alone || !existsSync(p.ts)) {
      messages.log(`load fallback: outputs missing for ${file}, compiling`)
      await this.compile(context, file)
    }
    if (!existsSync(p.ts)) {
      context.error(`ccss: expected output not found after compile: ${p.ts}`)
    }
    const { code } = await transformWithOxc(this.source(file), file + ".ts", undefined, undefined, project.config)
    return code
  }

  /**
   * Whether `file` is to be compiled alone now, said once. A production build names classes short in
   * the files buildStart compiled together. Another `.ccss` (outside srcDir and extraSrcDirs, or
   * created since) is compiled alone, with long names and a sheet of its own, whatever artifacts an
   * earlier build left.
   */
  private isAlone(file: string): boolean {
    const { dev, wholeTree, extraSrcDirs } = this.parts.project
    const real = realPath(file)
    if (dev || wholeTree.has(real) || this.compiledAlone.has(real)) return false
    this.compiledAlone.add(real)
    console.warn(
      `[ccss] ${file} is outside this build's whole-tree compile (srcDir` +
        `${extraSrcDirs.length ? " and extraSrcDirs" : ""}): compiled alone, with long class names. ` +
        `Add its folder to the plugin's extraSrcDirs to compile it with the rest.`,
    )
    return true
  }

  /** Compile `file` by itself, and note it in the cache. */
  private async compile(context: Rolldown.PluginContext, file: string): Promise<void> {
    const { project, messages, cache, compiler, tailwind } = this.parts
    const { server } = project
    await tailwind.generate([file]).catch((e: CompileError) => context.error(e))
    if (server) for (const module of tailwind.stalePage(server)) void server.reloadModule(module)
    try {
      const p = project.paths(file)
      const warnings = await compiler.buildAlone(file)
      cache.entries[file] = {
        sourceHash: sha1(readIfExists(file) ?? ""),
        ...artifactHashes(p),
        warnings: warnings.length ? warnings : undefined,
      }
      cache.write()
      syncDts(p)
      messages.sayWarnings(file, warnings, (w) => context.warn(w))
    } catch (e: unknown) {
      context.error(compileError(`ccss compiler failed for ${file}`, e instanceof Error ? e.message : String(e)))
    }
  }

  /**
   * The TypeScript of `file`'s module, with its CSS imported first.
   *
   * It has its CSS for the server too, as an import of a stylesheet has it: Vite leaves it
   * out of the server's code, and a framework that renders there collects the page's CSS from
   * the server's modules (Astro has no others for a page's frontmatter). First, what a
   * generator's classes need on the page: one module, whoever imports it. From a
   * whole-tree production build, the shared sheets come next: the layer order, then the
   * sheets of the atoms this file uses (each once in the bundle, only if some module in it
   * uses them), then the file's own rules.
   */
  private source(file: string): string {
    const { project, tailwind, order } = this.parts
    const p = project.paths(file)
    const css = [
      ...(tailwind.sheets ? [tailwind.sheets.page] : []),
      ...(project.dev ? [] : readSheets(p)),
      ...(existsSync(p.utilities) ? [p.utilities] : []),
    ]
    // In dev, what reads the page's class lists, too.
    const imports = [...css.map((c) => toViteImportPath(c, project.root)), ...(project.dev && order.isRead ? [MET_ID] : [])]
    return imports.map((i) => `import ${JSON.stringify(i)}\n`).join("") + readFileSync(p.ts, "utf-8")
  }
}
