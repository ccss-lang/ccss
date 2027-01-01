/**
 * The two ways to lay out a build's layers, and which of them is smaller compressed.
 *
 * As built, each part of the build opens its own blocks, so a layer's rules are in many. Gathered,
 * each layer is one block: its name is written once, but like rules end up further apart, and gzip
 * looks back 32 KB. Which is smaller depends on the project, so both are made and measured.
 */
import { brotliCompressSync, constants, gzipSync } from "node:zlib"
import { layerBlocksJoined, topLevelEnd } from "./layers.js"

/**
 * `css` with every top-level `@layer <name> { … }` block's rules in the first block of that name.
 * The cascade is the same: layers are ordered by where each is first named, which doesn't move, and
 * the rules of one keep their order, as do those in none. A block with layers of its own inside stays
 * where it is, with every other of its layer. Layers inside another at-rule: `css` is given back.
 */
export function layersGathered(css: string): string {
  const items: { text: string; name: string | null; head: number }[] = []
  const fixed: string[] = []
  for (let i = 0; i < css.length; ) {
    const end = topLevelEnd(css, i)
    const text = css.slice(i, end).trim()
    i = end
    if (!text) continue
    const head = /^@layer\s+([^{};,]+?)\s*\{/.exec(text)
    const name = head && text.endsWith("}") ? head[1].replace(/\s+/g, "") : null
    const nested = text.indexOf("@layer", 1) > 0
    if (name === null && nested) return css
    if (name !== null && nested) fixed.push(name)
    items.push({ text, name, head: head?.[0].length ?? 0 })
  }
  const stays = (name: string) => fixed.some((f) => name === f || name.startsWith(f + "."))
  const bodies = new Map<string, string[]>()
  const parts: (string | { name: string })[] = []
  for (const { text, name, head } of items) {
    if (name === null || stays(name)) {
      parts.push(text)
      continue
    }
    let body = bodies.get(name)
    if (!body) {
      bodies.set(name, (body = []))
      parts.push({ name })
    }
    body.push(text.slice(head, -1))
  }
  return parts.map((p) => (typeof p === "string" ? p : `@layer ${p.name}{${bodies.get(p.name)!.join("")}}`)).join("")
}

/** `css` compressed as a server would send it: gzip's bytes and brotli's, added. */
function sent(css: string): number {
  // Brotli's best takes seconds on a large sheet, and ranks the two the same.
  const params = { [constants.BROTLI_PARAM_QUALITY]: 6, [constants.BROTLI_PARAM_SIZE_HINT]: css.length }
  return gzipSync(css, { level: 9 }).length + brotliCompressSync(css, { params }).length
}

/** The smaller of `css`'s two layouts, compressed. */
export function smallestLayout(css: string): string {
  const joined = layerBlocksJoined(css)
  const gathered = layersGathered(css)
  return gathered !== joined && sent(gathered) < sent(joined) ? gathered : joined
}
