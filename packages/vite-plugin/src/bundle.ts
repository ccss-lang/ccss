// The `transformIndexHtml` and `generateBundle` hooks: a page's first theme, and the CSS files a
// build writes.

import { dirname, relative } from "node:path"
import type { ResolvedConfig, Rolldown } from "vite"
import { realPath } from "./files.js"
import { layerStatementsOnce } from "./layers.js"
import { smallestLayout } from "./layout.js"
import type { Parts } from "./parts.js"
import { withoutRepeats } from "./tailwind.js"
import { SHEET_URL, THEME_VIRTUAL_ID, firstPaintScript, sheetRef, themeChunkArtifact, themeChunkUrl } from "./theme-module.js"

/**
 * `html` with the first-paint script, ahead of every stylesheet and script in the page, and the sheets it
 * picks from: linked for a build, which puts them in the page's CSS file, and through the
 * module that keeps them live in dev.
 */
export function withFirstPaint({ project, themes }: Parts, html: string): string | undefined {
  const { manifest, cfg, main } = themes.read()
  const script = firstPaintScript(manifest, themes.start, main, project.dev)
  if (!script) return
  const sheets = project.dev
    ? `<script type="module">import "${THEME_VIRTUAL_ID}"</script>`
    : [...main].map((ref) => `<link rel="stylesheet" href="${encodeURI(themeChunkUrl(ref, cfg))}">`).join("")
  // After the page's charset, which has to come in its first 1024 bytes.
  const before = [/<meta\s[^>]*charset\s*=[^>]*>/i, /<head(\s[^>]*)?>/i, /<html(\s[^>]*)?>/i, /<!doctype[^>]*>/i]
  const tag = before.map((re) => re.exec(html)).find((m) => m !== null)
  const at = tag ? tag.index + tag[0].length : 0
  return `${html.slice(0, at)}<script>${script}</script>${sheets}${html.slice(at)}`
}

/**
 * Finish the files of `bundle`. Every part of a production build starts with the layer order (whichever
 * sheet loads first, it holds); in each file the bundle emits, one copy is enough, and blocks of one
 * layer that meet where two parts do are one. Where the app's own Tailwind stylesheet is in the
 * file, the generator's page sheet leaves out what that sets. Run last, after Vite has written and
 * named the CSS files: their names hash the parts, order and all.
 */
export function finishBundle(parts: Parts, bundle: Rolldown.OutputBundle): void {
  const files = Object.values(bundle)
  finishCss(parts, files)
  linkThemeSheets(parts, files)
}

type OutputFile = Rolldown.OutputBundle[string]

function finishCss({ project, tailwind: { sheets } }: Parts, files: OutputFile[]): void {
  // The chunks the Tailwind entry is imported in: their CSS files have its CSS.
  const entry = sheets && realPath(sheets.generator.entry)
  const loading = files.filter((out) => out.type === "chunk" && out.moduleIds.some((id) => id.split("?")[0] === entry))
  const inOneFile = project.config?.build?.cssCodeSplit === false && loading.length > 0
  for (const out of files) {
    if (out.type !== "asset" || !out.fileName.endsWith(".css")) continue
    const css = typeof out.source === "string" ? out.source : new TextDecoder().decode(out.source)
    const hasEntry =
      inOneFile || loading.some((chunk) => chunk.type === "chunk" && chunk.viteMetadata?.importedCss.has(out.fileName))
    const own = sheets && hasEntry ? withoutRepeats(css, sheets.layer) : css
    const once = smallestLayout(layerStatementsOnce(own))
    if (once !== css) out.source = once
  }
}

/**
 * Write the first-paint script's URLs. Where no module imports `virtual:ccss-themes`, the build has
 * no such files: a stored variant in one then counts as gone, as `""` does in the script.
 */
function linkThemeSheets({ project }: Parts, files: OutputFile[]): void {
  for (const out of files) {
    if (out.type !== "asset" || !out.fileName.endsWith(".html") || typeof out.source !== "string") continue
    out.source = out.source.replace(new RegExp(SHEET_URL, "g"), (_, hex: string) => {
      const sheet = themeChunkArtifact(sheetRef(hex), project)
      const file = files.find((f) => f.type === "asset" && f.originalFileNames.includes(sheet))
      return file ? urlInHtml(project.config, file.fileName, out.fileName) : ""
    })
  }
}

/** The URL of the built file `file` in the page `html`, as Vite writes its own assets' there. */
function urlInHtml(config: ResolvedConfig | undefined, file: string, html: string): string {
  const base = config?.base ?? "/"
  const context = { type: "asset", hostId: html, hostType: "html", ssr: false } as const
  const own = config?.experimental.renderBuiltUrl?.(file, context)
  if (typeof own === "string") return own
  if (!own?.relative && base !== "" && base !== "./") return base + encodeURI(file)
  const path = encodeURI(relative(dirname(html), file).replace(/\\/g, "/"))
  return path.startsWith(".") ? path : `./${path}`
}
