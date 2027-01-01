// The project's themes as code: the `virtual:ccss-themes` module, its declaration, and the script
// that sets a page's first theme.
//
// The compiler's `themes.json` names each variant's source file. The module maps it to the file's
// compiled CSS, imported with the module or loaded when a variant in it is first applied
// ({@link mainThemeRefs}): that's here because only the bundler knows how a chunk loads.

import { statSync } from "node:fs"
import { resolve } from "node:path"
import { artifactPaths, toViteImportPath } from "./artifacts.js"
import type { ThemeStart } from "./options.js"
import type { ThemeManifestJson } from "./themes.js"

/** Public import specifier consumers use; resolves to the generated binding. */
export const THEME_VIRTUAL_ID = "virtual:ccss-themes"
export const RESOLVED_THEME_VIRTUAL_ID = "\0" + THEME_VIRTUAL_ID

/** Path inputs needed to map a manifest source ref to its compiled chunk URL. */
export interface ThemePathConfig {
  srcDir: string
  cacheDir: string
  root: string
}

/** Vite import URL of the compiled `.utilities.css` chunk for a manifest source ref. */
export function themeChunkArtifact(sourceRef: string, cfg: ThemePathConfig): string {
  return artifactPaths(resolve(cfg.srcDir, sourceRef), cfg.cacheDir, cfg.root).utilities
}

export function themeChunkUrl(sourceRef: string, cfg: ThemePathConfig): string {
  return toViteImportPath(themeChunkArtifact(sourceRef, cfg), cfg.root)
}

/**
 * mtime of a chunk's compiled CSS, used as a `?v=` cache-buster on the dev import.
 * Vite caches a transformed module by id, and `invalidateModule` does not reliably
 * evict cache-dir (node_modules) artifacts — but a *new* id always re-reads disk.
 * Stamping the mtime gives a changed chunk a new id, so a reload picks up fresh CSS.
 */
function themeChunkVersion(sourceRef: string, cfg: ThemePathConfig): number {
  try {
    return Math.round(statSync(themeChunkArtifact(sourceRef, cfg)).mtimeMs)
  } catch {
    return 0
  }
}

/** Where {@link firstPaintScript} has the URL of a ref's CSS file, which only the bundle knows. */
export const SHEET_URL = /__CCSS_THEME_SHEET_([0-9a-f]+)__/

const sheetUrl = (ref: string): string => `__CCSS_THEME_SHEET_${Buffer.from(ref).toString("hex")}__`

export const sheetRef = (hex: string): string => Buffer.from(hex, "hex").toString()

/**
 * The script that sets each axis's `data-theme-<axis>` before the page's first paint
 * ({@link ThemeStart} has the order), as a classic script that runs in the `<head>`. The CSS of a
 * stored variant that isn't in the main CSS is written into the page after the script, with its
 * nonce, as a stylesheet the first paint waits for. A framework may run the script again once the
 * page is parsed, when a write would replace the page: the stylesheet is then added to the
 * `<head>`, unless the page has it. `""` where no axis has a start.
 *
 * `a.variants` has 1 for a variant in the main CSS, else its file's URL, a {@link SHEET_URL} until
 * the bundle is written. In dev there's no file: `virtual:ccss-themes` loads it.
 */
