// The Tailwind generator: `ccss.json`'s `generators: { "tailwind": { "entry": "./app.css" } }`.
//
// ccss composes classes from CSS files it reads (`references`), but Tailwind's utilities are in
// no file: only its compiler can say what `hover:bg-brand/20` is. So the plugin asks it, in Vite's
// process, for the utilities the project's `.ccss` files compose, and writes two sheets:
//
//   the reference   the utilities' rules, and every variable the entry declares. ccss (the compiler
//                   and the language server) reads it as it reads any reference sheet, and never
//                   writes it out.
//   the page sheet  what those utilities and the project's own `var()`s need on the page, and
//                   nothing else of the entry's: the theme's variables, Tailwind's `@property`
//                   registrations, its keyframes; and first, the order of the entry's layers. The
//                   plugin imports it before each module's CSS.
//
// For the editor it also lists the names Tailwind has (`names`): the language server completes them, and
// runs no Tailwind.
//
// Tailwind is the app's own, found from the entry's folder, and is loaded only when `ccss.json`
// names the generator.

import { createHash } from "node:crypto"
import { existsSync, readFileSync, realpathSync } from "node:fs"
import { basename, dirname, join } from "node:path"
import { pathToFileURL } from "node:url"

// ── what a project's .ccss files ask for ──────────────────────────────────────

/** The classes a `.ccss` file's `@compose` blocks name, and the custom properties its `var()`s read. */
export interface Asked {
  composed: string[]
  reads: string[]
}

/**
 * What a `.ccss` file's text asks for. Read from the text, not from a compile: the compiler needs
 * the answer before it can compile. The project's own classes are among them; Tailwind makes
 * nothing of a name it doesn't know.
 */
