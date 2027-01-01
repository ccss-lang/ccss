import { afterEach, describe, expect, it, vi } from "vitest"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, unlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import { ccss } from "./index.js"
import { TailwindGenerator, asked, generatedFolder, split, withoutRepeats } from "./tailwind.js"

const write = (path: string, text: string) => {
  mkdirSync(dirname(path), { recursive: true })
  writeFileSync(path, text)
}

/**
 * A stand-in for the app's @tailwindcss/node, whose output has the shape Tailwind 4.3.3's has: a
 * theme variable only when something asks for it, the entry's own rules, then the utilities asked
 * for, those of a variant together under its at-rule, then the registrations and keyframes. It
 * leaves a file beside itself when it's imported.
 */
const STAND_IN = `
import { existsSync, readFileSync, writeFileSync } from "node:fs"
import { join } from "node:path"
writeFileSync(new URL("./imported", import.meta.url), "")
const THEME = { "--spacing": "0.25rem", "--color-brand": "var(--brand)", "--color-red": "red", "--animate-spin": "spin 1s linear infinite" }
const PLAIN = {
  "p-2": ".p-2 {\\n    padding: calc(var(--spacing) * 2);\\n  }",
  "p-4": ".p-4 {\\n    padding: calc(var(--spacing) * 4);\\n  }",
  "text-brand": ".text-brand {\\n    color: var(--color-brand);\\n  }",
  "animate-spin": ".animate-spin {\\n    animation: var(--animate-spin);\\n  }",
  "shadow": ".shadow {\\n    --tw-shadow: 0 1px 2px var(--tw-shadow-color, black);\\n    box-shadow: var(--tw-shadow);\\n  }",
}
const HOVER = { "hover:p-4": ".hover\\\\:p-4:hover {\\n      padding: calc(var(--spacing) * 4);\\n    }" }
export async function compile(css, { base, onDependency }) {
  const utility = /@utility tab { ([^}]*) }/.exec(css)
  if (utility) PLAIN.tab = ".tab {\\n    " + utility[1] + "\\n  }"
  let own = ""
  const read = (text) => {
    for (const [, path] of text.matchAll(/@import "(\\.[^"]+)";/g)) {
      if (!existsSync(join(base, path))) throw new Error("Can't resolve '" + path + "' in '" + base + "'")
      onDependency(join(base, path))
      read(readFileSync(join(base, path), "utf-8"))
    }
    const applied = /@apply ([\\w-]+);/.exec(text)
    if (applied && !PLAIN[applied[1]]) throw new Error("Cannot apply unknown utility class \`" + applied[1] + "\`")
    own += text.replace(/@(import|source) [^;]*;|@utility [^}]*}/g, "").trim() + "\\n"
  }
  read(css)
  const all = new Set([...css.matchAll(/@source inline\\("([^"]+)"\\)/g)].map((m) => m[1]))
  return {
    build(candidates) {
      for (const c of candidates) all.add(c)
      const plain = Object.keys(PLAIN).filter((c) => all.has(c)).map((c) => PLAIN[c])
      const again = Object.keys(PLAIN).filter((c) => all.has("[&]:" + c))
      plain.push(...again.map((c) => PLAIN[c].replace("." + c, () => ".\\\\[\\\\&\\\\]\\\\:" + c)))
      const hover = Object.keys(HOVER).filter((c) => all.has(c)).map((c) => HOVER[c])
      const rules = plain.join("\\n  ") + (hover.length ? "\\n  @media (hover: hover) {\\n    " + hover.join("\\n    ") + "\\n  }" : "")
      const theme = Object.keys(THEME).filter((v) => all.has(v) || (rules + own).includes("var(" + v))
      return [
        "/*! tailwindcss v4.3.3 | MIT License | https://tailwindcss.com */",
        "@layer properties;",
        "@layer theme, base, components, utilities;",
        "@layer theme {\\n  :root, :host {\\n" + theme.map((v) => "    " + v + ": " + THEME[v] + ";\\n").join("") + "  }\\n}",
        "@layer utilities {\\n  " + rules + "\\n}",
        own,
        all.has("shadow") ? '@property --tw-shadow {\\n  syntax: "*";\\n  inherits: false;\\n}\\n@property --tw-shadow-color {\\n  syntax: "*";\\n  inherits: false;\\n}' : "",
        all.has("animate-spin") ? "@keyframes spin {\\n  to {\\n    transform: rotate(360deg);\\n  }\\n}" : "",
      ].join("\\n")
    },
  }
}
export async function __unstable__loadDesignSystem(css) {
  writeFileSync(new URL("./designed", import.meta.url), "")
  const prefix = /prefix\\((\\w+)\\)/.exec(css) ? "tw:" : ""
  const list = [["p-2", []], ["text-brand", ["50"]], ["p-4", []], ["animate-spin", []], ["text-red", ["50"]]]
  if (css.includes("@utility tab")) list.push(["tab", []])
  return {
    getClassList: () => list.map(([name, modifiers]) => [name, { modifiers }]),
    getVariants: () => [
      { name: "hover", values: [], isArbitrary: false, hasDash: true },
      { name: "group", values: ["group", "hover"], isArbitrary: true, hasDash: true },
      { name: "@", values: ["sm"], isArbitrary: true, hasDash: false },
      { name: "starting", values: [], isArbitrary: false, hasDash: true },
    ],
    candidatesToCss: (classes) =>
      classes.map((c) => {
        if (!c.startsWith(prefix) || c.includes("group-group") || c.includes("[")) return null
        return c.includes("starting:") ? "@starting-style { ." + c + " {} }" : "." + c + " {}"
      }),
  }
}
`