export function firstPaintScript(
  manifest: ThemeManifestJson,
  themes: Record<string, ThemeStart>,
  main: ReadonlySet<string>,
  dev: boolean,
): string {
  // Nothing in it can end the `<script>` it's in.
  const js = (value: unknown): string => JSON.stringify(value).replace(/</g, "\\x3c")
  const axes = Object.entries(themes).map(([axis, { storageKey, ...start }]) => {
    const variants = Object.entries(manifest.axes[axis] ?? {}).map(
      ([variant, ref]) => `${js(variant)}:${dev || main.has(ref) ? 1 : js(sheetUrl(ref))}`,
    )
    // No prototype: a stored "toString" is no variant.
    return `{axis:${js(axis)},key:${js(storageKey ?? "")},start:${js(start)},variants:{${["__proto__:null", ...variants].join()}}}`
  })
  if (axes.length === 0) return ""
  return (
    `[${axes.join()}].forEach(function(a){` +
    `var d=document,v,u,l;` +
    `try{v=a.key&&localStorage.getItem(a.key)}catch(e){}` +
    `u=v&&a.variants[v];` +
    `if(!u){v=a.start.default;["light","dark"].forEach(function(s){` +
    `if(a.start[s]&&matchMedia("(prefers-color-scheme: "+s+")").matches)v=a.start[s]})}` +
    `else if(u!==1){l=d.createElement("link");l.rel="stylesheet";l.crossOrigin="";l.href=u;` +
    `l.setAttribute("nonce",d.currentScript.nonce||"");` +
    `if(![].some.call(d.querySelectorAll("link[rel=stylesheet]"),function(o){return o.href===l.href}))` +
    `d.readyState==="loading"?d.write(l.outerHTML):d.head.appendChild(l)}` +
    `d.documentElement.setAttribute("data-theme-"+a.axis,v)});`
  )
}

/**
 * Generate the `virtual:ccss-themes` module: a ready-to-use theme runtime, the raw
 * `loaders`/`alwaysOn` for callers who want to build their own, and the first-paint script.
 * Each source ref in `main` ({@link mainThemeRefs}) is imported with the module, so its loader has
 * nothing to do; each other one's loader fetches its compiled CSS.
 */