export function asked(source: string): Asked {
  const text = withoutComments(source)
  const composed = new Set<string>()
  for (const [, list] of text.matchAll(/@compose\s*\{([^{}]*)\}/g)) {
    for (const name of list.split(/[;\s]+/)) if (name) composed.add(name)
  }
  const reads = new Set<string>()
  for (const [, name] of text.matchAll(/var\(\s*(--(?:\\.|[^\s,()\\])+)/g)) reads.add(name)
  return { composed: [...composed], reads: [...reads] }
}

/** `source` without its comments, by ccss's rule: `//` starts one only where a statement can start. */
function withoutComments(source: string): string {
  let out = ""
  let starts = true
  for (let i = 0; i < source.length; ) {
    const c = source[i]
    if (c === "/" && source[i + 1] === "*") {
      const end = source.indexOf("*/", i + 2)
      i = end < 0 ? source.length : end + 2
      out += " "
    } else if (starts && c === "/" && source[i + 1] === "/") {
      const end = source.indexOf("\n", i)
      i = end < 0 ? source.length : end
    } else {
      const next = c === '"' || c === "'" ? afterString(source, i) : i + 1
      if (!/\s/.test(c)) starts = c === ";" || c === "{" || c === "}"
      out += source.slice(i, next)
      i = next
    }
  }
  return out
}

/** Where the string that starts at `i` ends: after its closing quote, or at the end of its line. */
function afterString(css: string, i: number): number {
  let j = i + 1
  while (j < css.length && css[j] !== css[i] && css[j] !== "\n") j += css[j] === "\\" ? 2 : 1
  return Math.min(j + 1, css.length)
}

// ── reading Tailwind's CSS ────────────────────────────────────────────────────

/** A rule or at-rule with its block; with none, a declaration or a statement (`@layer a, b;`). */
interface Node {
  /** What's before the block or the `;`. */
  head: string
  body?: Node[]
  /** Where its block's `}` is in the text {@link blockFrom} read. */
  end?: number
}

/** The nodes of CSS Tailwind wrote: well-formed, with comments only between rules. */
const parse = (css: string): Node[] => blockFrom(css, 0).nodes

/** The nodes of the block of `css` whose text starts at `i`, and where it ends, past its `}`. */
function blockFrom(css: string, i: number): { nodes: Node[]; end: number } {
  const ordinary = /[^\\"'/;{}()[\]]+/y
  const block = (): Node[] => {
    const nodes: Node[] = []
    let start = i
    // In parentheses or brackets (`url(data:…;base64,…)`), nothing ends.
    let depth = 0
    while (i < css.length) {
      const c = css[i]
      if (c === "\\") {
        i += 2
      } else if (c === '"' || c === "'") {
        i = afterString(css, i)
      } else if (c === "/" && css[i + 1] === "*") {
        const end = css.indexOf("*/", i + 2)
        const first = !css.slice(start, i).trim()
        i = end < 0 ? css.length : end + 2
        if (first) start = i
      } else if (depth === 0 && (c === ";" || c === "{" || c === "}")) {
        const head = css.slice(start, i).trim()
        i++
        if (c === "{") nodes.push({ head, body: block(), end: i - 1 })
        else if (head) nodes.push({ head })
        if (c === "}") return nodes
        start = i
      } else {
        if (c === "(" || c === "[") depth++
        if (c === ")" || c === "]") depth--
        ordinary.lastIndex = i + 1
        i = ordinary.test(css) ? ordinary.lastIndex : i + 1
      }
    }
    return nodes
  }
  const nodes = block()
  return { nodes, end: i }
}

function print(nodes: Node[], indent = ""): string {
  let out = ""
  for (const { head, body } of nodes) {
    out += body ? `${indent}${head} {\n${print(body, indent + "  ")}${indent}}\n` : `${indent}${head};\n`
  }
  return out
}

/** What {@link classesOf} has read: a save that adds a utility reads the rest's selectors again. */
const read = new Map<string, string[]>()

/** The class names in a selector, their CSS escapes undone. */
function classesOf(selector: string): string[] {
  const known = read.get(selector)
  if (known) return known
  // A string (an attribute's value) and an escape are passed over; group 1 is a class.
  const token = /"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\.((?:\\[0-9a-f]{1,6}\s?|\\.|[\w-]|[^\x00-\x7f])+)|\\./gis
  const names: string[] = []
  for (const [, name] of selector.matchAll(token)) {
    if (name === undefined) continue
    const unescape = (_: string, hex: string | undefined, char: string) =>
      hex ? String.fromCodePoint(parseInt(hex, 16)) : char
    names.push(name.replace(/\\(?:([0-9a-f]{1,6})\s?|(.))/gis, unescape))
  }
  read.set(selector, names)
  return names
}

/** The custom properties a piece of CSS names. */
const mentions = (css: string): string[] => css.match(/--(?:\\.|[\w-]|[^\x00-\x7f])+/g) ?? []

const isStyleRule = (node: Node): boolean => node.body !== undefined && !node.head.startsWith("@")
/** `@property` and `@keyframes`: blocks that aren't rules for elements. */
const isDefinition = (node: Node): boolean => /^@(?:-\w+-)?(?:property|keyframes)\b/.test(node.head)

// ── the two sheets ────────────────────────────────────────────────────────────

/** The project's two sheets, as text. */
export interface Sheets {
  reference: string
  page: string
}

/** A declaration of a custom property, outside the utilities. */
interface Setting {
  name: string
  declaration: string
  /** What it's in: the heads of its rule and of the at-rules around that, outermost first. */
  within: string[]
  /** Whether its rule names a class, one of the entry's own. */
  classed: boolean
}

/** The settings as nested rules again, neighbours in one rule together. */
function nest(settings: Setting[]): Node[] {
  const top: Node[] = []
  for (const { declaration, within } of settings) {
    let list = top
    for (const head of within) {
      let last = list[list.length - 1]
      if (!last?.body || last.head !== head) list.push((last = { head, body: [] }))
      list = last.body!
    }
    list.push({ head: declaration })
  }
  return top
}

/**
 * Split what Tailwind built into the reference and the page sheet.
 *
 * `own` is what the entry writes itself ({@link ownRules}): a class of its own (`.card`) isn't a
 * utility, though the project composes one named so. `layer` is the cascade layer the page sheet's
 * rules go in.
 */
export function split(built: string, own: Map<string, string[]>, want: Asked, layer: string): Sheets {
  const nodes = parse(built)
  const owned = (node: Node) => own.get(node.head)?.includes(print([node])) ?? false
  const composed = new Set(want.composed)
  const settings: Setting[] = []

  // A rule of a composed utility, in the at-rules it's in. Tailwind keeps every utility it has been
  // asked for, so one no longer composed is in `built` too.
  const composedIn = (list: Node[]): Node[] =>
    list.flatMap((node) => {
      if (!node.body || isDefinition(node)) return []
      if (isStyleRule(node)) {
        return classesOf(node.head).some((name) => composed.has(name)) && !owned(node) ? [node] : []
      }
      const body = composedIn(node.body)
      return body.length ? [{ head: node.head, body }] : []
    })
  const settingsIn = (list: Node[], within: string[], classed: boolean): void => {
    for (const node of list) {
      if (!node.body) {
        const name = mentions(node.head)[0]
        if (node.head.startsWith("--")) settings.push({ name, declaration: node.head, within, classed })
      } else if (!isDefinition(node)) {
        const named = isStyleRule(node) && classesOf(node.head).length > 0
        // A utility's rule sets some for its own use (`--tw-shadow`).
        if (named && !owned(node)) continue
        settingsIn(node.body, [...within, node.head], classed || named)
      }
    }
  }
  const utilities = composedIn(nodes)
  settingsIn(nodes, [], false)
  const rules = print(utilities)

  // What the page needs: each custom property the utilities and the project name, and those that
  // these ones' values name, and the keyframes they play.
  const needed = new Set<string>()
  const played = new Set<Node>()
  const frames = nodes
    .filter((node) => node.body && /^@(?:-\w+-)?keyframes\b/.test(node.head))
    .map((node) => ({ node, name: node.head.replace(/^\S+\s+/, "") }))
  const waiting = [...want.reads]
  const need = (css: string): void => {
    for (const name of mentions(css)) waiting.push(name)
    const words = frames.length ? new Set(css.match(/(?:\\.|[\w-]|[^\x00-\x7f])+/g)) : new Set()
    for (const { node, name } of frames) {
      if (played.has(node) || !words.has(name)) continue
      played.add(node)
      need(print(node.body!))
    }
  }
  const values = new Map<string, string[]>()
  for (const { name, declaration } of settings) {
    values.set(name, [...(values.get(name) ?? []), declaration.slice(declaration.indexOf(":"))])
  }
  need(rules)
  for (let name = waiting.pop(); name !== undefined; name = waiting.pop()) {
    if (needed.has(name)) continue
    needed.add(name)
    values.get(name)?.forEach(need)
  }

  const order = nodes.filter((node) => !node.body && node.head.startsWith("@layer"))
  const layers = [...new Set(order.flatMap((node) => layerNames(node.head)))]
  const registrations = nodes.filter((node) => /^@property\b/.test(node.head))
  const isNeeded = (node: Node) => needed.has(node.head.replace(/^\S+\s+/, ""))

  // For the `var()` check and the editor, every variable. One set only in a rule of the entry's own
  // class is declared without the rule: with it, the class would be one ccss can compose. The
  // values under `@layer properties` stand in for `@property` in old browsers, and declare nothing.
  const plain = settings.filter((s) => !s.classed && s.within[0] !== "@layer properties")
  const names = new Set(plain.map((s) => s.name))
  const others = new Set(settings.filter((s) => s.classed && !names.has(s.name)).map((s) => s.name))
  const reference = [
    ...order,
    ...nest(plain),
    ...registrations.filter((node) => isNeeded(node) || owned(node)),
    ...[...others].map((name) => ({ head: `@property ${name}`, body: [] })),
    ...utilities,
  ]

  // Each of the keyframes once: an entry can import the same ones twice.
  const texts = [...played].map((node) => print([node]))
  const once = [...played].filter((_, i) => texts.lastIndexOf(texts[i]) === i)
  // Inside the page sheet's layer, the entry's layers in their order, so that nothing has to say it
  // there. One the order doesn't name is after those it does, as in the entry.
  const at = ({ within }: Setting) => {
    const [name] = within[0]?.startsWith("@layer") ? layerNames(within[0]) : []
    return name !== undefined && layers.includes(name) ? layers.indexOf(name) : layers.length
  }
  const placed = settings.filter((s) => needed.has(s.name)).sort((a, b) => at(a) - at(b))
  const rest = [...nest(placed), ...once]
  // But for the order of layers in a layer (`@layer theme.a, theme.b;`), which the blocks may not show.
  const inner = layers.some((name) => name.includes(".")) ? [{ head: `@layer ${layers.join(", ")}` }] : []
  // The order of the entry's layers first, by itself: ccss's CSS comes after this sheet and names
  // its own layers then, so they're above Tailwind's, though the app loads Tailwind's own sheet
  // too, and whichever loads first.
  const page = [
    ...(layers.length ? [{ head: `@layer ${layers.join(", ")}` }] : []),
    ...(rest.length ? [{ head: `@layer ${layer}`, body: [...inner, ...rest] }] : []),
    ...registrations.filter(isNeeded),
  ]
  return { reference: print(reference), page: print(page) }
}

/** The layers an `@layer` statement or block names. */
const layerNames = (head: string): string[] => head.slice("@layer".length).split(",").map((name) => name.trim())

/**
 * `css`, a file of the production bundle that has the app's own Tailwind stylesheet too, with the
 * page sheet's part of it (`layer`) written into that one. Both are built from the one entry, so
 * where the app's sets a property under the same selector and conditions, it's to the same value:
 *
 *   - a property goes when that holds of each place the page sheet sets it;
 *   - one the page sheet sets once goes to the app's rule for that place, in the same layer of the
 *     entry's, where Tailwind writes it when the markup needs it;
 *   - the keyframes the app's has go, and the order of the layers, where they're all above it.
 */
export function withoutRepeats(css: string, layer: string): string {
  const open = new RegExp(`@layer\\s+${layer.replace(/\W/g, "\\$&")}\\s*\\{`).exec(css)
  if (!open) return css
  const { nodes, end } = blockFrom(css, open.index + open[0].length)
  let before = css.slice(0, open.index)
  const order = /@layer([^{};]*);\s*$/.exec(before)
  if (order) {
    const above = parse(before.slice(0, order.index)).filter((node) => node.head.startsWith("@layer"))
    const declared = new Set(above.flatMap((node) => layerNames(node.head)))
    if (order[1].split(",").every((name) => declared.has(name.trim()))) before = before.slice(0, order.index)
  }
  const others = before + css.slice(end)
  const rest = parse(others)

  const path = (within: string[]) => within.map((head) => head.replace(/\s*,\s*/g, ",")).join("{")
  // A place but for its layers: the app's are other ones, unless the entry names them.
  const place = (within: string[]) => path(within.filter((head) => !head.startsWith("@layer")))
  const visit = (list: Node[], within: string[], see: (name: string, within: string[]) => void): void => {
    for (const { head, body } of list) {
      if (body) visit(body, [...within, head], see)
      else if (head.startsWith("--")) see(mentions(head)[0], within)
    }
  }
  const set = new Set<string>()
  visit(rest, [], (name, within) => set.add(`${name} ${place(within)}`))
  const kept = new Set<string>()
  const times = new Map<string, number>()
  visit(nodes, [], (name, within) => {
    if (!set.has(`${name} ${place(within)}`)) kept.add(name)
    times.set(name, (times.get(name) ?? 0) + 1)
  })

  /** Where each of the app's rules ends, by its path; the last of those with one path. */
  const ends = new Map<string, number>()
  const find = (list: Node[], within: string[]): void => {
    for (const node of list) {
      if (!node.body || isDefinition(node)) continue
      const at = [...within, node.head]
      if (isStyleRule(node)) ends.set(path(at), node.end!)
      else find(node.body, at)
    }
  }
  find(rest, [])
  const added = new Map<number, Node[]>()
  const heads = new Set(rest.map((node) => node.head))
  const left = (list: Node[], within: string[]): Node[] =>
    list.flatMap((node) => {
      if (!node.body) {
        const name = mentions(node.head)[0]
        if (!node.head.startsWith("--")) return [node]
        if (!kept.has(name)) return []
        const at = times.get(name) === 1 ? ends.get(path(within)) : undefined
        if (at === undefined) return [node]
        added.set(at, [...(added.get(at) ?? []), node])
        return []
      }
      if (isDefinition(node)) return heads.has(node.head) ? [] : [node]
      const body = left(node.body, [...within, node.head])
      return body.some((inner) => inner.body || !inner.head.startsWith("@")) ? [{ head: node.head, body }] : []
    })
  const block = left(nodes, [])
  const own = block.some((node) => node.body) ? `${open[0]}${compact(block)}}` : ""

  let out = ""
  let from = 0
  const inserts = [...added].map(([at, list]): [number, string] => {
    const last = others.slice(0, at).trimEnd().slice(-1)
    return [at, (last === "{" || last === ";" ? "" : ";") + compact(list)]
  })
  for (const [at, text] of [...inserts, [before.length, own] as [number, string]].sort(([a], [b]) => a - b)) {
    out += others.slice(from, at) + text
    from = at
  }
  return out + others.slice(from)
}

function compact(nodes: Node[]): string {
  return nodes.map(({ head, body }, i) => head + (body ? `{${compact(body)}}` : i < nodes.length - 1 ? ";" : "")).join("")
}

// ── the app's Tailwind ────────────────────────────────────────────────────────

/**
 * Where a generator's sheets go, for the `ccss.json` in `folder`: in the plugin's default cache
 * under the nearest `node_modules` above. The compiler and the language server work out the same
 * path from the `ccss.json` alone (`generated_path` in the compiler's `references.rs`), so the
 * plugin's `cacheDir` option doesn't move it.
 */
export function generatedFolder(folder: string): string {
  let modules = join(folder, "node_modules")
  for (let dir = folder; dirname(dir) !== dir; dir = dirname(dir)) {
    if (existsSync(join(dir, "node_modules"))) {
      modules = join(dir, "node_modules")
      break
    }
  }
  return join(modules, ".cache", "vite-plugin-ccss", "generated")
}

/** The folder of the package `name` as Node finds it from `folder`, links followed. */
function packageFolder(folder: string, name: string): string | null {
  for (let dir = folder; ; dir = dirname(dir)) {
    const found = join(dir, "node_modules", name)
    if (existsSync(join(found, "package.json"))) return realpathSync(found)
    if (dirname(dir) === dir) return null
  }
}

/** The part of `@tailwindcss/node` used here: Tailwind's compiler, with Node finding its imports. */
interface TailwindNode {
  compile(
    css: string,
    options: { base: string; from: string; onDependency: (path: string) => void },
  ): Promise<{ build(candidates: string[]): string }>
  /**
   * The entry as Tailwind's own editor extension and its Prettier plugin read it. Not a stable part of
   * Tailwind, by its name: where it's gone, the editor completes no utilities, and nothing else changes.
   */
  __unstable__loadDesignSystem?(css: string, options: { base: string }): Promise<DesignSystem>
}

interface DesignSystem {
  getClassList(): [name: string, about: { modifiers: string[] }][]
  getVariants(): { name: string; values: string[]; isArbitrary: boolean; hasDash: boolean }[]
  /** The CSS of each class, null for one that isn't Tailwind's. */
  candidatesToCss(classes: string[]): (string | null)[]
}

/**
 * The app's own `@tailwindcss/node`: a dependency of the package that runs Tailwind in the app's
 * build (`@tailwindcss/vite` and the like), or one the app names itself.
 */
async function tailwindFrom(folder: string): Promise<{ node: TailwindNode; version: string }> {
  const name = "@tailwindcss/node"
  let found = packageFolder(folder, name)
  for (const host of ["@tailwindcss/vite", "@tailwindcss/postcss", "@tailwindcss/cli"]) {
    const at = found ? null : packageFolder(folder, host)
    if (at) found = packageFolder(at, name)
  }
  if (!found) {
    throw new Error(
      `Tailwind 4 isn't installed where ${folder} can find it: add @tailwindcss/vite, or ${name} alone, to the app`,
    )
  }
  const manifest = JSON.parse(readFileSync(join(found, "package.json"), "utf-8"))
  if (!String(manifest.version).startsWith("4.")) {
    throw new Error(`${name} is at ${manifest.version}, and the generator reads Tailwind 4's`)
  }
  // The same module @tailwindcss/vite imports, so the app loads Tailwind once.
  const main = manifest.exports?.["."]?.import ?? manifest.main
  return { node: await import(pathToFileURL(join(found, main)).href), version: manifest.version }
}

/** The app's Tailwind entry, compiled. */
interface Compiled {
  build(candidates: string[]): string
  /** See {@link ownRules}. */
  own: Map<string, string[]>
  /** Every custom property the entry's CSS names: Tailwind writes a theme variable only when asked. */
  variables: string[]
  version: string
}

/**
 * The rules with a class and the `@property` registrations the entry writes itself, printed, by
 * their heads. Built with nothing asked for, it has those and the utilities it safelists
 * (`@source inline("p-4")`), which aren't its own: under a variant that changes nothing
 * (`[&]:p-4`), Tailwind writes one's declarations again.
 */
function ownRules(build: (candidates: string[]) => string, prefix: string | undefined): Map<string, string[]> {
  const named = (list: Node[]): Node[] =>
    list.flatMap((node) => {
      if (/^@property\b/.test(node.head) || (isStyleRule(node) && classesOf(node.head).length)) return [node]
      return node.body && !isDefinition(node) ? named(node.body) : []
    })
  const start = prefix ? `${prefix}:` : ""
  const again = (name: string) => `${start}[&]:${name.slice(start.length)}`
  const found = named(parse(build([])))
  const names = found.filter(isStyleRule).flatMap((node) => classesOf(node.head))
  const twice = new Set<string>()
  if (names.length) {
    for (const node of named(parse(build(names.filter((name) => name.startsWith(start)).map(again))))) {
      for (const name of classesOf(node.head)) twice.add(`${name} ${print(node.body!)}`)
    }
  }
  const own = new Map<string, string[]>()
  for (const node of found) {
    const isMadeAgain = (name: string) => twice.has(`${again(name)} ${print(node.body!)}`)
    if (isStyleRule(node) && classesOf(node.head).some(isMadeAgain)) continue
    own.set(node.head, [...(own.get(node.head) ?? []), print([node])])
  }
  return own
}

/** The prefix the entry gives Tailwind's names: the `tw` of `@import "tailwindcss" prefix(tw)`. */
const prefixOf = (css: string): string | undefined => /\bprefix\(\s*([a-z]+)\s*\)/.exec(css)?.[1]

/**
 * The names a design system has, as the language server reads them (the compiler's `names.rs`): the
 * variants without their `:`, one that takes a value of the author's up to its bracket (`data-[`), and
 * the utilities, in Tailwind's order, with those that take the same modifiers together.
 */
function namesOf(design: DesignSystem, prefix: string | undefined) {
  const variants = design.getVariants().flatMap(({ name, values, isArbitrary, hasDash }) => {
    const start = hasDash ? `${name}-` : name
    return [isArbitrary ? `${start}[` : name, ...values.map((value) => start + value)]
  })
  // Tailwind lists some that make nothing (`group-group`), and ccss can't compose one that makes a
  // `@starting-style`.
  const used = variants.map((name) => `${prefix ? `${prefix}:` : ""}${name}:flex`)
  const made = design.candidatesToCss(used)
  const groups = new Map<string, { modifiers: string[]; names: string[] }>()
  for (const [name, { modifiers }] of design.getClassList()) {
    const key = modifiers.join(" ")
    const group = groups.get(key) ?? { modifiers, names: [] }
    groups.set(key, group)
    group.names.push(name)
  }
  return {
    variants: variants.filter((name, i) => name.endsWith("[") || (made[i] && !made[i].includes("@starting-style"))),
    utilities: [...groups.values()],
  }
}

/** Compile `entry`; `files` gets it and each file it imports, as far as Tailwind read them. */
async function compileEntry(entry: string, files: Set<string>): Promise<Compiled> {
  files.add(entry)
  const css = readFileSync(entry, "utf-8")
  const base = dirname(entry)
  const { node, version } = await tailwindFrom(base)
  const { build } = await node.compile(css, { base, from: entry, onDependency: (path) => files.add(path) })
  const prefix = prefixOf(css)
  const own = ownRules(build, prefix)
  const text = [css]
  for (const file of files) if (file !== entry && file.endsWith(".css")) text.push(readFileSync(file, "utf-8"))
  const variables = new Set(text.flatMap(mentions))
  // `@import "tailwindcss" prefix(tw)` names them `--tw-…` on the page.
  if (prefix) for (const name of [...variables]) variables.add(`--${prefix}-${name.slice(2)}`)
  return { build, own, variables: [...variables], version }
}

/**
 * Tailwind's error as a diagnostic, `<path>:<line>:<column>: <message>`. It says the place of a
 * syntax error itself. Any other quotes what it's about (`Cannot apply unknown utility class
 * \`nope\``), so its place is where that's first written, in the entry or a file it imports.
 */
function located(error: unknown, entry: string, files: Iterable<string>): string {
  const message = (error instanceof Error ? error.message : String(error)).trim()
  if (/^[^\n]*?:\d+:\d+: /.test(message)) return message
  for (const [, , quoted] of message.matchAll(/(?<!\w)([`'])(.+?)\1/g)) {
    for (const file of files) {
      const text = file.endsWith(".css") && existsSync(file) ? readFileSync(file, "utf-8") : ""
      const at = text.indexOf(quoted)
      if (at < 0) continue
      const before = text.slice(0, at).split("\n")
      return `${file}:${before.length}:${Array.from(before[before.length - 1]).length + 1}: ${message}`
    }
  }
  return `${entry}: ${message}`
}

/**
 * The project's Tailwind generator: keeps the entry compiled, and what each `.ccss` file asks for,
 * so a save asks Tailwind only when what the project composes or reads has changed.
 */
export class TailwindGenerator {
  private compiled: Promise<Compiled> | null = null
  /** The entry and each file it imports, as of its last compile, failed or not. */
  private readonly files = new Set<string>()
  private failed = false
  private readonly sources = new Map<string, Asked>()
  /** What {@link last} was made for. */
  private lastAsked = ""
  private last: Sheets | null = null

  constructor(
    /** The app's Tailwind CSS file. */
    readonly entry: string,
    private readonly layer: string,
  ) {}

  /** Whether the sheets are made from `file`: the entry, or a file it imports. */
  isFrom(file: string): boolean {
    return file === this.entry || this.files.has(file)
  }

  /** Compile the entry again at the next {@link sheets}: it, or a file it imports, has changed. */
  refresh(): void {
    this.compiled = null
    this.last = null
    this.failed = false
  }

  /** The entry and each file it imports, once it has been compiled. */
  imports(): string[] {
    return [...this.files]
  }

  /**
   * Note what the project's `.ccss` files ask for: each of `files` not noted yet, read from disk,
   * and `saved`, whose text is new. One that's gone asks for nothing.
   */
  note(files: string[], saved?: { file: string; source: string }): void {
    for (const file of this.sources.keys()) if (!existsSync(file)) this.sources.delete(file)
    for (const file of files) {
      if (!this.sources.has(file) && existsSync(file)) this.sources.set(file, asked(readFileSync(file, "utf-8")))
    }
    if (!saved) return
    this.sources.set(saved.file, asked(saved.source))
    // An entry that failed may compile now: what it lacked can have been installed or written.
    if (this.failed) this.refresh()
  }

  /**
   * The names Tailwind has for the entry, as the text of the file the language server reads; null where
   * `written`, that file's text as it stands, is for the same entry, imports and Tailwind, or this
   * Tailwind doesn't say. Making it takes Tailwind some 150 ms. Asked after {@link sheets}, which finds
   * the files the entry imports.
   */
  async names(written: string | null): Promise<string | null> {
    const base = dirname(this.entry)
    const { node, version } = await tailwindFrom(base)
    if (!node.__unstable__loadDesignSystem) return null
    // The 1 is the file's form: another one is written over it, whatever it's for.
    const made = createHash("sha1").update(`1 ${version}`)
    for (const file of this.files) made.update(`\0${file}\0`).update(readFileSync(file))
    const from = made.digest("hex")
    if (written?.startsWith(`{"from":"${from}"`)) return null
    const css = readFileSync(this.entry, "utf-8")
    const prefix = prefixOf(css)
    const design = await node.__unstable__loadDesignSystem(css, { base })
    return JSON.stringify({ from, prefix, ...namesOf(design, prefix) })
  }

  /** The sheets for what the noted files ask for. Rejects with a diagnostic when the entry doesn't compile. */
  async sheets(): Promise<Sheets> {
    let compiled: Compiled
    try {
      if (!this.compiled) {
        this.files.clear()
        this.compiled = compileEntry(this.entry, this.files)
      }
      compiled = await this.compiled
    } catch (e) {
      this.failed = true
      throw new Error(located(e, this.entry, this.files))
    }
    const all = [...this.sources.values()]
    const union = (key: keyof Asked) => [...new Set(all.flatMap((a) => a[key]))].sort()
    const want: Asked = { composed: union("composed"), reads: union("reads") }
    const key = JSON.stringify(want)
    if (this.last && this.lastAsked === key) return this.last
    const built = compiled.build([...compiled.variables, ...want.reads, ...want.composed])
    const { reference, page } = split(built, compiled.own, want, this.layer)
    const from = `Made by vite-plugin-ccss from ${basename(this.entry)} with Tailwind ${compiled.version}`
    this.lastAsked = key
    this.last = {
      reference: `/* ${from}: the utilities the project composes, and its variables.\n   ccss reads it and never writes it out. */\n${reference}`,
      page: `/* ${from}: what the project's utilities and var()s need on the page. */\n${page}`,
    }
    return this.last
  }
}
