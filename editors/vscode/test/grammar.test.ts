// The TextMate grammar, run by VS Code's own engine. It has to call every name in a file what
// lang-ccss's parser calls it, which reads the file whole where TextMate goes line by line.
import { readFileSync, readdirSync, statSync } from "node:fs"
import { createRequire } from "node:module"
import { delimiter, join, relative, resolve } from "node:path"
import { describe, expect, it } from "vitest"
import oniguruma from "vscode-oniguruma"
import textmate, { type IGrammar } from "vscode-textmate"
import { parser } from "../../../packages/lang-ccss/src/parser.js"

const repo = resolve(__dirname, "../../..")
const grammar = await load()

async function load(): Promise<IGrammar> {
  const wasm = readFileSync(createRequire(import.meta.url).resolve("vscode-oniguruma/release/onig.wasm"))
  await oniguruma.loadWASM(wasm.buffer.slice(wasm.byteOffset, wasm.byteOffset + wasm.byteLength))
  const file = join(__dirname, "../syntaxes/ccss.tmLanguage.json")
  const registry = new textmate.Registry({
    onigLib: Promise.resolve({
      createOnigScanner: (patterns) => new oniguruma.OnigScanner(patterns),
      createOnigString: (text) => new oniguruma.OnigString(text),
    }),
    loadGrammar: async () => textmate.parseRawGrammar(readFileSync(file, "utf8"), file),
  })
  return (await registry.loadGrammar("source.css.ccss"))!
}

/** Each token of `src` that isn't space: its place and its scopes, but the file's and `meta` ones. */
function tokens(src: string): { from: number; to: number; scopes: string[] }[] {
  const out = []
  let state = textmate.INITIAL
  let at = 0
  for (const line of src.split("\n")) {
    const read = grammar.tokenizeLine(line, state)
    state = read.ruleStack
    for (const t of read.tokens) {
      const scopes = t.scopes.filter((s) => !/^(source|meta)\b/.test(s))
      if (line.slice(t.startIndex, t.endIndex).trim()) out.push({ from: at + t.startIndex, to: at + Math.min(t.endIndex, line.length), scopes })
    }
    at += line.length + 1
  }
  return out
}

/** What each text in `src` is called: `{ card: "entity.other.attribute-name.class.css" }`. */
const scopes = (src: string) => Object.fromEntries(tokens(src).map((t) => [src.slice(t.from, t.to), t.scopes.at(-1)]))

// What the names are, in each grammar's words.
const IN_TEXTMATE: [scope: string, kind: string][] = [
  ["comment.", "comment"],
  ["string.quoted.", "string"],
  ["entity.other.attribute-name.class.", "class"],
  ["entity.other.attribute-name.id.", "id"],
  ["entity.other.attribute-name.css", "attribute"],
  ["entity.name.tag.css", "tag"],
  ["support.type.property-name.css", "property"],
  ["variable.css", "variable"],
  ["variable.parameter.keyframe-list.", "keyframes"],
  ["constant.other.color.", "color"],
  ["entity.name.type.variant.", "variant"],
  ["variable.other.enummember.option.", "option"],
  ["variable.other.enummember.theme-variant.", "theme variant"],
]
const IN_LEZER: Record<string, string> = {
  Comment: "comment",
  LineComment: "comment",
  StringLiteral: "string",
  ClassName: "class",
  ComposeToken: "class",
  IdName: "id",
  AttributeName: "attribute",
  TagName: "tag",
  PropertyName: "property",
  InjectProperty: "property",
  VariableName: "variable",
  KeyframeName: "keyframes",
  ColorLiteral: "color",
  VariantName: "variant",
  VariantOptionName: "option",
  ThemeVariant: "theme variant",
}
function byTextMate(src: string): string[] {
  const kinds = Array<string>(src.length).fill("")
  for (const { from, to, scopes } of tokens(src)) {
    // A class's `.` isn't part of its name.
    if (scopes[0]?.includes(".class.") && scopes.at(-1)?.startsWith("punctuation.")) continue
    kinds.fill(IN_TEXTMATE.find(([scope]) => scopes[0]?.startsWith(scope))?.[1] ?? "", from, to)
  }
  return kinds
}

function byLezer(src: string): string[] {
  const kinds = Array<string>(src.length).fill("")
  parser.parse(src).iterate({
    enter({ name, from, to }: { name: string; from: number; to: number }) {
      // It has the `tab` of `::part(tab)` as a tag.
      if (name === "TagSelector" && src.slice(0, from).endsWith("::part(")) return false
      if (IN_LEZER[name]) kinds.fill(IN_LEZER[name], from, to)
    },
  })
  return kinds
}

function walk(dir: string): string[] {
  return readdirSync(dir).filter((name) => name !== "node_modules").flatMap((name) => {
    const path = join(dir, name)
    return statSync(path).isDirectory() ? walk(path) : name.endsWith(".ccss") ? [path] : []
  })
}