const ENTRY = `@import "tailwindcss";
:root { --brand: blue; }
.dark { --brand: navy; --only-dark: 1px; }
.card { padding: 1px; }
/* --color-red --color-brand --spacing */
`

/** An app with an entry and the stand-in, in a folder of its own. */
function app(files: Record<string, string> = {}, version: string | null = "4.3.3"): string {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "ccss-tailwind-")))
  write(join(dir, "src/app.css"), ENTRY)
  mkdirSync(join(dir, "node_modules"))
  if (version) {
    const at = join(dir, "node_modules/@tailwindcss/node")
    const manifest = { name: "@tailwindcss/node", version, exports: { ".": { import: "./index.mjs" } } }
    write(join(at, "package.json"), JSON.stringify(manifest))
    write(join(at, "index.mjs"), STAND_IN)
  }
  for (const [path, text] of Object.entries(files)) write(join(dir, path), text)
  return dir
}

const flat = (css: string) => css.replace(/\s+/g, " ")

describe("what a .ccss file asks a generator for", () => {
  it("is each class @compose names and each property var() reads", () => {
    const { composed, reads } = asked(
      `.a { @compose { p-2; hover:bg-brand/20; w-[calc(1px+2px)];\n content-['x_y'] } color: var(--one); &:hover { @compose { p-2; m-1; } width: var( --two , var(--three)); } }`,
    )
    expect(composed).toEqual(["p-2", "hover:bg-brand/20", "w-[calc(1px+2px)]", "content-['x_y']", "m-1"])
    expect(reads).toEqual(["--one", "--two", "--three"])
  })

  it("leaves comments out, by ccss's rule for each kind", () => {
    const { composed, reads } = asked(
      `.a { @compose { p-2; /* p-3; } */ // p-4; }\n p-5; }\n // var(--no)\n background: url(http://x/y.png) var(--yes); content: "/* var(--in-a-string)"; }`,
    )
    expect(composed).toEqual(["p-2", "p-5"])
    expect(reads).toEqual(["--yes", "--in-a-string"])
  })
})