export function generateThemeModule(
  manifest: ThemeManifestJson,
  cfg: ThemePathConfig,
  dev = false,
  inlineCssByRef: Readonly<Record<string, string>> = {},
  main: ReadonlySet<string> = new Set(manifest.alwaysOn),
  themes: Record<string, ThemeStart> = {},
): string {
  // Prod: Vite bundles the CSS of `main` with the module's importer; every other ref's is a file
  // of its own, whose URL (`?url`) the loader links. Dev: each ref's CSS is a string
  // (`?inline`) in a plugin-owned <style> keyed by the chunk URL, so a theme edit
  // can swap that <style>'s text in place over the HMR socket — reliable live updates
  // without the flaky dynamic-import CSS HMR. Both keep the same loader signature.
  //
  // The dev import has an mtime `?v=`, so a reload after an edit gets a fresh module id
  // (and fresh CSS) rather than Vite's stale cached transform.
  const inlineUrl = (ref: string): string =>
    JSON.stringify(`${themeChunkUrl(ref, cfg)}?inline&v=${themeChunkVersion(ref, cfg)}`)
  const key = (ref: string): string => JSON.stringify(themeChunkUrl(ref, cfg))
  const lazy = [...new Set(Object.values(manifest.axes).flatMap((v) => Object.values(v)))].filter((r) => !main.has(r))
  const sheets = dev
    ? [...main].map((ref, i) => `import __main${i} from ${inlineUrl(ref)}`)
    : [
        ...[...main].map((ref) => `import ${key(ref)}`),
        ...lazy.map((ref, i) => `import __url${i} from ${JSON.stringify(`${themeChunkUrl(ref, cfg)}?url`)}`),
      ]
  const loader = (ref: string): string => {
    if (main.has(ref)) return `() => Promise.resolve()`
    return dev ? `() => __load(${key(ref)}, import(${inlineUrl(ref)}))` : `() => loadSheet(__url${lazy.indexOf(ref)})`
  }
  // The script's text, with each file's URL in its place.
  const script = firstPaintScript(manifest, themes, main, dev)
    .split(SHEET_URL)
    .map((part, i) => (i % 2 ? `__url${lazy.indexOf(sheetRef(part))}` : JSON.stringify(part)))
    .join(" + ")
  const storageKeys = Object.fromEntries(
    Object.entries(themes).flatMap(([axis, { storageKey }]) => (storageKey ? [[axis, storageKey]] : [])),
  )

  const axisEntries = Object.entries(manifest.axes).map(([axis, variants]) => {
    const inner = Object.entries(variants)
      .map(([variant, ref]) => `    ${JSON.stringify(variant)}: ${loader(ref)}`)
      .join(",\n")
    return `  ${JSON.stringify(axis)}: {\n${inner}\n  }`
  })

  // axis → variant → its CSS as text, for `inlineCss` below: an app that renders on the server
  // puts its first theme's in the <head>, so the first paint is themed before the client loads
  // that variant's CSS. The client's module has the same strings as the server's, so that
  // <style> hydrates without a mismatch, and what the client adds to the <head> later overrides
  // it, a theme edit in dev included. Every variant whose CSS was given is here: the plugin can't
  // know which one the app starts with.
  const inlineAxisEntries = Object.entries(manifest.axes)
    .map(([axis, variants]) => {
      const inner = Object.entries(variants)
        .filter(([, ref]) => inlineCssByRef[ref])
        .map(([variant, ref]) => `    ${JSON.stringify(variant)}: ${JSON.stringify(inlineCssByRef[ref])}`)
        .join(",\n")
      return inner ? `  ${JSON.stringify(axis)}: {\n${inner}\n  }` : null
    })
    .filter((entry): entry is string => entry !== null)

  const inlineBlock = [
    `const __inlineCss = {\n${inlineAxisEntries.join(",\n")}\n}`,
    ``,
    `// Concatenate the token CSS for a theme selection (axis → variant), e.g. the`,
    `// app's boot theme. Returns "" for axes/variants without embedded CSS. Intended`,
    `// for an SSR <style> so first paint matches the data-theme-* attributes.`,
    `export function inlineCss(selection) {`,
    `  let out = ""`,
    `  if (!selection) return out`,
    `  for (const axis of Object.keys(selection)) {`,
    `    const group = __inlineCss[axis]`,
    `    const css = group && group[selection[axis]]`,
    `    if (css) out += css`,
    `  }`,
    `  return out`,
    `}`,
  ].join("\n")

  const head = dev
    ? [
        `import { createThemeRuntime } from "@ccss-lang/runtime/theme"`,
        ...sheets,
        ``,
        `// Dev: own a <style> per theme chunk (keyed by its URL) so HMR can replace`,
        `// its text in place. ${"`ccss:theme-update`"} (sent by vite-plugin-ccss on a`,
        `// theme-file edit) carries the freshly compiled CSS — applied with no reload.`,
        `const __styles = new Map()`,
        `function __apply(key, css) {`,
        `  if (typeof document === "undefined") return`,
        `  let el = __styles.get(key)`,
        `  if (!el) {`,
        `    el = document.createElement("style")`,
        `    el.setAttribute("data-ccss-theme", key)`,
        `    document.head.appendChild(el)`,
        `    __styles.set(key, el)`,
        `  }`,
        `  el.textContent = css`,
        `}`,
        `const __load = (key, p) => p.then((m) => { __apply(key, (m && m.default) ?? m) })`,
        ...[...main].map((ref, i) => `__apply(${key(ref)}, __main${i})`),
      ].join("\n")
    : [`import { createThemeRuntime, loadSheet } from "@ccss-lang/runtime/theme"`, ...sheets].join("\n")

  // Dev: the app's modules wait for the CSS of a stored variant that isn't in `main`, which a
  // production page's script links.
  const stored = dev && Object.keys(themes).length > 0
    ? [
        ``,
        `await Promise.all(${JSON.stringify(Object.keys(themes))}.map((axis) => {`,
        `  const variant = theme.current(axis)`,
        `  return variant && theme.load(axis, variant).catch(() => {})`,
        `}))`,
      ].join("\n")
    : ``

  const hot = dev
    ? [
        ``,
        `if (import.meta.hot) {`,
        `  import.meta.hot.accept()`,
        `  import.meta.hot.on("ccss:theme-update", (data) => {`,
        `    for (const c of (data && data.chunks) || []) {`,
        `      if (__styles.has(c.key)) __apply(c.key, c.css)`,
        `    }`,
        `  })`,
        `}`,
      ].join("\n")
    : ``

  return [
    head,
    ``,
    `export const loaders = {\n${axisEntries.join(",\n")}\n}`,
    ``,
    `// Their CSS is imported above.`,
    `export const alwaysOn = []`,
    ``,
    `export const theme = createThemeRuntime(${
      Object.keys(storageKeys).length ? `{ loaders, storageKeys: ${JSON.stringify(storageKeys)} }` : `{ loaders }`
    })`,
    stored,
    ``,
    `export const themeScript = ${script}`,
    ``,
    inlineBlock,
    hot,
    ``,
  ].join("\n")
}