describe("names each thing as lang-ccss does", () => {
  // The files its corpus test reads, and tree-sitter-ccss's: an app's too, in CCSS_CORPUS.
  const files = [
    ...["packages/lang-ccss/test/fixtures", "compiler/tests/fixtures/last-semicolon"].flatMap((dir) => walk(join(repo, dir))),
    ...["compiler/src/example.ccss", "tree-sitter-ccss/example.ccss"].map((file) => join(repo, file)),
    ...(process.env.CCSS_CORPUS ?? "").split(delimiter).filter(Boolean).flatMap(walk),
  ]
  it.each(files.map((file) => [relative(repo, file), file]))("%s", (_, file) => {
    const src = readFileSync(file, "utf8")
    const [ours, theirs] = [byTextMate(src), byLezer(src)]
    const differs = [...src].length === src.length ? ours.findIndex((kind, i) => kind !== theirs[i] && /\S/.test(src[i])) : -1
    if (differs >= 0) expect.fail(`line ${src.slice(0, differs).split("\n").length}: ${JSON.stringify(src.slice(differs - 20, differs) + "⟪" + src.slice(differs, differs + 20))}: ${ours[differs] || "nothing"}, where lang-ccss has ${theirs[differs] || "nothing"}`)
  })
})

describe("scopes", () => {
  it("has a kind of its own for each part of a component", () => {
    const src = `.button {
  @compose { hover:bg-red-500; w-1/2 }
  @inject { border-radius; }
  @variants {
    intent { quiet { opacity: 0.5; } }
    @compound { size[big] { gap: 0 } }
  }
}`
    expect(scopes(src)).toMatchObject({
      button: "entity.other.attribute-name.class.css",
      compose: "keyword.control.at-rule.compose.ccss",
      "hover:bg-red-500": "entity.other.attribute-name.class.css",
      "w-1/2": "entity.other.attribute-name.class.css",
      "border-radius": "support.type.property-name.css",
      intent: "entity.name.type.variant.ccss",
      quiet: "variable.other.enummember.option.ccss",
      opacity: "support.type.property-name.css",
      size: "entity.name.type.variant.ccss",
      big: "variable.other.enummember.option.ccss",
    })
  })
  it("has a theme's axis, its variant and its tokens", () => {
    expect(scopes("@palette[dark] { --bg: #111; }\n@constants[radii] { --r: 2px }")).toMatchObject({
      palette: "keyword.control.at-rule.theme.ccss",
      dark: "variable.other.enummember.theme-variant.ccss",
      "--bg": "variable.css",
      constants: "keyword.control.at-rule.constants.ccss",
      radii: "entity.name.type.axis.ccss",
      px: "keyword.other.unit.css",
    })
  })
  it("has what a condition is made of", () => {
    expect(scopes("@container panel (width > 20rem) and style(--tone: calm) {}")).toMatchObject({
      panel: "support.constant.media.css",
      width: "support.type.property-name.media.css",
      ">": "keyword.operator.comparison.css",
      and: "keyword.operator.logical.css",
      style: "support.function.misc.css",
      "--tone": "variable.css",
      calm: "support.constant.property-value.css",
    })
  })
  it("tells a nested rule from a declaration, on one line or several", () => {
    const src = ".a {\n  a:hover,\n  li:not(.b),\n  p {\n    margin: 0;\n  }\n  transition: opacity 1s,\n    color 1s;\n  b:focus { gap: 0 }\n}"
    expect(scopes(src)).toMatchObject({
      a: "entity.name.tag.css",
      hover: "entity.other.attribute-name.pseudo-class.css",
      li: "entity.name.tag.css",
      p: "entity.name.tag.css",
      margin: "support.type.property-name.css",
      transition: "support.type.property-name.css",
      opacity: "support.constant.property-value.css",
      color: "support.constant.property-value.css",
      focus: "entity.other.attribute-name.pseudo-class.css",
      gap: "support.type.property-name.css",
    })
  })
  it("reads a string on past a line's end that's escaped, and no further than one that isn't", () => {
    expect(scopes(`.a { content: "x\\\ny // z"; color: red }`)).toMatchObject({ "y // z": "string.quoted.double.css", red: "support.constant.property-value.css" })
    expect(scopes(`.a { content: "x\n  color: red }`)).toMatchObject({ color: "support.type.property-name.css" })
  })
})

describe("a line half typed leaves the ones after it as they were", () => {
  const rest = "  color: var(--ink);\n  .icon { gap: 1px }\n  @compose { row }\n}\n.next { margin: 0 }"
  const scopesOfRest = (typed: string) => {
    const src = `.a {\n  ${typed}\n${rest}`
    return tokens(src).filter((t) => t.from >= src.length - rest.length).map((t) => `${src.slice(t.from, t.to)}: ${t.scopes.join(" ")}`)
  }
  it.each([
    "f", "fill", "fill:", "fill: r", "fill: var(", "fill: var(--in", "fill: calc((1px + ", 'content: "x', "--", "--x", "--x:",
    ".ic", "&", "&:ho", "& >", "a:hover", "li, ", "[data-", ":not(.b", "@", "@com", "@compose", "@media", "@media (width", "@layer ba", "@layer base",
  ])("%s", (typed) => {
    expect(scopesOfRest(typed)).toEqual(scopesOfRest(""))
  })
})