describe("the names the editor completes", () => {
  const generator = async (dir: string) => {
    const made = new TailwindGenerator(join(dir, "src/app.css"), "base.tailwind")
    await made.sheets()
    return made
  }

  it("are the variants that make something ccss can compose, and the utilities, by the modifiers they take", async () => {
    const { from, ...names } = JSON.parse((await (await generator(app())).names(null))!)
    expect(from).toMatch(/^[0-9a-f]{40}$/)
    expect(names).toEqual({
      variants: ["hover", "group-[", "group-hover", "@[", "@sm"],
      utilities: [
        { modifiers: [], names: ["p-2", "p-4", "animate-spin"] },
        { modifiers: ["50"], names: ["text-brand", "text-red"] },
      ],
    })
  })

  it("have the prefix the entry gives them", async () => {
    const dir = app({ "src/app.css": '@import "tailwindcss" prefix(tw);\n' })
    const { prefix, variants } = JSON.parse((await (await generator(dir)).names(null))!)
    expect([prefix, variants.length]).toEqual(["tw", 5])
  })

  it("are made again only for another entry, import or Tailwind", async () => {
    const dir = app({ "src/theme.css": "@theme { --a: 1px; }\n", "src/app.css": '@import "./theme.css";\n' })
    const first = (await (await generator(dir)).names(null))!
    expect(await (await generator(dir)).names(first)).toBeNull()
    write(join(dir, "src/theme.css"), "@theme { --a: 2px; }\n")
    const second = await (await generator(dir)).names(first)
    expect(second).not.toBeNull()
    write(join(dir, "src/app.css"), '@import "./theme.css";\n@utility tab { tab-size: 4; }\n')
    expect(await (await generator(dir)).names(second)).toContain('"tab"')
    const third = (await (await generator(dir)).names(second))!
    const manifest = join(dir, "node_modules/@tailwindcss/node/package.json")
    write(manifest, readFileSync(manifest, "utf-8").replace("4.3.3", "4.4.0"))
    expect(await (await generator(dir)).names(third)).not.toBeNull()
  })

  it("are none where Tailwind doesn't say them", async () => {
    const dir = app()
    const at = join(dir, "node_modules/@tailwindcss/node/index.mjs")
    write(at, readFileSync(at, "utf-8").replace("__unstable__loadDesignSystem", "renamed"))
    expect(await (await generator(dir)).names(null)).toBeNull()
  })
})

describe("the two sheets", () => {
  const of = async (source: string, dir = app()) => {
    const generator = new TailwindGenerator(join(dir, "src/app.css"), "base.tailwind")
    generator.note([], { file: join(dir, "src/x.ccss"), source })
    return generator.sheets()
  }

  it("the reference has the composed utilities, in their at-rules, and every variable", async () => {
    const { reference } = await of(".x { @compose { p-2; hover:p-4; } }")
    const text = flat(reference)
    expect(text).toContain("@layer utilities { .p-2 { padding: calc(var(--spacing) * 2); } @media (hover: hover) { .hover\\:p-4:hover {")
    expect(text).toContain("--color-red: red;")
    expect(text).toContain(":root { --brand: blue; }")
    // Declared for the var() check, without the rule, whose class ccss could then compose.
    expect(text).toContain("@property --only-dark { }")
    expect(text).not.toContain(".dark")
  })

  it("the page sheet has what those need, and what var() reads, and nothing else", async () => {
    const { page } = await of(".x { @compose { text-brand; animate-spin; shadow; } }")
    const text = flat(page)
    // Through --color-brand, each value of --brand, where the entry sets it.
    expect(text).toContain("--color-brand: var(--brand);")
    expect(text).toContain(":root { --brand: blue; } .dark { --brand: navy; }")
    expect(text).toContain("@keyframes spin")
    expect(text).toContain("@property --tw-shadow {")
    // What a utility's rule sets for itself (--tw-shadow) isn't a setting.
    const none = ["--color-red", "--only-dark", "--spacing", "padding", ".text-brand", ".shadow", "--tw-shadow:"]
    for (const no of none) expect(text).not.toContain(no)
    expect(flat((await of(".x { color: var(--color-red); }")).page)).toContain("--color-red: red;")
  })

  it("the page sheet orders the entry's layers first, then has its own rules in the app's", async () => {
    const statement = "@layer properties, theme, base, components, utilities;"
    const { page } = await of(".x { @compose { p-2; } }")
    expect(flat(page).replace(/^\/\*.*?\*\/ /, "")).toMatch(
      new RegExp(`^${statement} @layer base\\.tailwind { @layer theme`),
    )
    // With nothing composed, the order alone.
    expect(flat((await of("")).page).replace(/^\/\*.*?\*\/ /, "").trim()).toBe(statement)
  })

  it("the page sheet has the layers' blocks in the layers' order", () => {
    const built = "@layer theme, base;\n@layer base {\n  :root {\n    --b: var(--t);\n  }\n}\n@layer theme {\n  :root {\n    --t: 1px;\n  }\n}\n"
    const { page } = split(built, new Map(), { composed: [], reads: ["--b"] }, "tailwind")
    expect(flat(page)).toBe(
      "@layer theme, base; @layer tailwind { @layer theme { :root { --t: 1px; } } @layer base { :root { --b: var(--t); } } } ",
    )
  })

  it("a class of the entry's own isn't a utility, nor is a name Tailwind doesn't know", async () => {
    const { reference } = await of(".x { @compose { card; nope-3; } }")
    expect(reference).not.toMatch(/\.card|nope/)
  })

  it("a utility the entry safelists is one, beside a class of the entry's own named the same", async () => {
    const dir = app({ "src/app.css": '@import "tailwindcss";\n@source inline("p-2");\n.p-2 { --own: 1px; }\n.card { top: 0; }\n' })
    const { reference } = await of(".x { @compose { p-2; card; } }", dir)
    const text = flat(reference)
    expect(text).toContain("@layer utilities { .p-2 { padding: calc(var(--spacing) * 2); } }")
    expect(text).toContain("@property --own { }")
    expect(text.match(/\.p-2/g)).toHaveLength(1)
    expect(text).not.toContain(".card")
  })

  it("a utility no longer composed is left out, though Tailwind goes on writing it", () => {
    const built = "@layer utilities {\n  .p-2 {\n    padding: 2px;\n  }\n  .p-4 {\n    padding: 4px;\n  }\n}\n"
    const { reference } = split(built, new Map(), { composed: ["p-4"], reads: [] }, "tailwind")
    expect(flat(reference)).toBe("@layer utilities { .p-4 { padding: 4px; } } ")
  })
})

