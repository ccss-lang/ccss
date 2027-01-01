// The files the compiler writes for each `.ccss` file, and the declarations kept beside them.

import { existsSync, readdirSync, readFileSync, unlinkSync, type Dirent } from "node:fs"
import { basename, dirname, relative, resolve } from "node:path"
import { readIfExists, writeIfChanged } from "./files.js"

export interface ArtifactPaths {
  /** Cache sub-directory for this source file. */
  dir: string
  /** Combined TS module (`<stem>.ts`). */
  ts: string
  /**
   * The file's CSS (`<stem>.utilities.css`): in dev and for a file compiled alone, all of it;
   * from a whole-tree production build, its own rules, after the shared sheets in
   * {@link ArtifactPaths.sheets}.
   */
  utilities: string
  /**
   * From a whole-tree production build (`<stem>.sheets.json`): the shared sheets the file's
   * module imports before its own rules, absolute paths in order (the layer order, then the
   * sheets of the atoms it uses).
   */
  sheets: string
  /** TypeScript declaration file (`<stem>.d.ts`). */
  dts: string
  /**
   * Destination for the consumer-facing `<stem>.ccss.d.ts` declaration. Lives in a
   * stable cache mirror keyed relative to `srcDir` (NOT next to the source), so the
   * source tree stays clean; a `rootDirs: [srcDir, typesDir]` overlay +
   * `allowArbitraryExtensions` resolves it for `import './x.ccss'`. Set by
   * `Project.paths()`: {@link artifactPaths} alone has it beside the source.
   */
  dtsDest: string
}

/**
 * Compute deterministic artifact paths for a given `.ccss` source file.
 *
 * Artifacts live at `<cacheDir>/<rel-dir>/<stem>.*` where `<rel-dir>` is the
 * path from the Vite root to the directory containing the source file.  Files
 * outside the root are bucketed under their stem name to keep the cache flat.
 */
export function artifactPaths(ccssFile: string, cacheDir: string, root: string): ArtifactPaths {
  const stem = basename(ccssFile, ".ccss")
  const fileDir = dirname(ccssFile)
  const rel = relative(root, fileDir)
  // Guard against paths that escape the root (e.g. /tmp/ test files).
  const subDir = rel.startsWith("..") ? stem : rel
  const dir = resolve(cacheDir, subDir)
  return {
    dir,
    ts: resolve(dir, `${stem}.ts`),
    utilities: resolve(dir, `${stem}.utilities.css`),
    dts: resolve(dir, `${stem}.d.ts`),
    dtsDest: resolve(fileDir, `${stem}.ccss.d.ts`),
    sheets: resolve(dir, `${stem}.sheets.json`),
  }
}

/**
 * Convert an absolute filesystem path to a Vite-compatible import URL.
 *
 * An import that begins with `/` is relative to the project root, so a file in the root is
 * `/rel/path`, and one outside it (a custom `cacheDir`'s) is `/@fs/<abs>`, Vite's prefix for an
 * absolute path.
 */
export function toViteImportPath(absPath: string, root: string): string {
  const rel = relative(root, absPath)
  if (!rel.startsWith("..")) {
    return "/" + rel.replace(/\\/g, "/")
  }
  return "/@fs" + absPath
}

/**
 * The *value* export names a `.d.ts` declares — the `export declare const NAME`
 * idents — in source order.
 *
 * These are the runtime bindings importers destructure. Type-only exports
 * (`export type …`) are erased at runtime and never alter the binding graph, so
 * they are intentionally excluded. Relies on the compiler's deterministic
 * `.d.ts` format; {@link exportSignature} and {@link isStyleOnly} are the only
 * callers and share this single definition of "value export".
 */
export function valueExportNames(dts: string): string[] {
  return [...dts.matchAll(/^export declare const (\w+)/gm)].map((m) => m[1])
}

/**
 * True when a compiled `.ccss` file declares no value exports — i.e. it is
 * "style-only": `@constants`, theme blocks, `@keyframes` or bare CSS, with no component
 * classes that importers destructure. Its generated TS module is empty.
 *
 * Such a file is represented to Vite as a plain CSS module — `resolveId` points
 * its importers straight at the `.utilities.css` artifact instead of the empty
 * JS wrapper. That keeps a style-value edit on Vite's native CSS-HMR path (swap
 * the stylesheet in place) rather than letting a non-self-accepting JS module
 * dead-end the JS HMR graph and escalate to a full page reload.
 *
 * Returns false when the `.d.ts` is absent (file not yet compiled). The caller
 * then falls back to the JS-module representation, which is always correct — a
 * style-only file merely misses the CSS-module optimisation until it is compiled.
 */
export function isStyleOnly(p: ArtifactPaths): boolean {
  const dts = readIfExists(p.dts)
  if (dts == null) return false
  return valueExportNames(dts).length === 0
}

/** The shared sheets a module imports before its own rules (see {@link ArtifactPaths.sheets}). */
export function readSheets(p: ArtifactPaths): string[] {
  try {
    const v = JSON.parse(readFileSync(p.sheets, "utf-8"))
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []
  } catch {
    return []
  }
}

export function syncDts(paths: ArtifactPaths): void {
  const content = readIfExists(paths.dts)
  if (content != null) writeIfChanged(paths.dtsDest, content)
}

/** Recursively invoke `visit(absPath, pathRelativeToDir)` for every `*.ccss.d.ts`
 *  under `dir`. Missing/unreadable directories are skipped. */
function walkDtsFiles(dir: string, visit: (full: string, rel: string) => void): void {
  const root = dir
  const recur = (cur: string): void => {
    let entries: Dirent[]
    try {
      entries = readdirSync(cur, { withFileTypes: true })
    } catch {
      return
    }
    for (const e of entries) {
      const full = resolve(cur, e.name)
      if (e.isDirectory()) recur(full)
      else if (e.isFile() && e.name.endsWith(".ccss.d.ts")) visit(full, relative(root, full))
    }
  }
  recur(dir)
}

/**
 * Remove mirror declarations whose source `.ccss` no longer exists. The mirror is
 * keyed relative to `srcDir`, so a file at `<typesDir>/<rel>/<stem>.ccss.d.ts`
 * corresponds to `<srcDir>/<rel>/<stem>.ccss`.
 */
export function cleanStaleMirrorDts(typesDir: string, srcDir: string): void {
  walkDtsFiles(typesDir, (full, rel) => {
    const srcCcss = resolve(srcDir, rel.replace(/\.ccss\.d\.ts$/, ".ccss"))
    if (!existsSync(srcCcss)) {
      try {
        unlinkSync(full)
      } catch {
        /* best-effort */
      }
    }
  })
}
