// The top level of a stylesheet's text: its `@layer` statements and blocks.


/** The end of the quoted string whose quote is at `i`, past its closing quote. */
function stringEnd(css: string, i: number): number {
  const q = css[i]
  let j = i + 1
  while (j < css.length && css[j] !== q) j += css[j] === "\\" ? 2 : 1
  return j + 1
}

/**
 * The end of the top-level item of `css` at `i`, a statement, a block or a comment: past its `;`,
 * its `}` or its `*\/`.
 */
export function topLevelEnd(css: string, i: number): number {
  if (css.startsWith("/*", i)) {
    const e = css.indexOf("*/", i + 2)
    return e < 0 ? css.length : e + 2
  }
  let depth = 0
  while (i < css.length) {
    const c = css[i]
    if (c === '"' || c === "'") {
      i = stringEnd(css, i)
      continue
    }
    if (c === "/" && css[i + 1] === "*") {
      const e = css.indexOf("*/", i + 2)
      i = e < 0 ? css.length : e + 2
      continue
    }
    if (c === "\\") {
      i += 2
      continue
    }
    if (c === "{") depth++
    else if (c === "}" && --depth === 0) return i + 1
    else if (c === ";" && depth === 0) return i + 1
    i++
  }
  return css.length
}

/**
 * `css` with each top-level `@layer` statement written once: a later copy of an earlier one
 * declares nothing new. Every part of a production build starts with the layer order, so it
 * holds whichever sheet a page loads first; one emitted file needs it once.
 */
export function layerStatementsOnce(css: string): string {
  const seen = new Set<string>()
  let out = ""
  let from = 0
  let depth = 0
  let i = 0
  while (i < css.length) {
    const c = css[i]
    if (c === '"' || c === "'") {
      i = stringEnd(css, i)
      continue
    }
    if (c === "/" && css[i + 1] === "*") {
      const e = css.indexOf("*/", i + 2)
      i = e < 0 ? css.length : e + 2
      continue
    }
    if (c === "\\") {
      i += 2
      continue
    }
    if (c === "{") depth++
    else if (c === "}") depth--
    else if (depth === 0 && c === "@" && /^@layer\s/.test(css.slice(i, i + 7))) {
      // Layer names hold no strings, braces or semicolons: the statement ends at the first `;`,
      // and a `{` first makes it a block.
      let j = i + 6
      while (j < css.length && css[j] !== ";" && css[j] !== "{") j++
      if (css[j] === ";") {
        const statement = css.slice(i, j + 1).replace(/\s+/g, " ")
        if (seen.has(statement)) {
          out += css.slice(from, i)
          from = j + 1
        }
        seen.add(statement)
        i = j + 1
        continue
      }
    }
    i++
  }
  return out + css.slice(from)
}

/**
 * `css` with each run of top-level `@layer <name> { … }` blocks of one name, with nothing but
 * white space between them, written as one block: the same rules in one layer, in the same
 * order. Each part of a production build opens its own blocks, so where one part ends in a layer
 * the next starts in, the bundle writes `}@layer <name>{` for nothing. An anonymous `@layer { … }`
 * is a new layer each time, and is kept.
 */
export function layerBlocksJoined(css: string): string {
  let out = ""
  // The name of the block `out` ends in, its `}` not yet written.
  let open: string | null = null
  let i = 0
  while (i < css.length) {
    let start = i
    while (start < css.length && /\s/.test(css[start])) start++
    if (start === css.length) break
    const end = topLevelEnd(css, start)
    const item = css.slice(start, end)
    const head = /^@layer\s+([^{};]+?)\s*\{/.exec(item)
    const name = head ? head[1].replace(/\s+/g, "") : null
    if (name !== null && name === open) {
      out += item.slice(head![0].length, -1)
    } else {
      if (open !== null) out += "}"
      out += css.slice(i, start)
      if (name !== null && item.endsWith("}")) {
        out += item.slice(0, -1)
        open = name
      } else {
        out += item
        open = null
      }
    }
    i = end
  }
  if (open !== null) out += "}"
  return out + css.slice(i)
}