describe("the page sheet in a file with the app's own Tailwind stylesheet", () => {
  const app = "@layer theme{:root,:host{--spacing:4px;--font:a}}@layer base{:root{--brand:blue}.dark{--brand:navy}}"
  const page = (body: string) => `@layer theme,base;@layer base.tailwind{${body}}`

  it("leaves out what that sets in the same places, and adds the rest to its rules", () => {
    const own = "@layer theme{:root, :host{--spacing:4px;--red:red}}@layer base{:root{--brand:blue}.dark{--brand:navy}}"
    expect(withoutRepeats(`${app}${page(own)}.a{color:var(--red)}`, "base.tailwind")).toBe(
      app.replace("--font:a", "--font:a;--red:red") + ".a{color:var(--red)}",
    )
  })

  it("keeps each setting of a property it doesn't set in all of them, in order", () => {
    const own = "@layer base{:root{--ink:black;--brand:blue}.dark{--ink:white}@media print{:root{--brand:gray}}}"
    const css = app + page(own)
    expect(withoutRepeats(css, "base.tailwind")).toBe(css.replace("@layer theme,base;", ""))
  })

  it("keeps the order of the layers where the app's sheet is after it, and what no rule has a place for", () => {
    const css = page("@layer theme{:root,:host{--red:red}.x{--red:tan}@keyframes spin{to{rotate:1turn}}}") + app
    expect(withoutRepeats(css, "base.tailwind")).toBe(css)
    const frames = "@keyframes spin{to{rotate:1turn}}"
    expect(withoutRepeats(page(frames) + app + frames, "base.tailwind")).toBe("@layer theme,base;" + app + frames)
  })

  it("isn't touched in another layer, nor is a file without one", () => {
    expect(withoutRepeats(app + page(""), "tailwind")).toBe(app + page(""))
    expect(withoutRepeats(app, "base.tailwind")).toBe(app)
  })
})

