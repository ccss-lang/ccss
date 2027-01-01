import { describe, expect, it } from "vitest"
import { spawnSync } from "node:child_process"
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import { ccss, type Checked } from "./index.js"
import { parseJsonc, typeChecks } from "./typecheck.js"

/** A project in a folder of its own, with `files`. Its real path: macOS reaches the temporary folder through a link. */
function project(files: Record<string, string>): string {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "ccss-check-")))
  for (const [path, text] of Object.entries(files)) {
    mkdirSync(dirname(join(dir, path)), { recursive: true })
    writeFileSync(join(dir, path), text)
  }
  return dir
}

describe("api.check (real compiler)", () => {
  const here = fileURLToPath(import.meta.url)
  const realBinary = [
    resolve(here, "../../../../target/release/ccss"),
    resolve(here, "../../../../target/debug/ccss"),
  ].find(existsSync)
  const maybe = realBinary ? it : it.skip
  if (!realBinary) console.warn("[ccss test] skipping real-compiler check tests; no built binary found")

  const check = (dir: string): Promise<Checked> => (ccss({ binary: realBinary }) as any).api.check(dir)
  /** Each as `<path in src>:<line>`, or its message where it has no file. */
  const places = (dir: string, of: Checked["errors"]) =>
    of.map((p) => (p.file ? `${p.file.slice(join(dir, "src/").length)}:${p.line}` : p.message))
  const cache = (dir: string) => join(dir, "node_modules/.cache/vite-plugin-ccss")

  maybe("says every file's errors and warnings, and writes the types of the files that compile", async () => {
    const dir = project({
      "src/a.ccss": ".a { @compose { nope; } color: var(--none); }\n",
      "src/b.ccss": ".b {\n  @compose { nada; }\n}\n",
      "src/c.ccss": ".c { colr: red; }\n",
    })
    const { files, errors, warnings } = await check(dir)
    expect(files).toBe(3)
    expect(places(dir, errors)).toEqual(["a.ccss:1", "a.ccss:1", "b.ccss:2"])
    expect(places(dir, warnings)).toEqual(["c.ccss:1"])
    expect(existsSync(join(cache(dir), "types/c.ccss.d.ts"))).toBe(true)
  })

  maybe("says each file that doesn't parse, and an error of the whole project once", async () => {
    const unparsed = project({ "src/a.ccss": ".a { color red; }\n", "src/b.ccss": ".b { 12px }\n", "src/c.ccss": ".c {}\n" })
    expect(places(unparsed, (await check(unparsed)).errors)).toEqual(["a.ccss:1", "b.ccss:1"])
    const twice = project({ "src/a.ccss": ".a { color: red; }\n", "src/b.ccss": ".a { color: red; }\n", "src/c.ccss": ".c {}\n" })
    expect((await check(twice)).errors).toHaveLength(1)
  })

  maybe("says where two classes are put together in an order the build can't keep", async () => {
    const list = (a: string, b: string) =>
      `import { aStyles } from "./a.ccss"\nimport { bStyles } from "./b.ccss"\ndocument.body.className = \`\${${a}} \${${b}}\`\n`
    const dir = project({
      "src/a.ccss": ".a { padding: 4px; display: flex; }\n",
      "src/b.ccss": ".b { padding: 8px; display: flex; }\n",
      "src/one.ts": list("aStyles", "bStyles"),
      "src/two.ts": list("bStyles", "aStyles"),
    })
    const { errors, misordered } = await check(dir)
    expect(errors).toEqual([])
    expect(places(dir, misordered)).toEqual(["one.ts:3"])
    expect(misordered[0].message).toMatch(/^bStyles can't win over aStyles here: src\/two\.ts:3:\d+ puts them the other way round\. /)
    // Where the two set nothing to different values, either order is right.
    writeFileSync(join(dir, "src/b.ccss"), ".b { margin: 0; display: flex; }\n")
    expect((await check(dir)).misordered).toEqual([])
    writeFileSync(join(dir, "src/b.ccss"), ".b { padding: 8px; }\n")
    writeFileSync(join(dir, "src/two.ts"), list("aStyles", "bStyles"))
    expect((await check(dir)).misordered).toEqual([])
  })

  maybe("follows a class to a component imported by an alias, given what finds its file", async () => {
    const dir = project({
      "src/a.ccss": ".a { padding: 4px; }\n",
      "src/b.ccss": ".b { padding: 8px; }\n",
      "src/B.tsx": 'import { bStyles } from "./b.ccss"\nexport const B = ({ className }) => <b className={`${bStyles} ${className}`} />\n',
      "src/one.tsx": 'import { aStyles } from "./a.ccss"\nimport { B } from "#ui/B"\nexport const One = () => <B className={aStyles} />\n',
      "src/two.ts": 'import { aStyles } from "./a.ccss"\nimport { bStyles } from "./b.ccss"\ndocument.body.className = `${aStyles} ${bStyles}`\n',
    })
    const find = async (source: string) => (source === "#ui/B" ? join(dir, "src/B.tsx") : undefined)
    const { misordered } = await (ccss({ binary: realBinary }) as any).api.check(dir, find)
    expect(places(dir, misordered)).toEqual(["two.ts:3"])
    expect((await check(dir)).misordered).toEqual([])
  })

  maybe("says which theme files are out of date, and leaves them as they are", async () => {
    const theme = "@palette[light] {\n  --mine: 1px;\n}\n"
    const dir = project({
      "ccss.json": JSON.stringify({ themeAxes: { palette: ["color"] } }),
      "src/a.ccss": ".a { @inject { color; } }\n",
      "src/theme.ccss": theme,
    })
    expect(await check(dir)).toEqual({ files: 2, errors: [], warnings: [], misordered: [], outOfDate: [join(dir, "src/theme.ccss")] })
    expect(readFileSync(join(dir, "src/theme.ccss"), "utf-8")).toBe(theme)
    // Once a sync has written it, there's nothing to say.
    await (ccss({ binary: realBinary }) as any).api.generateTypes(dir)
    expect((await check(dir)).outOfDate).toEqual([])
  })

  maybe("a theme sync that can't run is an error", async () => {
    const dir = project({
      "ccss.json": JSON.stringify({ themeAxes: { palette: ["color"], other: ["color"] } }),
      "src/a.ccss": ".a { @inject { color; } }\n",
    })
    expect((await check(dir)).errors.map((e) => e.message)).toEqual([expect.stringMatching(/both axis 'palette' and axis 'other'/)])
  })

  maybe("a deleted file's types go, so what still imports it fails to typecheck", async () => {
    const dir = project({ "src/a.ccss": ".a { color: red; }\n", "src/b.ccss": ".b { color: red; }\n" })
    const types = join(cache(dir), "types/b.ccss.d.ts")
    await check(dir)
    expect(existsSync(types)).toBe(true)
    rmSync(join(dir, "src/b.ccss"))
    await check(dir)
    expect(existsSync(types)).toBe(false)
  })

  maybe("leaves a build's cache alone", async () => {
    const dir = project({ "src/a.ccss": ".a { color: red; }\n" })
    await (ccss({ binary: realBinary }) as any).api.generateTypes(dir)
    const manifest = join(cache(dir), "manifest.json")
    const before = readFileSync(manifest, "utf-8")
    writeFileSync(join(dir, "src/a.ccss"), ".a { color: blue; }\n")
    await check(dir)
    expect(readFileSync(manifest, "utf-8")).toBe(before)
  })

  maybe("a project with no .ccss file is an error, since nothing was checked", async () => {
    const dir = project({ "src/a.css": "" })
    expect(await check(dir)).toEqual({
      files: 0,
      errors: [{ message: `no .ccss files under ${join(dir, "src")}` }],
      warnings: [],
      misordered: [],
      outOfDate: [],
    })
  })
})

describe("typeChecks", () => {
  const BIN = "node_modules/.bin"
  /** Each as `<checker> <its config, from \`dir\`>`. */
  const runs = (dir: string, root = dir, viteDir = root) =>
    typeChecks(root, viteDir).checkers.map((c) => `${c.name} ${c.config.slice(dir.length + 1)}`)
  const all = { [`${BIN}/tsc`]: "", [`${BIN}/vue-tsc`]: "", [`${BIN}/svelte-check`]: "" }

  it("runs the checker of each framework with files in the project, else tsc", () => {
    const files = { ...all, "tsconfig.json": "{}", "src/main.ts": "" }
    expect(runs(project(files))).toEqual(["tsc tsconfig.json"])
    expect(runs(project({ ...files, "src/ui/App.vue": "" }))).toEqual(["vue-tsc tsconfig.json"])
    expect(runs(project({ ...files, "src/App.svelte": "" }))).toEqual(["svelte-check tsconfig.json"])
    expect(runs(project({ ...files, "src/App.svelte": "", "src/B.vue": "" }))).toEqual(["svelte-check tsconfig.json", "vue-tsc tsconfig.json"])
    // A package's own files aren't the project's.
    expect(runs(project({ ...files, "node_modules/ui/App.vue": "" }))).toEqual(["tsc tsconfig.json"])
  })

  it("finds a checker that a workspace has above the app, whatever the app has itself", () => {
    const dir = project({ [`${BIN}/vue-tsc`]: "", [`app/${BIN}/tsc`]: "", "app/tsconfig.json": "{}", "app/src/App.vue": "" })
    const { checkers, unchecked } = typeChecks(join(dir, "app"), join(dir, "app"))
    expect(checkers.map((c) => c.bin)).toEqual([join(dir, BIN, "vue-tsc")])
    expect(unchecked).toEqual([])
  })

  it("says so where a framework's files have no checker, and has tsc check the rest", () => {
    const dir = project({ [`${BIN}/tsc`]: "", "tsconfig.json": "{}", "src/App.vue": "" })
    expect(runs(dir)).toEqual(["tsc tsconfig.json"])
    expect(typeChecks(dir, dir).unchecked).toEqual([expect.stringMatching(/^the \.vue files in .*, since vue-tsc isn't installed$/)])
  })

  it("says so where a framework's files are in no config's folder, since only tsc ran", () => {
    const files = {
      ...all,
      "tsconfig.json": '{ "files": [], "references": [{ "path": "./config/tsconfig.app.json" }] }',
      "config/tsconfig.app.json": '{ "include": ["../src"] }',
    }
    const vue = project({ ...files, "src/App.vue": "" })
    expect(runs(vue)).toEqual(["tsc config/tsconfig.app.json"])
    expect(typeChecks(vue, vue).unchecked).toEqual([expect.stringMatching(/^the \.vue files in .*, since vue-tsc runs only for a config in a folder above them$/)])
    const plain = project({ ...files, "src/main.ts": "" })
    expect(typeChecks(plain, plain).unchecked).toEqual([])
    // In a workspace, each package's config is beside its files.
    const workspace = project({
      ...all,
      "tsconfig.json": '{ "files": [], "references": [{ "path": "./a" }, { "path": "./b" }] }',
      "a/tsconfig.json": "{}",
      "a/App.tsx": "",
      "b/tsconfig.json": "{}",
      "b/App.vue": "",
    })
    expect(runs(workspace)).toEqual(["tsc a/tsconfig.json", "vue-tsc b/tsconfig.json"])
    expect(typeChecks(workspace, workspace).unchecked).toEqual([])
  })

  it("checks a config with files of its own and each one it refers to, however far", () => {
    const dir = project({
      ...all,
      "tsconfig.json": '{ "include": ["src"], "references": [{ "path": "./tsconfig.node.json" }, { "path": "./lib" }] }',
      "tsconfig.node.json": "{}",
      // Back to the first: each is checked once.
      "lib/tsconfig.json": '{ "references": [{ "path": "./more" }, { "path": ".." }] }',
      "lib/more/tsconfig.json": "{}",
    })
    const each = ["tsconfig.json", "tsconfig.node.json", "lib/tsconfig.json", "lib/more/tsconfig.json"]
    expect(runs(dir)).toEqual(each.map((c) => `tsc ${c}`))
  })

  it("leaves out a config that's only there for its references", () => {
    const refers = '"files": [], "references": [{ "path": "./tsconfig.app.json" }]'
    const files = { ...all, "tsconfig.app.json": "{}", "base.json": '{ "include": ["src"] }' }
    expect(runs(project({ ...files, "tsconfig.json": `{ ${refers} }` }))).toEqual(["tsc tsconfig.app.json"])
    const extending = project({ ...files, "tsconfig.json": `{ "extends": "./base.json", ${refers} }` })
    expect(runs(extending)).toEqual(["tsc tsconfig.json", "tsc tsconfig.app.json"])
  })

  it("finds the tsconfig.json from Vite's root up to the folder of its config, and no higher", () => {
    const dir = project({ ...all, "tsconfig.json": "{}", "web/app/index.html": "" })
    expect(runs(dir, join(dir, "web/app"), dir)).toEqual(["tsc tsconfig.json"])
    expect(typeChecks(join(dir, "web/app"), join(dir, "web"))).toEqual({
      checkers: [],
      unchecked: [`no tsconfig.json in ${join(dir, "web/app")} or ${join(dir, "web")}`],
    })
  })

  it("throws where there's a tsconfig.json and nothing to check it with", () => {
    expect(() => runs(project({ "tsconfig.json": "{}" }))).toThrow(/typescript isn't installed/)
  })

  it("names the config that doesn't parse", () => {
    const dir = project({ ...all, "tsconfig.json": '{ "references": [{ "path": "./lib" }] }', "lib/tsconfig.json": "{ nope" })
    expect(() => runs(dir)).toThrow(`types not checked: ${join(dir, "lib/tsconfig.json")}: `)
  })

  it("reads a tsconfig.json's comments and trailing commas, and leaves strings as they are", () => {
    const text = '{ /* a, } */ "a": "// not, ]", // b\n "b": ["/* no */", "\\",}",],}'
    expect(parseJsonc(text)).toEqual({ a: "// not, ]", b: ["/* no */", '",}'] })
  })

  // What a wrong choice of arguments would get past the tests above, with the real tsc.
  const options = '"module": "ESNext", "moduleResolution": "bundler", "strict": true, "types": []'
  const LAYOUTS = {
    "Vite's templates'": {
      "tsconfig.json": '{ "files": [], "references": [{ "path": "./tsconfig.app.json" }, { "path": "./tsconfig.node.json" }] }',
      "tsconfig.app.json": `{ "compilerOptions": { "tsBuildInfoFile": "./app.tsbuildinfo", "noEmit": true, ${options} }, "include": ["src"] }`,
      "tsconfig.node.json": `{ "compilerOptions": { "tsBuildInfoFile": "./node.tsbuildinfo", "noEmit": true, ${options} }, "include": ["conf.ts"] }`,
    },
    "Vite's older templates'": {
      "tsconfig.json": `{ "compilerOptions": { "noEmit": true, ${options} }, "include": ["src"], "references": [{ "path": "./tsconfig.node.json" }] }`,
      "tsconfig.node.json": `{ "compilerOptions": { "composite": true, ${options} }, "include": ["conf.ts"] }`,
    },
  }
  const tsc = resolve(fileURLToPath(import.meta.url), "../../node_modules/.bin/tsc")
  for (const [whose, configs] of Object.entries(LAYOUTS)) {
    it(`in ${whose} layout, right code passes, wrong code in either config fails, and nothing is written`, () => {
      const right = "export const n: number = 1\n"
      const wrong = 'export const n: number = "one"\n'
      const passes = (files: Record<string, string>) => {
        const dir = project({ ...configs, ...files, [`${BIN}/tsc`]: "" })
        const before = readdirSync(dir)
        const results = typeChecks(dir, dir).checkers.map((c) => spawnSync(tsc, c.args, { encoding: "utf-8" }))
        expect(readdirSync(dir)).toEqual(before)
        for (const r of results.filter((r) => r.status !== 0)) expect(r.stdout).toMatch(/^[^\n]* error TS2322: [^\n]*\n$/)
        return results.map((r) => r.status === 0)
      }
      expect(passes({ "src/main.ts": right, "conf.ts": right })).toEqual([true, true])
      expect(passes({ "src/main.ts": wrong, "conf.ts": right })).toEqual([false, true])
      expect(passes({ "src/main.ts": right, "conf.ts": wrong })).toEqual([true, false])
    }, 30_000)
  }
})