/** `border-color` → `BorderColor`, for the names of the per-axis option aliases. */
function pascalCase(s: string): string {
  return s
    .split(/[-_]/)
    .filter(Boolean)
    .map((w) => w.charAt(0).toUpperCase() + w.slice(1))
    .join("")
}

/**
 * Generate the ambient declaration that types `virtual:ccss-themes` against the
 * project's concrete axes — the compile-time guard against stale `(axis, variant)`
 * pairs. Reference it from the app, e.g. in `vite-env.d.ts`:
 *   /// <reference path="./node_modules/.cache/vite-plugin-ccss/types/ccss-themes.d.ts" />
 *
 * It is written into the mode-independent `types/` mirror (next to the per-file
 * `*.ccss.d.ts`) so one reference path is valid after either `vite build` or
 * `vite dev`.
 *
 * The file is a *script*, not a module — it has no top-level
 * `import`/`export`, so `declare module "virtual:ccss-themes"` is a global ambient
 * declaration (a `///<reference>` surfaces it) rather than a module augmentation
 * (which would only apply where the file is imported). Runtime types are pulled in
 * with inline `import("…")` type queries, which do not make the file a module.
 */
export function generateThemeDts(manifest: ThemeManifestJson): string {
  const axes = Object.entries(manifest.axes)
  // The union of an axis's variants: the strings `data-theme-<axis>` can be set to.
  const variantUnion = (variants: Record<string, string>): string =>
    Object.keys(variants)
      .map((v) => JSON.stringify(v))
      .join(" | ") || "never"
  const axisType =
    axes.length === 0
      ? "Record<string, never>"
      : `{\n${axes
          .map(([axis, variants]) => `    ${JSON.stringify(axis)}: ${variantUnion(variants)};`)
          .join("\n")}\n  }`
  // `Theme<Axis>Options`: each axis's union, by name.
  const optionAliases = axes
    .map(([axis, variants]) => `  export type Theme${pascalCase(axis)}Options = ${variantUnion(variants)};`)
    .join("\n")
  // `data-theme-<axis>` attribute bag, each typed to its axis's options — spread
  // onto an element to type a themed boundary against the real variants.
  const dataAttrs = axes
    .map(
      ([axis]) =>
        `    ${JSON.stringify(`data-theme-${axis}`)}?: Theme${pascalCase(axis)}Options;`,
    )
    .join("\n")
  const T = `import("@ccss-lang/runtime/theme")`
  return [
    `// --- generated by vite-plugin-ccss - do not edit ---`,
    `declare module "virtual:ccss-themes" {`,
    `  export type ThemeAxes = ${axisType};`,
    ...(optionAliases ? [``, optionAliases] : []),
    ``,
    `  export interface ThemeContextDataAttributes {`,
    dataAttrs,
    `  }`,
    ``,
    `  export const loaders: ${T}.ThemeLoaders;`,
    `  export const alwaysOn: ${T}.ThemeLoader[];`,
    `  export const theme: ${T}.TypedThemeRuntime<ThemeAxes>;`,
    `  export function inlineCss(selection: Partial<ThemeAxes>): string;`,
    `  /** The plugin's \`themes\` option as a script for the \`<head>\`, which sets each axis's first variant. */`,
    `  export const themeScript: string;`,
    `}`,
    ``,
  ].join("\n")
}
