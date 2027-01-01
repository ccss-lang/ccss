/**
 * The tags of a `.svelte`, `.vue` or `.astro` file, with the code in their attributes: what
 * {@link ClassUses} reads of a template. Offsets are the file's own, since a name's meaning there
 * depends on where it's written.
 */

/** A piece of code in the file, at the offset `at`. */
export interface Code {
  text: string
  at: number
}

/** An attribute with the code in its value, in order; none in one that's plain text or has no value. */
export interface Attribute {
  /** As it's written (`class:list`, `:class`, `v-bind`); "" for `{name}` and `{...props}`. */
  name: string
  value: Code[]
}

export interface Tag {
  name: string
  at: number
  attributes: Attribute[]
  /** The tag it's directly in, or null. */
  parent: Tag | null
}

/** `src` with spaces for what `what` matches, so the rest stays where it was. */
export const blank = (src: string, what: RegExp): string => src.replace(what, (m) => m.replace(/[^\n]/g, " "))

/** An opening tag's attributes: a `>` in quotes (`generic="T extends A<B>"`) doesn't end it. */
const ATTRIBUTES = String.raw`(?:"[^"]*"|'[^']*'|[^"'>])*`
export const SCRIPT = new RegExp(`<script\\b(${ATTRIBUTES})(?<!/)>([\\s\\S]*?)</script>`, "g")
export const STYLE = new RegExp(`<style\\b${ATTRIBUTES}>[\\s\\S]*?</style>`, "g")
export const TEMPLATE = new RegExp(`<template\\b(${ATTRIBUTES})>`)
export const COMMENT = /<!--[\s\S]*?-->|\{\s*\/\*[\s\S]*?\*\/\s*\}/g

const VOID = /^(area|base|br|col|embed|hr|img|input|link|meta|param|source|track|wbr)$/i

/** The end of the `{ … }` that opens at `i`, past its `}`. */
function braceEnd(src: string, i: number): number {
  let depth = 0
  for (let j = i; j < src.length; j++) {
    const c = src[j]
    if (c === '"' || c === "'" || c === "`") {
      for (j++; j < src.length && src[j] !== c; j++) if (src[j] === "\\") j++
    } else if (c === "{") depth++
    else if (c === "}" && --depth === 0) return j + 1
  }
  return src.length
}

/**
 * Every tag of `markup`, in order. Its attributes' code is in braces (`class={a}`, `class="{a} {b}"`),
 * or with `quoted` in the quotes themselves, as Vue has it.
 */
export function tags(markup: string, quoted = false, from = 0, to = markup.length): Tag[] {
  const found: Tag[] = []
  let open: Tag[] = []
  const tag = /<(\/?)([A-Za-z][\w.:-]*)/g
  tag.lastIndex = from
  for (let m = tag.exec(markup); m && m.index < to; m = tag.exec(markup)) {
    const name = m[2]
    if (m[1]) {
      const at = open.map((t) => t.name).lastIndexOf(name)
      if (at >= 0) open = open.slice(0, at)
      continue
    }
    const now: Tag = { name, at: m.index, attributes: [], parent: open[open.length - 1] ?? null }
    const within: Tag[] = []
    const inBraces = (at: number, end: number): Code => {
      within.push(...tags(markup, quoted, at + 1, end - 1))
      return { text: markup.slice(at + 1, end - 1), at: at + 1 }
    }
    let i = tag.lastIndex
    while (i < to && markup[i] !== ">") {
      const key = /^[^\s"'<>/={}`]+/.exec(markup.slice(i, i + 200))?.[0] ?? ""
      let at = i + key.length
      if (key) {
        const equals = /^\s*=\s*/.exec(markup.slice(at, at + 200))
        if (!equals) {
          now.attributes.push({ name: key, value: [] })
          i = at
          continue
        }
        at += equals[0].length
      }
      const c = markup[at]
      if (c === "{") {
        const end = braceEnd(markup, at)
        now.attributes.push({ name: key, value: [inBraces(at, end)] })
        i = end
      } else if (c === "`") {
        const end = markup.indexOf("`", at + 1) + 1 || markup.length
        now.attributes.push({ name: key, value: [{ text: markup.slice(at, end), at }] })
        i = end
      } else if (key && (c === '"' || c === "'")) {
        const value: Code[] = []
        let end = at + 1
        while (end < markup.length && markup[end] !== c) {
          if (quoted || markup[end] !== "{") {
            end++
            continue
          }
          const start = end
          end = braceEnd(markup, start)
          value.push(inBraces(start, end))
        }
        now.attributes.push({ name: key, value: quoted ? [{ text: markup.slice(at + 1, end), at: at + 1 }] : value })
        i = end + 1
      } else i = key ? at : at + 1
    }
    // A tag can be in another's braces (`icon={<Icon />}`).
    found.push(now, ...within)
    if (markup[i - 1] !== "/" && !VOID.test(name)) open.push(now)
    tag.lastIndex = i
  }
  return found
}

/** What names what a template repeats, or is given: each match's first group is a pattern. */
const GIVEN = [
  /\(([^()]*)\)\s*(?::[^=()]*)?=>/g, // rows.map((row) => …)
  /(?<![\w$])([\w$]+)\s*=>/g,
  /\{#each\s[^}]*?\sas\s+([^(]+?)[(}]/g,
  /\{(?::then|:catch|@const)\s+([^}=]+)/g,
  /\{#snippet\s+[\w$]+\s*\(([^)]*)\)/g,
  /\slet:([\w$]+(?:=\{[^}]*\})?)/g,
  /\sv-for\s*=\s*["']\s*\(?([^"']*?)\)?\s+(?:in|of)\s/g,
  /\s(?:#|v-slot)[\w:.[\]-]*\s*=\s*["']([^"']*)["']/g,
]

/** The names `markup` gives what it repeats or is handed (`{#each rows as row}`, `v-for="row in rows"`). */
export function given(markup: string): Set<string> {
  const names = new Set<string>()
  for (const re of GIVEN) for (const m of markup.matchAll(re)) for (const name of m[1].match(/[A-Za-z_$][\w$]*/g) ?? []) names.add(name)
  return names
}