describe("the app's Tailwind", () => {
  const sheets = (dir: string) => new TailwindGenerator(join(dir, "src/app.css"), "tailwind").sheets()

  it("not installed, or not 4, says so", async () => {
    await expect(sheets(app({}, null))).rejects.toThrow(/Tailwind 4 isn't installed where .* add @tailwindcss\/vite/)
    await expect(sheets(app({}, "5.0.1"))).rejects.toThrow("@tailwindcss/node is at 5.0.1, and the generator reads Tailwind 4's")
  })

  it("an entry it can't compile is a diagnostic at what it names, in the file that has it", async () => {
    const dir = app({ "src/part.css": ".q {\n  @apply nope;\n}\n" })
    write(join(dir, "src/app.css"), '@import "tailwindcss";\n@import "./part.css";\n')
    const generator = new TailwindGenerator(join(dir, "src/app.css"), "tailwind")
    const part = join(dir, "src/part.css")
    await expect(generator.sheets()).rejects.toThrow(`${part}:2:10: Cannot apply unknown utility class \`nope\``)
    // The part is what's to mend, so it's one of the entry's files though the entry failed.
    expect(generator.isFrom(part)).toBe(true)
    // Tailwind's "Can't" opens no quote.
    write(join(dir, "src/app.css"), '@import "tailwindcss";\n@import "./part.css";\n@import "./gone.css";\n')
    write(part, ".q { }\n")
    generator.refresh()
    await expect(generator.sheets()).rejects.toThrow(`${join(dir, "src/app.css")}:3:10: Can't resolve './gone.css'`)
    write(join(dir, "src/gone.css"), "")
    generator.refresh()
    expect((await generator.sheets()).reference).toContain("@layer theme, base, components, utilities;")
  })
})

// ── in the plugin ─────────────────────────────────────────────────────────────

const here = fileURLToPath(import.meta.url)
const REAL = ["release", "debug"].map((p) => resolve(here, `../../../../target/${p}/ccss`)).find(existsSync)
const maybe = REAL ? it : it.skip

describe("the generator in the plugin (real compiler)", () => {
  const plugins: any[] = []
  afterEach(() => {
    for (const plugin of plugins.splice(0)) plugin.closeBundle()
  })
  const context = () => ({ warn() {}, error: (e: any) => { throw typeof e === "string" ? new Error(e) : Object.assign(new Error(e.message), e) } })

  const CONFIG = '{ "generators": { "tailwind": { "entry": "./app.css" } }, "prefix": "" }'

  /** The plugin on `dir`, its configuration read; `info` has what it told Vite's logger. */
  function plugin(dir: string, command: "serve" | "build") {
    const info: string[] = []
    const made = ccss({ binary: REAL, daemon: false }) as any
    plugins.push(made)
    const logger = { info: (m: string) => info.push(m), warn() {}, error() {} }
    made.configResolved({ root: dir, command, server: { fs: { allow: [] } }, logger })
    return { made, info }
  }
  /** A server that keeps the messages and the modules it was asked to invalidate. */
  function server(page: string) {
    const messages: any[] = []
    const module = { file: page }
    const graph = {
      getModulesByFile: (f: string) => (f === page ? new Set([module]) : new Set([{ file: f }])),
      getModuleById: () => undefined,
      invalidateModule() {},
    }
    return { messages, module, server: { moduleGraph: graph, ws: { send: (m: any) => messages.push(m) }, watcher: { add() {}, on() {} } } }
  }
  const sheets = (dir: string) => {
    const at = join(generatedFolder(join(dir, "src")))
    return { reference: join(at, "tailwind.css"), page: join(at, "tailwind.page.css") }
  }
  const project = (config = CONFIG) =>
    app({
      "src/ccss.json": config,
      "src/a.ccss": ".a {\n  @compose { p-4; p-2; hover:p-4; }\n  color: var(--color-red);\n}\n",
      "src/tokens.ccss": ":root { --mine: 1px; }\n",
    })

  maybe("a production build writes both sheets, composes from one and imports the other first", async () => {
    const dir = project()
    const { made, info } = plugin(dir, "build")
    await made.buildStart.call(context())
    const { page } = sheets(dir)
    expect(readFileSync(page, "utf-8")).toContain("--color-red")
    const code: string = await made.load.call(context(), join(dir, "src/a.ccss"))
    expect(code).toMatch(/^import "[^"]*tailwind\.page\.css";\n/)
    expect(info).toContain("[ccss] composing left out 1 overridden declaration (33 B)")
    // Built again with nothing changed, from the cache, it says the same.
    const again = plugin(dir, "build")
    await again.made.buildStart.call(context())
    expect(again.info).toContain("[ccss] composing left out 1 overridden declaration (33 B)")
  })

  maybe("ccss-types writes the sheets too, with no Vite to log what composing left out", async () => {
    const dir = project()
    const made = ccss({ binary: REAL, daemon: false }) as any
    plugins.push(made)
    await made.api.generateTypes(dir)
    expect(readFileSync(sheets(dir).reference, "utf-8")).toContain(".p-4")
  })

  for (const loads of [true, false]) {
    maybe(`a bundle has each theme variable once, when the app ${loads ? "loads" : "doesn't load"} the entry`, async () => {
      const { build } = await import("vite")
      const dir = app({
        "src/ccss.json": CONFIG,
        "src/a.ccss": ".a { @compose { p-4; } color: var(--color-red); background: var(--brand); }\n",
        "index.html": '<!doctype html><script type="module" src="/main.js"></script>',
        "main.js": `${loads ? 'import "./src/app.css"; ' : ""}import { aStyles } from "./src/a.ccss"; document.body.className = aStyles`,
      })
      // As @tailwindcss/vite: the entry's module is what Tailwind builds for the markup.
      const own = {
        name: "tailwind",
        enforce: "pre" as const,
        async transform(css: string, id: string) {
          if (!id.endsWith("/app.css")) return
          const { compile } = await import(join(dir, "node_modules/@tailwindcss/node/index.mjs"))
          return (await compile(css, { base: dirname(id), onDependency() {} })).build(["p-2"])
        },
      }
      const made = ccss({ binary: REAL, daemon: false })
      plugins.push(made)
      const out: any = await build({ root: dir, configFile: false, logLevel: "silent", plugins: [own, made] })
      const css = out.output.filter((o: any) => o.fileName.endsWith(".css")).map((o: any) => String(o.source)).join("")
      for (const once of ["--spacing:", "--color-red:", "--brand:navy"]) expect(css.split(once)).toHaveLength(2)
      expect(css.includes("@layer base.tailwind")).toBe(!loads)
      expect(css.includes(".card")).toBe(loads)
    })
  }

  maybe("a build finds nothing cached once a composed utility has changed", async () => {
    const dir = project()
    write(join(dir, "src/a.ccss"), ".a { @compose { tab; } }\n")
    const css = async (size: number) => {
      write(join(dir, "src/app.css"), `@utility tab { tab-size: ${size}; }\n`)
      const { made } = plugin(dir, "build")
      await made.buildStart.call(context())
      return readFileSync(join(dir, "node_modules/.cache/vite-plugin-ccss/sheet/ccss.css"), "utf-8")
    }
    expect(await css(4)).toContain("tab-size:4")
    expect(await css(8)).toContain("tab-size:8")
  })

  maybe("Tailwind isn't imported unless ccss.json names the generator", async () => {
    const mark = "node_modules/@tailwindcss/node/imported"
    const without = project('{ "prefix": "" }')
    write(join(without, "src/a.ccss"), ".a { color: red; }\n")
    await plugin(without, "build").made.buildStart.call(context())
    expect([existsSync(join(without, mark)), existsSync(sheets(without).page)]).toEqual([false, false])
    const named = project()
    const { made } = plugin(named, "build")
    expect(existsSync(join(named, mark))).toBe(false)
    await made.buildStart.call(context())
    expect(existsSync(join(named, mark))).toBe(true)
  })

  maybe("the editor's names are written in dev and by ccss-types, and not by a production build", async () => {
    const at = (dir: string) => join(dir, "node_modules/.cache/vite-plugin-ccss/generated/tailwind.names.json")
    const loaded = (dir: string) => existsSync(join(dir, "node_modules/@tailwindcss/node/designed"))
    const built = project()
    await plugin(built, "build").made.buildStart.call(context())
    const typed = project()
    await (ccss({ binary: REAL, daemon: false }).api as { generateTypes(root: string): Promise<void> }).generateTypes(typed)
    expect(readFileSync(at(typed), "utf-8")).toContain('"p-4"')

    const dir = project()
    const { made } = plugin(dir, "serve")
    await made.buildStart.call(context())
    // Not before the server is up.
    expect(loaded(dir)).toBe(false)
    await vi.waitFor(() => expect(readFileSync(at(dir), "utf-8")).toContain('"p-4"'), { timeout: 5000 })
    const { server: s } = server(sheets(dir).page)
    const entry = join(dir, "src/app.css")
    const text = ENTRY + "@utility tab { tab-size: 4; }\n"
    write(entry, text)
    await made.handleHotUpdate.handler({ file: entry, server: s, read: async () => text, modules: [] })
    await vi.waitFor(() => expect(readFileSync(at(dir), "utf-8")).toContain('"tab"'), { timeout: 5000 })
    // The production build has had as long.
    expect(loaded(built)).toBe(false)
  })

  maybe("a generator the plugin doesn't have is an error naming the one it has", () => {
    const dir = project('{ "generators": { "unocss": { "entry": "./app.css" } } }')
    expect(() => plugin(dir, "build")).toThrow("there's no generator 'unocss': the plugin has 'tailwind'")
  })

  maybe("an entry Tailwind can't compile fails a production build at its place", async () => {
    const dir = project()
    write(join(dir, "src/app.css"), ".q { @apply nope; }\n")
    await expect(plugin(dir, "build").made.buildStart.call(context())).rejects.toMatchObject({
      message: expect.stringContaining("Tailwind couldn't compile the generator's entry"),
      loc: { file: join(dir, "src/app.css"), line: 1, column: 12 },
    })
  })

  maybe("ccss-check says what Tailwind can't compile at its place, and an unknown utility at its own", async () => {
    const check = async (files: Record<string, string>) => {
      const dir = project()
      for (const [path, text] of Object.entries(files)) write(join(dir, path), text)
      const made = ccss({ binary: REAL, daemon: false }) as any
      plugins.push(made)
      const { errors } = await made.api.check(dir)
      return errors.map((e: any) => ({ ...e, file: e.file.slice(dir.length + 1) }))
    }
    expect(await check({})).toEqual([])
    expect(await check({ "src/app.css": ".q { @apply nope; }\n" })).toEqual([
      { file: "src/app.css", line: 1, column: 13, message: "Cannot apply unknown utility class `nope`" },
    ])
    expect(await check({ "src/a.ccss": ".a { @compose { p-nope; } }\n" })).toMatchObject([{ file: "src/a.ccss", line: 1, column: 17 }])
  })

  maybe("in dev a save makes the utilities it asks for, and updates the page sheet when that changes", async () => {
    const dir = project()
    const { made } = plugin(dir, "serve")
    await made.buildStart.call(context())
    const { page } = sheets(dir)
    const { server: s, messages, module } = server(page)
    const a = join(dir, "src/a.ccss")
    const save = (file: string, text: string, modules: any[] = []) => {
      write(file, text)
      return made.handleHotUpdate.handler({ file, server: s, read: async () => text, modules })
    }
    // --brand is new to the page: its sheet goes with the update.
    expect(await save(a, ".a {\n  @compose { p-2; text-brand; }\n}\n")).toContain(module)
    expect(readFileSync(page, "utf-8")).toContain("--brand: navy")
    expect(messages).toEqual([])
    // Its settings are there already.
    expect(await save(a, ".a {\n  @compose { p-4; text-brand; }\n}\n")).not.toContain(module)

    // The entry, broken then mended: an error at its place, then an update, which clears it.
    const entry = join(dir, "src/app.css")
    const other = { file: entry }
    expect(await save(entry, ENTRY + ".q { @apply nope; }\n", [other])).toEqual([other])
    expect(messages[0]).toMatchObject({ type: "error", err: { loc: { file: entry, line: 6 } } })
    const mended = await save(entry, ENTRY, [other])
    expect(mended).toContain(module)
    expect(mended).toContain(other)
  })

  maybe("with a generator, a style-only file keeps the module that imports the page sheet", async () => {
    const dir = project()
    const { made } = plugin(dir, "serve")
    await made.buildStart.call(context())
    const tokens = join(dir, "src/tokens.ccss")
    expect(made.resolveId.call(context(), "./tokens.ccss", join(dir, "src/main.ts"))).toBe(tokens)
    expect(await made.load.call(context(), tokens)).toMatch(/^import "[^"]*tailwind\.page\.css";\n/)
  })

  maybe("a file deleted asks for nothing more", async () => {
    const dir = project()
    const b = join(dir, "src/b.ccss")
    write(b, ".b { @compose { text-brand; } }\n")
    const { made } = plugin(dir, "serve")
    await made.buildStart.call(context())
    const { page } = sheets(dir)
    expect(readFileSync(page, "utf-8")).toContain("--brand")
    unlinkSync(b)
    const a = join(dir, "src/a.ccss")
    const text = ".a { @compose { p-2; } }\n"
    write(a, text)
    await made.handleHotUpdate.handler({ file: a, server: server(page).server, read: async () => text, modules: [] })
    expect(readFileSync(page, "utf-8")).not.toContain("--brand")
  })
})
