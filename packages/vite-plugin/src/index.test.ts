import { describe, it, expect, beforeEach, afterEach, vi } from "vitest"
import { VERSION } from "./binary.js"
import { compileError, readDiagnostic } from "./diagnostics.js"
import { writeAtomic } from "./files.js"
import { ccss, type ThemeStart } from "./index.js"
import { layerBlocksJoined, layerStatementsOnce } from "./layers.js"
import { THEME_VIRTUAL_ID, firstPaintScript, generateThemeDts, generateThemeModule } from "./theme-module.js"
import { mainThemeRefs, parseThemeManifest, themeStartErrors, type ThemeManifestJson } from "./themes.js"
import {
  appendFileSync,
  chmodSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  statSync,
  symlinkSync,
  unlinkSync,
  writeFileSync,
} from "node:fs"
import { basename, delimiter, join, resolve } from "node:path"
import * as os from "node:os"
import { fileURLToPath } from "node:url"
import { runInNewContext } from "node:vm"
import { Worker } from "node:worker_threads"
import { build, createServer, type EnvironmentModuleNode, type Plugin } from "vite"
import { once } from "node:events"
import { MET_EVENT, MET_ID, askUnordered } from "./met.js"

/** The real path: on macOS the temporary folder is reached through a link, `/var`. */
const tmpdir = () => realpathSync(os.tmpdir())

/** Every dot-prefixed `.tmp` file under `dir`: a temporary a write left behind. */
function temporaries(dir: string): string[] {
  return (readdirSync(dir, { recursive: true }) as string[]).filter((f) => basename(f).startsWith(".") && f.endsWith(".tmp"))
}

// ── test doubles ─────────────────────────────────────────────────────────────

/**
 * Write a tiny `#!/bin/sh` executable to a temp path and return its path. It answers
 * `--version` as this plugin's compiler does, unless `version` says otherwise.
 */
function mockBinary(script: string, version = `ccss ${VERSION}`): string {
  const path = join(tmpdir(), `ccss-mock-${process.hrtime.bigint()}`)
  writeFileSync(path, `#!/bin/sh\nif [ "$1" = --version ]; then echo '${version}'; exit 0; fi\n${script}\n`)
  chmodSync(path, 0o755)
  return path
}

interface MockConfig {
  /** When set, the mock writes this to stderr and exits 1 (single-file *and* batch). */
  fail?: string
  /** Path to a file whose integer contents are incremented once per compiled file. */
  counter?: string
}

/**
 * A stand-in for the compiler, run by Node, in each way the plugin runs it but the daemon:
 * one file (`<src> --out-dir <dir>`), and many (`--build` or `--batch`, reading
 * `<src>\t<out_dir>` lines from stdin, emitting `OK`/`ERR`).
 *
 * It models the real compiler's dev-mode contract so HMR strategy can be driven
 * from source text:
 *   • `.d.ts` / `.ts`  depend only on the value-export set — one `export declare
 *     const` per name in an `exports: a b c` directive (default: the file stem;
 *     an empty `exports:` yields a *style-only* file with no exports). An
 *     optional `ts-rev: N` directive bumps the `.ts` without touching exports, to
 *     mirror a resolver-mapping change.
 *   • `.utilities.css`  embeds the full source, so any value edit changes the CSS
 *     artifact while the `.ts` stays byte-identical, as in dev, where a class's name
 *     doesn't depend on its CSS.
 * This lets a test produce a CSS-only change, a TS-only change, or an
 * export-set change independently — the three inputs to the HMR decision.
 */
function mockCompiler(config: MockConfig = {}): string {
  const body = `#!/usr/bin/env node
const fs = require("node:fs");
const path = require("node:path");
const CONFIG = ${JSON.stringify(config)};

function emit(src, outDir) {
  if (CONFIG.counter) {
    let n = 0; try { n = Number(fs.readFileSync(CONFIG.counter, "utf8")) || 0; } catch {}
    fs.writeFileSync(CONFIG.counter, String(n + 1));
  }
  const stem = path.basename(src, ".ccss");
  fs.mkdirSync(outDir, { recursive: true });
  let source = ""; try { source = fs.readFileSync(src, "utf8"); } catch {}
  // Value exports: from \`exports:\` if present (may be empty → style-only), else the stem.
  const m = source.match(/exports:[ \\t]*([^\\n*]*)/);
  const names = m ? m[1].trim().split(/\\s+/).filter(Boolean) : [stem];
  // \`ts-rev:\` bumps the JS module independently of the export set / CSS.
  const tsRev = (source.match(/ts-rev:\\s*(\\S+)/) || [])[1] || "";
  // .ts + .d.ts key off names (+ tsRev) only — NOT the full source — so a CSS
  // value edit leaves them byte-identical (stable-monoclass dev mode).
  fs.writeFileSync(path.join(outDir, stem + ".ts"),
    "// generated\\nexport const " + stem + " = " + JSON.stringify({ names: names, tsRev: tsRev }) + ";\\n");
  fs.writeFileSync(path.join(outDir, stem + ".d.ts"),
    names.map((n) => "export declare const " + n + ": string;").join("\\n") + "\\n");
  // .utilities.css embeds the full source so any edit changes the CSS artifact.
  fs.writeFileSync(path.join(outDir, stem + ".utilities.css"), "." + stem + " { /* " + JSON.stringify(source) + " */ }");
}

const argv = process.argv.slice(2);
if (argv[0] === "--version") { console.log("ccss ${VERSION}"); process.exit(0); }
// No daemon here: it exits before an answer, as a compiler without one does.
if (argv[0] === "--daemon") process.exit(1);
if (CONFIG.fail) { process.stderr.write(CONFIG.fail); process.exit(1); }

if (argv[0] === "--batch" || argv[0] === "--build") {
  let input = ""; try { input = fs.readFileSync(0, "utf8"); } catch {}
  let out = "";
  for (const line of input.split("\\n")) {
    if (!line.trim()) continue;
    const tab = line.indexOf("\\t");
    const src = tab >= 0 ? line.slice(0, tab) : "";
    const outDir = tab >= 0 ? line.slice(tab + 1) : "";
    if (!src || !outDir) { out += "ERR\\t" + line + "\\tmalformed\\n"; continue; }
    try { emit(src, outDir); out += "OK\\t" + src + "\\n"; }
    catch (e) { out += "ERR\\t" + src + "\\t" + String(e).replace(/[\\n\\t]/g, " ") + "\\n"; }
  }
  process.stdout.write(out);
  process.exit(0);
}

const src = argv[0];
let outDir = "";
for (let i = 1; i < argv.length; i++) if (argv[i] === "--out-dir") outDir = argv[i + 1];
emit(src, outDir);
`
  const path = join(tmpdir(), `ccss-mockc-${process.hrtime.bigint()}.cjs`)
  writeFileSync(path, body)
  chmodSync(path, 0o755)
  return path
}

/**
 * Minimal Rollup plugin context that records each `this.error` call (its message in `errors`, what
 * was raised in `raised`) and each `this.warn` call.
 */
function pluginCtx() {
  const errors: string[] = []
  const raised: unknown[] = []
  const warnings: string[] = []
  return {
    errors,
    raised,
    warnings,
    error(e: string | { message: string }): never {
      const msg = typeof e === "string" ? e : e.message
      errors.push(msg)
      raised.push(e)
      throw new Error(msg)
    },
    warn(message: string): void {
      warnings.push(message)
    },
  }
}

/**
 * Minimal `ViteDevServer` double recording every `ws.send` payload.
 *
 * `getModuleById(id)` returns a stub JS module keyed by the source id (the
 * `.ccss` path); `getModulesByFile(file)` returns a stub CSS module keyed by the
 * artifact path (the `.utilities.css` path). A test can therefore tell which
 * kind of module `handleHotUpdate` returned by inspecting the returned ids.
 */
function fakeServer() {
  const messages: Array<{ type: string }> = []
  const invalidated: string[] = []
  return {
    messages,
    invalidated,
    server: {
      ws: { send: (m: { type: string }) => messages.push(m) },
      moduleGraph: {
        getModuleById: (id: string) => ({ id }),
        getModulesByFile: (file: string) => [{ id: file }],
        invalidateModule: (m: { id: string }) => invalidated.push(m.id),
      },
    } as any,
  }
}

const SERVE = (root: string) => ({
  command: "serve" as const,
  root,
  server: { fs: { allow: [] as string[] } },
})

// ── resolveId ──────────────────────────────────────────────────────────────────

describe("resolveId", () => {
  const plugin = ccss({ binary: "/dev/null" }) as any

  it("resolves a .ccss import relative to the importer", () => {
    expect(plugin.resolveId("./button.ccss", "/src/components/index.tsx"))
      .toBe("/src/components/button.ccss")
  })

  it("returns undefined for non-.ccss imports", () => {
    expect(plugin.resolveId("./style.css", "/src/index.tsx")).toBeUndefined()
  })

  it("returns undefined when importer is absent", () => {
    expect(plugin.resolveId("./button.ccss", undefined)).toBeUndefined()
  })

  it("ignores virtual module IDs prefixed with \\0", () => {
    expect(plugin.resolveId("\0button.ccss", "/src/index.tsx")).toBeUndefined()
  })

  it("ignores IDs prefixed with #", () => {
    expect(plugin.resolveId("#button.ccss", "/src/index.tsx")).toBeUndefined()
  })
})

// ── style-only files resolve to CSS modules ─────────────────────────────────────
//
// A `.ccss` with no value exports (tokens/themes/keyframes) is represented to
// Vite as a plain CSS module: resolveId points importers at the `.utilities.css`
// artifact so a value edit takes Vite's native CSS-HMR path (stylesheet swap)
// instead of dead-ending the JS HMR graph and forcing a full page reload.

describe("style-only files resolve to CSS modules", () => {
  it("resolves a style-only .ccss (no value exports) to its utilities.css", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-styleonly-"))
    writeFileSync(join(dir, "tokens.ccss"), "// exports:\n--color: red;") // empty exports
    const binary = mockCompiler()
    const plugin = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))
    await plugin.buildStart.call(pluginCtx()) // emits empty d.ts + utilities.css

    const resolved = plugin.resolveId("./tokens.ccss", join(dir, "app.tsx"))
    expect(resolved).toMatch(/tokens\.utilities\.css$/)
  })

  it("resolves a component .ccss (has value exports) to the .ccss path", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-component-"))
    const file = join(dir, "button.ccss")
    writeFileSync(file, "// exports: btn\n.btn { color: red; }")
    const binary = mockCompiler()
    const plugin = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))
    await plugin.buildStart.call(pluginCtx())

    expect(plugin.resolveId("./button.ccss", join(dir, "app.tsx"))).toBe(file)
  })

  it("falls back to the .ccss path when artifacts are absent (not yet compiled)", () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-uncompiled-"))
    const file = join(dir, "new.ccss")
    writeFileSync(file, "// exports:\n--x: 1;")
    const binary = mockCompiler()
    const plugin = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))
    // No buildStart → no artifacts yet → safe default is the JS-module path.
    expect(plugin.resolveId("./new.ccss", join(dir, "app.tsx"))).toBe(file)
  })

  it("a style-only file HMR returns only its CSS module (no reload)", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-styleonly-hmr-"))
    const file = join(dir, "tokens.ccss")
    writeFileSync(file, "// exports:\n--gap: 4px;")
    const binary = mockCompiler()
    const plugin = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))
    await plugin.buildStart.call(pluginCtx())

    writeFileSync(file, "// exports:\n--gap: 8px;") // change a token value
    const { server, messages } = fakeServer()
    const result = await plugin.handleHotUpdate.handler({
      file,
      server,
      read: async () => readFileSync(file, "utf-8"),
    })

    expect(messages.some((m: { type: string }) => m.type === "full-reload")).toBe(false)
    const ids = (result as Array<{ id: string }>).map((m) => m.id)
    expect(ids.some((id) => id.endsWith(".utilities.css"))).toBe(true)
    expect(ids).not.toContain(file)
  })
})

// ── binary resolution ──────────────────────────────────────────────────────────

describe("versions", () => {
  it("the plugin, the compiler and every package are one version", () => {
    const root = resolve(fileURLToPath(import.meta.url), "../../../..")
    const cargo = readFileSync(join(root, "compiler/Cargo.toml"), "utf-8").match(/^version = "(.+)"$/m)?.[1]
    const packages = ["runtime", "lang-ccss", "vite-plugin", "ccss", ...readdirSync(join(root, "packages/platforms")).map((p) => `platforms/${p}`)]
    const versions = Object.fromEntries(
      packages.map((p) => [p, JSON.parse(readFileSync(join(root, "packages", p, "package.json"), "utf-8")).version]),
    )
    expect({ cargo, ...versions }).toEqual({ cargo: VERSION, ...Object.fromEntries(packages.map((p) => [p, VERSION])) })
  })
})

describe("binary check at startup", () => {
  it("refuses a binary of another version, naming both and where it came from", async () => {
    const plugin = ccss({ binary: mockBinary("exit 0", "ccss 9.9.9"), srcDir: "/nonexistent-src-dir-xyz" }) as any
    plugin.configResolved({ root: tmpdir(), command: "serve", server: { fs: { allow: [] } } })
    await expect(plugin.buildStart.call(pluginCtx())).rejects.toThrow(
      `is version 9.9.9, and @ccss-lang/vite-plugin is ${VERSION}: they must be the same version`,
    )
    await expect(plugin.buildStart.call(pluginCtx())).rejects.toThrow("from the plugin's `binary` option")
  })

  it("refuses a binary that doesn't run", async () => {
    const plugin = ccss({ binary: "/nonexistent/ccss-binary-xyz", srcDir: "/nonexistent-src-dir-xyz" }) as any
    plugin.configResolved({ root: tmpdir(), command: "serve", server: { fs: { allow: [] } } })
    await expect(plugin.buildStart.call(pluginCtx())).rejects.toThrow("(/nonexistent/ccss-binary-xyz) didn't run")
  })

  it("asks the binary its version once, not at every start", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-version-"))
    const counter = join(dir, "n")
    writeFileSync(counter, "")
    const binary = join(dir, "ccss")
    writeFileSync(binary, `#!/bin/sh\nif [ "$1" = --version ]; then echo x >> '${counter}'; echo 'ccss ${VERSION}'; fi\n`)
    chmodSync(binary, 0o755)
    const plugin = ccss({ binary, srcDir: "/nonexistent-src-dir-xyz" }) as any
    plugin.configResolved({ root: tmpdir(), command: "serve", server: { fs: { allow: [] } } })
    await plugin.buildStart.call(pluginCtx())
    await plugin.buildStart.call(pluginCtx())
    expect(readFileSync(counter, "utf-8")).toBe("x\n")
  })
})

describe("@ccss-lang/runtime from the app", () => {
  it("says what to install when the app doesn't have it, once it's imported", async () => {
    const plugin = ccss({ binary: "/dev/null" }) as any
    const ctx = { ...pluginCtx(), resolve: async () => null }
    await expect(plugin.resolveId.call(ctx, "@ccss-lang/runtime", "/app/node_modules/.cache/x.ts")).rejects.toThrow(
      `so the app depends on it beside @ccss-lang/vite-plugin (npm install @ccss-lang/runtime@${VERSION})`,
    )
  })

  it("lets Vite resolve it once it has resolved", async () => {
    const plugin = ccss({ binary: "/dev/null" }) as any
    let asked = 0
    const ctx = { ...pluginCtx(), resolve: async () => (asked++, { id: "/app/node_modules/@ccss-lang/runtime/dist/index.js" }) }
    expect(await plugin.resolveId.call(ctx, "@ccss-lang/runtime", "/app/x.ts")).toEqual({ id: "/app/node_modules/@ccss-lang/runtime/dist/index.js" })
    expect(plugin.resolveId.call(ctx, "@ccss-lang/runtime/theme", "/app/x.ts")).toBe(undefined)
    expect(asked).toBe(1)
  })
})

describe("binary resolution order", () => {
  let savedEnv: string | undefined

  beforeEach(() => {
    savedEnv = process.env.CCSS_BINARY
    delete process.env.CCSS_BINARY
  })
  afterEach(() => {
    if (savedEnv === undefined) delete process.env.CCSS_BINARY
    else process.env.CCSS_BINARY = savedEnv
  })

  it("explicit binary option is used when provided", async () => {
    const binary = mockBinary("echo 'from-option' >&2; exit 1")
    const plugin = ccss({ binary }) as any
    const ctx = pluginCtx()
    try { await plugin.load.call(ctx, "/tmp/test.ccss") } catch {}
    expect(ctx.errors[0]).toContain("from-option")
  })

  it("CCSS_BINARY env var is used when no explicit option", async () => {
    const binary = mockBinary("echo 'from-env-binary' >&2; exit 1")
    process.env.CCSS_BINARY = binary
    const plugin = ccss() as any
    const ctx = pluginCtx()
    try { await plugin.load.call(ctx, "/tmp/test.ccss") } catch {}
    expect(ctx.errors[0]).toContain("from-env-binary")
  })

  it("explicit binary option takes priority over CCSS_BINARY", async () => {
    const envBinary = mockBinary("echo 'from-env' >&2; exit 1")
    const optBinary = mockBinary("echo 'from-option' >&2; exit 1")
    process.env.CCSS_BINARY = envBinary
    const plugin = ccss({ binary: optBinary }) as any
    const ctx = pluginCtx()
    try { await plugin.load.call(ctx, "/tmp/test.ccss") } catch {}
    expect(ctx.errors[0]).toContain("from-option")
    expect(ctx.errors[0]).not.toContain("from-env")
  })

  it("a bare name is the executable of that name on PATH, and a change to it compiles everything again", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-bare-name-"))
    writeFileSync(join(dir, "a.ccss"), ".a { color: red; }")
    const counter = join(dir, "compile-count")
    writeFileSync(counter, "0")
    const compiled = () => Number(readFileSync(counter, "utf-8"))
    const [empty, bin] = [join(dir, "empty"), join(dir, "bin")]
    mkdirSync(join(empty, "ccss"), { recursive: true }) // a folder of the name, passed over
    mkdirSync(bin)
    const binary = join(bin, "ccss")
    writeFileSync(binary, readFileSync(mockCompiler({ counter })))
    chmodSync(binary, 0o755)
    const start = async (options: { binary?: string }) => {
      const plugin = ccss({ ...options, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
      plugin.configResolved(SERVE(dir))
      await plugin.buildStart.call(pluginCtx())
    }

    vi.stubEnv("PATH", [empty, bin, process.env.PATH].join(delimiter))
    try {
      await start({ binary: "ccss" })
      expect(compiled()).toBe(1)
      await start({ binary }) // the same file by its path: nothing to compile
      expect(compiled()).toBe(1)
      appendFileSync(binary, "\n// rebuilt\n")
      process.env.CCSS_BINARY = "ccss"
      await start({})
      expect(compiled()).toBe(2)
    } finally {
      vi.unstubAllEnvs()
    }
  })

  it("a bare name that isn't on PATH is said to not run", async () => {
    const plugin = ccss({ binary: "ccss-nowhere", srcDir: mkdtempSync(join(tmpdir(), "ccss-nowhere-")) }) as any
    plugin.configResolved(SERVE(tmpdir()))
    await expect(plugin.buildStart.call(pluginCtx())).rejects.toThrow("the ccss binary from the plugin's `binary` option (ccss-nowhere) didn't run")
  })
})

// ── load — error reporting ─────────────────────────────────────────────────────

describe("load — error reporting", () => {
  it("error message includes stderr from a failing binary", async () => {
    const binary = mockBinary("echo 'parse error: unexpected token at line 5' >&2; exit 1")
    const plugin = ccss({ binary }) as any
    const ctx = pluginCtx()
    try { await plugin.load.call(ctx, "/tmp/test.ccss") } catch {}
    expect(ctx.errors[0]).toContain("parse error: unexpected token at line 5")
  })

  it("error message names the source file", async () => {
    const binary = mockBinary("exit 1")
    const plugin = ccss({ binary }) as any
    const ctx = pluginCtx()
    try { await plugin.load.call(ctx, "/tmp/my-component.ccss") } catch {}
    expect(ctx.errors[0]).toContain("/tmp/my-component.ccss")
  })

  it("error message is meaningful when binary does not exist", async () => {
    const plugin = ccss({ binary: "/nonexistent/ccss-binary-xyz" }) as any
    const ctx = pluginCtx()
    try { await plugin.load.call(ctx, "/tmp/test.ccss") } catch {}
    expect(ctx.errors[0]).toContain("ccss compiler failed")
  })

  it("error strips the query string from the reported file path", async () => {
    const binary = mockBinary("exit 1")
    const plugin = ccss({ binary }) as any
    const ctx = pluginCtx()
    try { await plugin.load.call(ctx, "/tmp/my-component.ccss?t=12345") } catch {}
    expect(ctx.errors[0]).toContain("/tmp/my-component.ccss")
    expect(ctx.errors[0]).not.toContain("?t=12345")
  })
})

// ── buildStart (batch pre-compile) ──────────────────────────────────────────────

describe("buildStart", () => {
  function captureWarnings(): { warnings: string[]; restore: () => void } {
    const warnings: string[] = []
    const orig = console.warn
    console.warn = (...args: unknown[]) => warnings.push(args.map(String).join(" "))
    return { warnings, restore: () => { console.warn = orig } }
  }

  it("warns when srcDir contains no .ccss files", async () => {
    const plugin = ccss({ binary: mockBinary("exit 0"), srcDir: "/nonexistent-src-dir-xyz" }) as any
    const { warnings, restore } = captureWarnings()
    try { await plugin.buildStart.call({}) } finally { restore() }
    expect(warnings.some((w) => w.includes("no .ccss files found"))).toBe(true)
  })

  it("compiles every .ccss file in one batch", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-batch-"))
    writeFileSync(join(dir, "a.ccss"), ".a { color: red; }")
    writeFileSync(join(dir, "b.ccss"), ".b { color: blue; }")
    const counter = join(dir, "count")
    writeFileSync(counter, "0")
    const binary = mockCompiler({ counter })
    const plugin = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))

    await plugin.buildStart.call(pluginCtx())

    // Both files compiled; artifacts present in the cache.
    expect(Number(readFileSync(counter, "utf-8"))).toBe(2)
    const cache = join(dir, ".cache", "dev")
    expect(existsSync(join(cache, "a.ts"))).toBe(true)
    expect(existsSync(join(cache, "b.ts"))).toBe(true)
  })

  it("skips files whose source is unchanged on a second run", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-skip-"))
    writeFileSync(join(dir, "a.ccss"), ".a { color: red; }")
    const counter = join(dir, "count")
    writeFileSync(counter, "0")
    const binary = mockCompiler({ counter })
    const plugin = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))

    await plugin.buildStart.call(pluginCtx())
    await plugin.buildStart.call(pluginCtx())
    // Second run is a cache hit — no recompile.
    expect(Number(readFileSync(counter, "utf-8"))).toBe(1)
  })

  it("rejects (fails the build) when compilation fails in production mode", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-prod-test-"))
    writeFileSync(join(dir, "comp.ccss"), ".btn { color: red; }")
    const binary = mockCompiler({ fail: "syntax error in comp.ccss" })
    const plugin = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    // isDevMode defaults to false (no configResolved) → production semantics.

    const ctx = pluginCtx()
    await expect(plugin.buildStart.call(ctx)).rejects.toThrow()
    expect(ctx.errors[0]).toContain("comp.ccss")
  })

  it("warns (does not reject) when compilation fails in dev mode", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-dev-test-"))
    writeFileSync(join(dir, "comp.ccss"), ".btn { color: red; }")
    const binary = mockCompiler({ fail: "syntax error" })
    const plugin = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))

    const { warnings, restore } = captureWarnings()
    let threw = false
    try { await plugin.buildStart.call(pluginCtx()) } catch { threw = true } finally { restore() }

    expect(threw).toBe(false)
    expect(warnings.some((w) => w.includes("comp.ccss"))).toBe(true)
  })
})

// ── declaration relocation (keep src clean) ─────────────────────────────────────

describe("declaration files live in the cache mirror, not the source tree", () => {
  it("writes *.ccss.d.ts into the <cache>/types mirror, and leaves the source tree alone", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-dts-"))
    writeFileSync(join(dir, "a.ccss"), ".a { color: red; }")
    mkdirSync(join(dir, "sub"), { recursive: true })
    writeFileSync(join(dir, "sub", "b.ccss"), ".b { color: blue; }")
    // One the project wrote itself.
    writeFileSync(join(dir, "a.ccss.d.ts"), "export {}")

    const plugin = ccss({ binary: mockCompiler(), srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))
    await plugin.buildStart.call(pluginCtx())

    // Declarations live in the mirror, keyed relative to srcDir (mode-independent,
    // so under /types not /dev).
    const typesDir = join(dir, ".cache", "types")
    expect(existsSync(join(typesDir, "a.ccss.d.ts"))).toBe(true)
    expect(existsSync(join(typesDir, "sub", "b.ccss.d.ts"))).toBe(true)
    // Nothing is written or deleted beside the sources.
    expect(readFileSync(join(dir, "a.ccss.d.ts"), "utf8")).toBe("export {}")
    expect(existsSync(join(dir, "sub", "b.ccss.d.ts"))).toBe(false)
    // Every write renamed its temporary into place.
    expect(existsSync(join(dir, ".cache", "dev", "manifest.json"))).toBe(true) // serve: the dev cache
    expect(temporaries(dir)).toEqual([])
  })

  it("removes a mirror declaration when its source .ccss is deleted", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-dts-stale-"))
    writeFileSync(join(dir, "keep.ccss"), ".keep { color: red; }")
    writeFileSync(join(dir, "gone.ccss"), ".gone { color: blue; }")
    const cacheDir = join(dir, ".cache")
    const make = () => {
      const p = ccss({ binary: mockCompiler(), srcDir: dir, cacheDir }) as any
      p.configResolved(SERVE(dir))
      return p
    }

    await make().buildStart.call(pluginCtx())
    const typesDir = join(cacheDir, "types")
    expect(existsSync(join(typesDir, "gone.ccss.d.ts"))).toBe(true)

    // Delete the source and rebuild — the orphaned mirror declaration is swept.
    unlinkSync(join(dir, "gone.ccss"))
    await make().buildStart.call(pluginCtx())
    expect(existsSync(join(typesDir, "gone.ccss.d.ts"))).toBe(false)
    expect(existsSync(join(typesDir, "keep.ccss.d.ts"))).toBe(true)
  })
})

// ── stale-cache fingerprint guard ───────────────────────────────────────────────

describe("binary fingerprint cache guard", () => {
  it("recompiles everything when the compiler binary changes", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-fp-"))
    writeFileSync(join(dir, "a.ccss"), ".a { color: red; }")
    const counter = join(dir, "count")
    writeFileSync(counter, "0")
    const binary = mockCompiler({ counter })

    // First server: compiles once, then a second buildStart is a cache hit.
    const p1 = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    p1.configResolved(SERVE(dir))
    await p1.buildStart.call(pluginCtx())
    await p1.buildStart.call(pluginCtx())
    expect(Number(readFileSync(counter, "utf-8"))).toBe(1)

    // Rebuild the binary (changes its size, hence its fingerprint). A *new* plugin
    // instance must treat the existing cache as stale and recompile.
    appendFileSync(binary, "\n// rebuilt\n")
    const p2 = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    p2.configResolved(SERVE(dir))
    await p2.buildStart.call(pluginCtx())
    expect(Number(readFileSync(counter, "utf-8"))).toBe(2)
  })
})

// ── HMR strategy: granular vs full reload ───────────────────────────────────────

describe("handleHotUpdate strategy", () => {
  async function setup(initialSource: string) {
    const dir = mkdtempSync(join(tmpdir(), "ccss-hmr-"))
    const file = join(dir, "x.ccss")
    writeFileSync(file, initialSource)
    const binary = mockCompiler()
    const plugin = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))
    await plugin.buildStart.call(pluginCtx())
    return { dir, file, plugin }
  }

  async function hmr(plugin: any, file: string, nextSource: string) {
    writeFileSync(file, nextSource)
    const { server, messages } = fakeServer()
    const result = await plugin.handleHotUpdate.handler({
      file,
      server,
      read: async () => readFileSync(file, "utf-8"),
    })
    return { result, messages }
  }

  it("does a granular HMR update when export names are stable", async () => {
    // Same export name (`foo`), different body → ts changes but bindings don't.
    const { plugin, file } = await setup("// exports: foo\n.v1 { color: red; }")
    const { result, messages } = await hmr(plugin, file, "// exports: foo\n.v2 { color: blue; }")

    expect(messages.some((m) => m.type === "full-reload")).toBe(false)
    expect(Array.isArray(result)).toBe(true)
    expect((result as unknown[]).length).toBeGreaterThan(0) // affected modules returned
  })

  it("does a full reload when a value export is added", async () => {
    const { plugin, file } = await setup("// exports: foo\n.v1 { color: red; }")
    const { messages } = await hmr(plugin, file, "// exports: foo bar\n.v1 { color: red; }")

    expect(messages.some((m) => m.type === "full-reload")).toBe(true)
  })

  it("does a full reload when a value export is removed", async () => {
    const { plugin, file } = await setup("// exports: foo bar\n.v1 { color: red; }")
    const { messages } = await hmr(plugin, file, "// exports: foo\n.v1 { color: red; }")

    expect(messages.some((m) => m.type === "full-reload")).toBe(true)
  })

  it("no-ops when the source is unchanged", async () => {
    const src = "// exports: foo\n.v1 { color: red; }"
    const { plugin, file } = await setup(src)
    const { result, messages } = await hmr(plugin, file, src)

    expect(messages.length).toBe(0)
    expect(result).toEqual([])
  })

  it("returns only the CSS module (not the JS module) on a CSS-only edit", async () => {
    // Value edit with a stable export set: CSS artifact changes, TS does not.
    // The JS module must be withheld — returning it can make Vite escalate a
    // CSS-only edit to a full page reload.
    const { plugin, file } = await setup("// exports: foo\n.v1 { color: red; }")
    const { result, messages } = await hmr(plugin, file, "// exports: foo\n.v1 { color: blue; }")

    expect(messages.some((m) => m.type === "full-reload")).toBe(false)
    const ids = (result as Array<{ id: string }>).map((m) => m.id)
    expect(ids.some((id) => id.endsWith(".utilities.css"))).toBe(true)
    expect(ids).not.toContain(file)
  })

  it("returns the JS module when the TS artifact changes", async () => {
    // `ts-rev` bumps the TS module without touching the export set, mirroring a
    // resolver-mapping change: consumers must re-render, so the JS module is
    // returned for Vite to propagate (no reload — export names are stable).
    const { plugin, file } = await setup("// exports: foo\n// ts-rev: 1\n.v1 { color: red; }")
    const { result, messages } = await hmr(plugin, file, "// exports: foo\n// ts-rev: 2\n.v1 { color: red; }")

    expect(messages.some((m) => m.type === "full-reload")).toBe(false)
    const ids = (result as Array<{ id: string }>).map((m) => m.id)
    expect(ids).toContain(file)
  })
})

// ── a change reaches the files that import it ──────────────────────────────────

describe("files that import an edited one", () => {
  it("recompiles them when it changes", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-imports-"))
    const material = join(dir, "material.ccss")
    const tile = join(dir, "tile.ccss")
    writeFileSync(material, ".material-base { display: flex; }")
    writeFileSync(tile, "@import './material.ccss';\n.tile { color: red; }")

    const counter = join(dir, "compile-count")
    writeFileSync(counter, "0")
    const binary = mockCompiler({ counter })
    const plugin = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))

    await plugin.buildStart.call(pluginCtx())
    const afterBuild = Number(readFileSync(counter, "utf-8"))
    expect(afterBuild).toBeGreaterThanOrEqual(2) // both files compiled

    // Mutate material so its source hash changes — else handleHotUpdate short-circuits.
    writeFileSync(material, ".material-base { display: flex; gap: 4px; }")
    const { server } = fakeServer()
    await plugin.handleHotUpdate.handler({
      file: material,
      server,
      read: async () => readFileSync(material, "utf-8"),
    })

    const afterCascade = Number(readFileSync(counter, "utf-8"))
    // The whole tree is built again: both files, so at least +2.
    expect(afterCascade - afterBuild).toBeGreaterThanOrEqual(2)
  })
})

// ── generated module shape: static string vs variant function ──────────────────
//
// Drives the *real* compiler binary through load() and asserts the transformed
// module exports the correct runtime shape: classes without variants are plain
// string constants; classes with variants are resolver functions.

describe("generated module exports (real compiler)", () => {
  // The release build, else the debug one, in the workspace's target/.
  const here = fileURLToPath(import.meta.url)
  const realBinary = [
    resolve(here, "../../../../target/release/ccss"),
    resolve(here, "../../../../target/debug/ccss"),
  ].find(existsSync)
  const maybe = realBinary ? it : it.skip
  if (!realBinary) {
    console.warn("[ccss test] skipping real-compiler tests; no built binary found")
  }

  async function loadModule(src: string): Promise<string> {
    const dir = mkdtempSync(join(tmpdir(), "ccss-shape-"))
    const file = join(dir, "styles.ccss")
    writeFileSync(file, src)
    const plugin = ccss({ binary: realBinary, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))
    const ctx = pluginCtx()
    const code = await plugin.load.call(ctx, file)
    if (ctx.errors.length) throw new Error(ctx.errors.join("\n"))
    return code as string
  }

  maybe("a class with no variants is exported as a string constant", async () => {
    const code = await loadModule(".button { color: red; }")
    expect(code).toMatch(/export const buttonStyles = "[^"]+"/)
    expect(code).not.toContain("createResolver")
    expect(code).not.toMatch(/buttonStyles\s*=\s*\(/)
  })

  maybe("a class with variants is exported as a resolver function", async () => {
    const code = await loadModule(
      ".card { @variants { size { sm { padding: 4px; } lg { padding: 16px; } } } }",
    )
    expect(code).toContain("createResolver(_card)")
    expect(code).toMatch(/export const cardStyles = \(/)
  })

  maybe("a mixed file exports a string and a function side by side", async () => {
    const code = await loadModule(
      ".label { color: gray; }\n" +
        ".card { @variants { size { sm { padding: 4px; } lg { padding: 16px; } } } }",
    )
    expect(code).toMatch(/export const labelStyles = "[^"]+"/)
    expect(code).toContain("createResolver(_card)")
    expect(code).toMatch(/export const cardStyles = \(/)
  })
})

describe.each([
  { path: "one-shot build", daemon: false },
  { path: "daemon", daemon: true },
])("a file deleted during a hot update's rebuild, $path (real compiler)", ({ daemon }) => {
  const here = fileURLToPath(import.meta.url)
  const realBinary = [
    resolve(here, "../../../../target/release/ccss"),
    resolve(here, "../../../../target/debug/ccss"),
  ].find(existsSync)
  const maybe = realBinary ? it : it.skip

  maybe("the others still hot-update, with one warning and no error overlay", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-deleted-"))
    const a = join(dir, "a.ccss")
    const b = join(dir, "b.ccss")
    writeFileSync(a, ".a { color: red; }")
    writeFileSync(b, ".b { color: blue; }")
    // The real compiler, but `b.ccss` goes between the plugin's walk and the build: a one-shot
    // build's start, or the end of the daemon's request.
    const binary = mockBinary(
      `case "$*" in *--daemon*) while IFS= read -r l; do [ "$l" = END ] && rm -f '${b}'; printf '%s\\n' "$l"; done | ` +
        `'${realBinary}' "$@"; exit ;; *--build*) rm -f '${b}' ;; esac\nexec '${realBinary}' "$@"`,
    )
    const plugin = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache"), daemon }) as any
    plugin.configResolved(SERVE(dir))
    await plugin.buildStart.call(pluginCtx())
    writeFileSync(b, ".b { color: blue; }") // buildStart's build took it: put it back

    writeFileSync(a, ".a { color: green; }")
    const { server, messages } = fakeServer()
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {})
    try {
      const result = await plugin.handleHotUpdate.handler({ file: a, server, read: async () => readFileSync(a, "utf-8") })
      expect(existsSync(b)).toBe(false)
      expect(messages.filter((m) => m.type === "error")).toEqual([])
      expect(messages.some((m) => m.type === "full-reload")).toBe(false)
      const ids = (result as Array<{ id: string }>).map((m) => m.id)
      expect(ids.some((id) => id.endsWith("a.utilities.css"))).toBe(true)
      const lines = warn.mock.calls.map((c) => String(c[0])).filter((l) => l.includes("b.ccss"))
      expect(lines).toEqual([`[ccss] ${b} was deleted during the rebuild; skipped`])
    } finally {
      warn.mockRestore()
      plugin.closeBundle()
    }
  })
})

describe("production build: the whole tree, then the modules (real compiler)", () => {
  const here = fileURLToPath(import.meta.url)
  const realBinary = [
    resolve(here, "../../../../target/release/ccss"),
    resolve(here, "../../../../target/debug/ccss"),
  ].find(existsSync)
  const maybe = realBinary ? it : it.skip

  const BUILD = (root: string) => ({
    command: "build" as const,
    root,
    server: { fs: { allow: [] as string[] } },
  })

  /** A project in a temp dir: `files` by path relative to it. */
  function project(files: Record<string, string>): string {
    const dir = mkdtempSync(join(tmpdir(), "ccss-prod-"))
    for (const [rel, src] of Object.entries(files)) {
      mkdirSync(resolve(dir, rel, ".."), { recursive: true })
      writeFileSync(join(dir, rel), src)
    }
    return dir
  }

  /** The prefix a build named its classes with: its layer order's top layer, after the app's. */
  const prefixOf = (cache: string) =>
    readFileSync(join(cache, "sheet", "ccss.layers.css"), "utf-8").match(/^@layer base,([\w-]+)\./)![1]

  /** The CSS a module imports, in order. */
  const cssImports = (code: string) => [...code.matchAll(/import "([^"]+\.css)"/g)].map((m) => m[1])

  /** The layer names `css` declares, by first appearance (statements and blocks): its order. */
  const declared = (css: string) => {
    const names: string[] = []
    for (const m of css.matchAll(/@layer\s+([^;{]+)[;{]/g))
      for (const n of m[1].split(",").map((x) => x.trim())) if (!names.includes(n)) names.push(n)
    return names
  }

  for (const resolution of ["global", "scoped"] as const) {
    maybe(`${resolution}: every file is compiled before the first module loads, with short names and one sheet`, async () => {
      const dir = project({
        "src/a.ccss": ".a { color: red; padding: 1px; }",
        "src/b.ccss": ".b { color: red; margin: 2px; }",
        "ccss.json": JSON.stringify({ resolution }),
      })
      const cache = join(dir, ".cache")
      const plugin = ccss({ binary: realBinary, srcDir: join(dir, "src"), cacheDir: cache }) as any
      plugin.configResolved(BUILD(dir))
      await plugin.buildStart.call(pluginCtx())

      // Before any module loads, both are written, named after the prefix (by default two
      // characters hashed from the package's name, a letter first).
      const p = prefixOf(cache)
      expect(p).toMatch(/^[A-Za-z][\w-]$/)
      for (const stem of ["a", "b"]) {
        expect(readFileSync(join(cache, "src", `${stem}.ts`), "utf-8")).toMatch(
          new RegExp(`${stem}Styles = "${p}[\\w-]+ ${p}[\\w-]+"`),
        )
      }
      // The atom both use is written once.
      const whole = readFileSync(join(cache, "sheet", "ccss.css"), "utf-8")
      expect(whole.match(/color:red/g)?.length).toBe(1)

      // Loading compiles nothing more, and imports its atom sheets, then its own rules; each
      // starts with the layer order (its own rules may be none: every one an atom).
      const ts = join(cache, "src", "a.ts")
      const before = statSync(ts).mtimeMs
      const code = await plugin.load.call(pluginCtx(), join(dir, "src", "a.ccss"))
      expect(statSync(ts).mtimeMs).toBe(before)
      const css = cssImports(code)
      expect(css.slice(0, -1).every((c) => /\/sheet\/ccss\.[\w-]+\.css$/.test(c))).toBe(true)
      expect(css.at(-1)).toMatch(/\/src\/a\.utilities\.css$/)
      expect(css.length).toBeGreaterThan(2)
      const order = readFileSync(join(cache, "sheet", "ccss.layers.css"), "utf-8")
      for (const c of css) {
        const part = readFileSync(join(dir, c), "utf-8")
        expect(part === "" || part.startsWith(order)).toBe(true)
      }
    })
  }

  for (const cssMinify of [true, false]) {
    maybe(`an app whose ccss modules all load in async chunks${cssMinify ? "" : ", CSS unminified"}: each CSS file declares the whole layer order`, async () => {
      const { build } = await import("vite")
      const dir = project({
        "index.html": '<!doctype html><html><body><script type="module" src="/main.js"></script></body></html>',
        "main.js": 'import("./a.js"); import("./b.js")',
        "a.js": 'import { aStyles } from "./src/a.ccss"; export default aStyles',
        "b.js": 'import { bStyles } from "./src/b.ccss"; export default bStyles',
        "src/a.ccss": ".a { color: red; padding: 1px; &:hover { color: blue; } }",
        "src/b.ccss": ".b { color: red; margin: 2px; @media (min-width: 40em) { margin: 4px; } }",
      })
      await build({
        root: dir,
        configFile: false,
        logLevel: "silent",
        plugins: [ccss({ binary: realBinary, srcDir: "src", cacheDir: ".cache" })],
        build: { outDir: "dist", cssMinify },
      })
      const assets = join(dir, "dist", "assets")
      const sheets = readdirSync(assets).filter((f) => f.endsWith(".css")).map((f) => readFileSync(join(assets, f), "utf-8"))
      // a's chunk, b's chunk and the atoms they share: none is the entry's, and any can load first.
      // Each declares every layer in order (Vite's minifier may fold the statement into the blocks
      // after it, keeping that order), and no statement twice.
      expect(sheets.length).toBeGreaterThanOrEqual(2)
      const order = declared(readFileSync(join(dir, ".cache", "sheet", "ccss.layers.css"), "utf-8"))
      expect(order.length).toBeGreaterThan(1)
      for (const css of sheets) {
        expect(declared(css)).toEqual(order)
        expect(layerStatementsOnce(css)).toBe(css)
        expect(layerBlocksJoined(css)).toBe(css)
      }
    }, 30_000)
  }

  maybe("an app sheet in @layer base sits under every ccss rule, whichever loads first", async () => {
    const { build } = await import("vite")
    const dir = project({
      "index.html": '<!doctype html><html><body><script type="module" src="/main.js"></script></body></html>',
      "main.js": 'import("./a.js"); import("./app.js")',
      "a.js": 'import { aStyles } from "./src/a.ccss"; export default aStyles',
      "app.js": 'import "./app.css"',
      "app.css": "@layer base { button { color: green; } }",
      "src/a.ccss": ".a { color: red; padding: 1px; }",
    })
    await build({
      root: dir,
      configFile: false,
      logLevel: "silent",
      plugins: [ccss({ binary: realBinary, srcDir: "src", cacheDir: ".cache" })],
      build: { outDir: "dist" },
    })
    const assets = join(dir, "dist", "assets")
    const sheets = readdirSync(assets)
      .filter((f) => f.endsWith(".css"))
      .map((f) => readFileSync(join(assets, f), "utf-8"))
    const app = sheets.find((c) => c.includes("green"))!
    const ours = sheets.find((c) => c.includes("color:red"))!
    expect(app).not.toBe(ours)
    // Two chunks, either first: ccss's names `base` first, so in both orders it ranks lowest.
    for (const page of [ours + app, app + ours]) {
      const order = declared(page)
      expect(order[0]).toBe("base")
      expect(order.length).toBeGreaterThan(1)
    }
  }, 30_000)

  maybe("appLayer renames the app's layer or drops it", async () => {
    for (const [appLayer, head] of [["reset", "@layer reset,"], [false, null]] as const) {
      const dir = project({ "src/a.ccss": ".a { color: red; }", "ccss.json": '{ "prefix": "p" }' })
      const cache = join(dir, ".cache")
      const plugin = ccss({ binary: realBinary, srcDir: join(dir, "src"), cacheDir: cache, appLayer }) as any
      plugin.configResolved(BUILD(dir))
      await plugin.buildStart.call(pluginCtx())
      const order = readFileSync(join(cache, "sheet", "ccss.layers.css"), "utf-8")
      expect(order.startsWith(head ?? "@layer p.")).toBe(true)
    }
  })

  maybe("a new prefix in ccss.json rebuilds a tree whose sources haven't changed", async () => {
    const dir = project({ "src/a.ccss": ".a { color: red; }" })
    const cache = join(dir, ".cache")
    for (const config of [null, '{ "prefix": "z_" }']) {
      if (config) writeFileSync(join(dir, "ccss.json"), config)
      const plugin = ccss({ binary: realBinary, srcDir: join(dir, "src"), cacheDir: cache }) as any
      plugin.configResolved(BUILD(dir))
      await plugin.buildStart.call(pluginCtx())
    }
    expect(readFileSync(join(cache, "src", "a.ts"), "utf-8")).toMatch(/aStyles = "z_[\w-]+"/)
  })

  maybe("inline in ccss.json, or a theme's new value, rebuilds classes whose own files haven't changed", async () => {
    const themes = (dark: string) =>
      `@palette[light] { --a-color: red; } @palette[dark] { --a-color: ${dark}; }`
    const dir = project({ "src/a.ccss": ".a { @inject { color; } }", "src/theme.ccss": themes("red") })
    const cache = join(dir, ".cache")
    const sheet = async (inline: string, dark: string) => {
      writeFileSync(join(dir, "ccss.json"), JSON.stringify({ inline, themeAxes: { palette: ["color"] } }))
      writeFileSync(join(dir, "src", "theme.ccss"), themes(dark))
      const plugin = ccss({ binary: realBinary, srcDir: join(dir, "src"), cacheDir: cache }) as any
      plugin.configResolved(BUILD(dir))
      await plugin.buildStart.call(pluginCtx())
      return readFileSync(join(cache, "sheet", "ccss.css"), "utf-8")
    }
    expect(await sheet("none", "red")).toContain("color:var(--a-color)")
    expect(await sheet("injected", "red")).not.toContain("--a-color")
    expect(await sheet("injected", "blue")).toContain("color:var(--a-color)")
    expect(await sheet("injected", "red")).not.toContain("--a-color")
    expect(await sheet("none", "red")).toContain("color:var(--a-color)")
  })

  maybe("an empty prefix leaves class names bare; the top layer keeps the default's name", async () => {
    const dir = project({ "src/a.ccss": ".a { color: red; }" })
    const cache = join(dir, ".cache")
    for (const config of [null, '{ "prefix": "" }']) {
      if (config) writeFileSync(join(dir, "ccss.json"), config)
      const plugin = ccss({ binary: realBinary, srcDir: join(dir, "src"), cacheDir: cache }) as any
      plugin.configResolved(BUILD(dir))
      await plugin.buildStart.call(pluginCtx())
      const p = prefixOf(cache)
      expect(p).toMatch(/^[A-Za-z][\w-]$/)
      expect(readFileSync(join(cache, "src", "a.ts"), "utf-8")).toMatch(config ? /aStyles = "[A-Za-z]"/ : new RegExp(`aStyles = "${p}[\\w-]"`))
    }
  })

  maybe("a file under extraSrcDirs is compiled with the rest, with short names, through a link too", async () => {
    // A workspace package, linked into node_modules as pnpm does; Vite names it by its real path.
    const dir = project({
      "src/a.ccss": ".a { color: red; }",
      "packages/lib/x.ccss": ".x { color: blue; }",
    })
    mkdirSync(join(dir, "node_modules"))
    symlinkSync(join(dir, "packages", "lib"), join(dir, "node_modules", "lib"))
    const cache = join(dir, ".cache")
    const plugin = ccss({
      binary: realBinary,
      srcDir: join(dir, "src"),
      extraSrcDirs: ["node_modules/lib"],
      cacheDir: cache,
    }) as any
    plugin.configResolved(BUILD(dir))
    await plugin.buildStart.call(pluginCtx())

    const warn = vi.spyOn(console, "warn").mockImplementation(() => {})
    try {
      const code = await plugin.load.call(pluginCtx(), join(dir, "packages", "lib", "x.ccss"))
      expect(warn).not.toHaveBeenCalled()
      expect(code).toMatch(new RegExp(`xStyles = "${prefixOf(cache)}[\\w-]+"`))
      expect(code).toMatch(/\/sheet\/ccss\.[\w-]+\.css"/)
    } finally {
      warn.mockRestore()
    }
  })

  maybe("a file outside the whole-tree build is compiled alone, with long names, and named in a warning", async () => {
    const dir = project({
      "src/a.ccss": ".a { color: red; }",
      "other/late.ccss": ".late { color: green; }",
    })
    const cache = join(dir, ".cache")
    const plugin = ccss({ binary: realBinary, srcDir: join(dir, "src"), cacheDir: cache }) as any
    plugin.configResolved(BUILD(dir))
    await plugin.buildStart.call(pluginCtx())

    const warnings: string[] = []
    const orig = console.warn
    console.warn = (...args: unknown[]) => warnings.push(args.map(String).join(" "))
    let code: string
    try {
      code = await plugin.load.call(pluginCtx(), join(dir, "other", "late.ccss"))
      await plugin.load.call(pluginCtx(), join(dir, "other", "late.ccss"))
    } finally {
      console.warn = orig
    }
    // Warned once, naming the file and the setting that includes it.
    expect(warnings.filter((w) => w.includes("late.ccss"))).toHaveLength(1)
    expect(warnings[0]).toContain("extraSrcDirs")

    // Hashed names, and a sheet of its own that draws it: its layer order, its rule.
    const ts = readFileSync(join(cache, "other", "late.ts"), "utf-8")
    const cls = ts.match(/lateStyles = "(u-[\w-]+)"/)?.[1]
    expect(cls).toBeDefined()
    const own = readFileSync(join(cache, "other", "late.utilities.css"), "utf-8")
    expect(own).toMatch(/^@layer /)
    expect(own).toContain(`.${cls}{color:green}`)
    // Its module imports only that sheet.
    const css = cssImports(code)
    expect(css).toHaveLength(1)
    expect(css[0]).toMatch(/\/other\/late\.utilities\.css$/)
  })
})

describe("layerStatementsOnce", () => {
  it("keeps the first copy of a top-level layer statement and drops the later ones", () => {
    const order = "@layer _a.b,_a.c;"
    const css = `${order}@layer _a.b{.x{color:red}}${order}@layer _a.c{.y{color:blue}}${order}`
    expect(layerStatementsOnce(css)).toBe(`${order}@layer _a.b{.x{color:red}}@layer _a.c{.y{color:blue}}`)
  })

  it("leaves other statements, statements in blocks, strings and comments alone", () => {
    const css = `@layer a;@layer b;@media print{@layer a;}.x::before{content:"@layer a;"}/* @layer a; */@layer a, b;`
    expect(layerStatementsOnce(css)).toBe(css)
  })
})

describe("layerBlocksJoined", () => {
  it("joins top-level blocks of one layer that meet, white space between them too", () => {
    const css = "@layer a,b;@layer a{.x{color:red}}@layer a{.y{color:blue}}\n@layer  a {.z{}}@layer b{.w{}}@layer a{.v{}}"
    expect(layerBlocksJoined(css)).toBe("@layer a,b;@layer a{.x{color:red}.y{color:blue}.z{}}@layer b{.w{}}@layer a{.v{}}")
  })

  it("keeps anonymous layers, nested blocks, strings and comments apart", () => {
    const css = `@layer{.a{}}@layer{.b{}}@media print{@layer a{.c{}}@layer a{.d{}}}@layer a{.e::before{content:"}@layer a{"}}/* x */@layer a{.f{}}`
    expect(layerBlocksJoined(css)).toBe(css)
  })
})

describe("writeAtomic", () => {
  it("writes a new file and replaces one, leaving no temporary", () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-atomic-"))
    const p = join(dir, "a.ccss.d.ts")
    writeAtomic(p, "one")
    writeAtomic(p, "two")
    expect(readFileSync(p, "utf8")).toBe("two")
    expect(readdirSync(dir)).toEqual(["a.ccss.d.ts"])
  })

  it("keeps the mode of a file that exists", () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-atomic-mode-"))
    const p = join(dir, "a.ccss.d.ts")
    writeFileSync(p, "one")
    chmodSync(p, 0o640)
    writeAtomic(p, "two")
    expect((statSync(p).mode & 0o777).toString(8)).toBe("640")
  })

  it("writes through a symlink, keeping the link", () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-atomic-link-"))
    const target = join(dir, "target.d.ts")
    const link = join(dir, "link.d.ts")
    writeFileSync(target, "one")
    symlinkSync(target, link)
    writeAtomic(link, "two")
    expect(lstatSync(link).isSymbolicLink()).toBe(true)
    expect(readFileSync(target, "utf8")).toBe("two")
    expect(readdirSync(dir).sort()).toEqual(["link.d.ts", "target.d.ts"])
  })

  it("removes its temporary when the rename fails", () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-atomic-fail-"))
    const p = join(dir, "a.ccss.d.ts")
    mkdirSync(p) // a folder where the file would go: the rename fails
    expect(() => writeAtomic(p, "two")).toThrow()
    expect(readdirSync(dir)).toEqual(["a.ccss.d.ts"])
  })

  it("is never read short by a reader polling it while it's rewritten", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-atomic-reader-"))
    const p = join(dir, "a.ccss.d.ts")
    const whole = ["a", "b"].map((c) => `export declare const ${c}: string\n`.repeat(64))
    writeAtomic(p, whole[0])
    const stop = new SharedArrayBuffer(4)
    const reader = new Worker(
      `const { parentPort, workerData } = require("node:worker_threads")
      const { readFileSync } = require("node:fs")
      const stop = new Int32Array(workerData.stop)
      let reads = 0, seen = [0, 0], short = []
      parentPort.postMessage("reading")
      while (Atomics.load(stop, 0) === 0) {
        reads++
        let b
        try { b = readFileSync(workerData.p, "utf8") } catch (e) { short.push(e.code); continue }
        if (b === workerData.whole[0]) seen[0]++
        else if (b === workerData.whole[1]) seen[1]++
        else short.push(b.length + " bytes")
      }
      parentPort.postMessage({ reads, seen, short: short.length, first: short.slice(0, 8) })`,
      { eval: true, workerData: { p, whole, stop } },
    )
    // A worker's messages arrive on later turns of the event loop: each `once` is set in time.
    expect((await once(reader, "message"))[0]).toBe("reading")
    for (let i = 0; i < 4000; i++) writeAtomic(p, whole[(i + 1) % 2])
    Atomics.store(new Int32Array(stop), 0, 1)
    const [{ reads, seen, short, first }] = await once(reader, "message")
    await reader.terminate()
    // Both versions were read, so it was rewritten while the reader polled; none read short.
    expect(seen[0] > 0 && seen[1] > 0, `reads of each version: ${seen}`).toBe(true)
    expect(short, `${short} of ${reads} reads weren't whole: ${first}`).toBe(0)
    expect(temporaries(dir)).toEqual([])
  }, 30_000)
})

// ── theme manifest → virtual:ccss-themes ─────────────────────────────────────────

describe("parseThemeManifest", () => {
  it("parses a well-formed manifest", () => {
    const m = parseThemeManifest(
      JSON.stringify({ alwaysOn: ["const.ccss"], axes: { palette: { dark: "p/dark.ccss" } } }),
    )
    expect(m.alwaysOn).toEqual(["const.ccss"])
    expect(m.axes.palette.dark).toBe("p/dark.ccss")
  })

  it("degrades to an empty manifest on null / corrupt / wrong-shape input", () => {
    expect(parseThemeManifest(null)).toEqual({ alwaysOn: [], axes: {} })
    expect(parseThemeManifest("{ not json")).toEqual({ alwaysOn: [], axes: {} })
    // Non-array alwaysOn and non-object axes are coerced away, not trusted.
    const m = parseThemeManifest(JSON.stringify({ alwaysOn: "nope", axes: 5 }))
    expect(m).toEqual({ alwaysOn: [], axes: {} })
  })
})

describe("generateThemeModule", () => {
  const cfg = { srcDir: "/proj/src", cacheDir: "/proj/.cache", root: "/proj" }

  it("imports the always-on sheets, and links each variant's compiled CSS when it's applied", () => {
    const manifest: ThemeManifestJson = {
      alwaysOn: ["const.ccss"],
      axes: { palette: { "cobalt-dark": "palette/dark.ccss" }, typography: { regular: "typo.ccss" } },
    }
    const code = generateThemeModule(manifest, cfg)

    // Chunk URL = cache artifact, root-relative (see artifactPaths/toViteImportPath).
    expect(code).toContain(`import "/.cache/src/const.utilities.css"`)
    expect(code).toContain(`import __url0 from "/.cache/src/palette/dark.utilities.css?url"`)
    expect(code).toContain(`"cobalt-dark": () => loadSheet(__url0)`)
    expect(code).toContain(`import __url1 from "/.cache/src/typo.utilities.css?url"`)
    expect(code).toContain(`"regular": () => loadSheet(__url1)`)
    expect(code).toContain(`import { createThemeRuntime, loadSheet } from "@ccss-lang/runtime/theme"`)
    expect(code).toContain(`export const theme = createThemeRuntime({ loaders })`)
    expect(code).toContain(`export const themeScript = ""`)
  })

  it("imports the variants a page can start in, and stores under the axis's key", () => {
    const manifest: ThemeManifestJson = {
      alwaysOn: [],
      axes: { palette: { light: "p/light.ccss", dark: "p/dark.ccss", sepia: "p/sepia.ccss" } },
    }
    const themes = { palette: { default: "light", dark: "dark", storageKey: "app-palette" } }
    const main = mainThemeRefs(manifest, themes, () => false)
    const prod = generateThemeModule(manifest, cfg, false, {}, main, themes)
    for (const name of ["light", "dark"]) {
      expect(prod).toContain(`import "/.cache/src/p/${name}.utilities.css"`)
      expect(prod).toContain(`"${name}": () => Promise.resolve()`)
    }
    expect(prod).toContain(`"sepia": () => loadSheet(__url0)`)
    expect(prod).toContain(`createThemeRuntime({ loaders, storageKeys: {"palette":"app-palette"} })`)
    // The script has the lazy one's URL where Vite puts it.
    expect(prod).toMatch(/export const themeScript = ".*\\"sepia\\":\\"" \+ __url0 \+ "\\".*"/)

    // Dev: into their <style>s as the module loads, with a stored lazy variant's awaited.
    const dev = generateThemeModule(manifest, cfg, true, {}, main, themes)
    expect(dev).toContain(`import __main0 from "/.cache/src/p/light.utilities.css?inline&v=`)
    expect(dev).toContain(`__apply("/.cache/src/p/light.utilities.css", __main0)`)
    expect(dev).toContain(`"sepia": () => __load("/.cache/src/p/sepia.utilities.css"`)
    expect(dev).toContain(`await Promise.all(["palette"].map(`)
  })

  it("emits a valid empty binding when there are no themes", () => {
    const code = generateThemeModule({ alwaysOn: [], axes: {} }, cfg)
    expect(code).toContain("export const loaders = {")
    expect(code).toContain("export const alwaysOn = []")
    expect(code).toContain("export const theme = createThemeRuntime({ loaders })")
  })

  it("dev mode emits managed-<style> loaders + an HMR handler for live theme edits", () => {
    const manifest: ThemeManifestJson = {
      alwaysOn: ["const.ccss"],
      axes: { palette: { "cobalt-dark": "palette/dark.ccss" } },
    }
    const code = generateThemeModule(manifest, cfg, /* dev */ true)
    // Chunks load as strings (?inline + mtime ?v= cache-buster) into a plugin-owned
    // <style>, keyed by the stable (query-less) URL.
    expect(code).toContain(`import("/.cache/src/palette/dark.utilities.css?inline&v=`)
    expect(code).toContain(`__load("/.cache/src/palette/dark.utilities.css"`)
    expect(code).toContain(`from "/.cache/src/const.utilities.css?inline&v=`) // always-on
    // The live-update channel.
    expect(code).toContain(`import.meta.hot.on("ccss:theme-update"`)
    expect(code).toContain(`data-ccss-theme`)
    // Prod output has no HMR handler.
    expect(generateThemeModule(manifest, cfg)).not.toContain("ccss:theme-update")
  })

  it("embeds supplied token CSS for SSR inlining via inlineCss()", () => {
    const manifest: ThemeManifestJson = {
      alwaysOn: [],
      axes: {
        palette: { "cobalt-dark": "palette/dark.ccss" },
        size: { golden: "size/golden.ccss" },
      },
    }
    const code = generateThemeModule(manifest, cfg, false, {
      "palette/dark.ccss": ":root[data-theme-palette=cobalt-dark]{--bg:#111}",
      "size/golden.ccss": ":root[data-theme-size=golden]{--size-element:2rem}",
    })
    // axis → variant → CSS text is embedded, and the inlineCss helper is exported.
    expect(code).toContain(`"cobalt-dark": ":root[data-theme-palette=cobalt-dark]{--bg:#111}"`)
    expect(code).toContain(`"golden": ":root[data-theme-size=golden]{--size-element:2rem}"`)
    expect(code).toContain("export function inlineCss(selection)")
  })

  it("omits inlineCss data for variants without supplied CSS (default empty map)", () => {
    const manifest: ThemeManifestJson = {
      alwaysOn: [],
      axes: { size: { golden: "size/golden.ccss" } },
    }
    // No css map → __inlineCss has no entries, but the export still exists.
    const code = generateThemeModule(manifest, cfg)
    expect(code).toContain("const __inlineCss = {\n\n}")
    expect(code).toContain("export function inlineCss(selection)")
  })
})

describe("the variant a page starts in", () => {
  const manifest: ThemeManifestJson = {
    alwaysOn: ["const.ccss"],
    axes: {
      palette: { light: "theme.ccss", dark: "theme.ccss", sepia: "sepia.ccss", "</script>": "odd.ccss" },
      size: { golden: "size.ccss", small: "card.ccss" },
    },
  }
  const hasClasses = (ref: string) => ref === "card.ccss"

  it("goes in the main CSS, with the always-on sheets and those with classes", () => {
    const themes = { palette: { default: "light", light: "light", dark: "dark" } }
    expect([...mainThemeRefs(manifest, themes, hasClasses)]).toEqual(["const.ccss", "theme.ccss", "card.ccss"])
    expect([...mainThemeRefs(manifest, {}, hasClasses)]).toEqual(["const.ccss", "card.ccss"])
  })

  it("is an error where the project has no such axis or variant", () => {
    expect(themeStartErrors({ palette: { default: "light", dark: "dark" }, size: { default: "golden" } }, manifest)).toEqual([])
    expect(
      themeStartErrors({ mood: { default: "light" }, size: { default: "gold", light: "gold", dark: "small" } }, manifest),
    ).toEqual([
      "the `themes` option names the axis `mood`, and no .ccss file has an `@mood[…]` block",
      "the `themes` option names `@size[gold]`, and `size` has golden, small",
    ])
  })

  it.each([
    ["golden", 'the `themes` option takes an object for each axis: write `size: { default: "golden" }`'],
    [{ light: "golden" }, 'the `themes` option needs a `default` for `size`, the variant it starts in: `size: { default: "<variant>" }`'],
    [null, 'the `themes` option needs a `default` for `size`, the variant it starts in: `size: { default: "<variant>" }`'],
    [{ default: "golden", dark: true }, "the `themes` option's `dark` for `size` isn't a string"],
    [{ default: "golden", key: "x" }, "the `themes` option has no `key`, given for `size`: an axis takes `default`, `light`, `dark`, `storageKey`"],
    [{ default: "golden", dark: undefined }, undefined],
  ])("an entry of another shape is an error that names the shape: %j", (start, error) => {
    expect(themeStartErrors({ size: start as ThemeStart }, manifest)).toEqual(error === undefined ? [] : [error])
  })

  /**
   * What the script does in a page: the attributes it sets, what it writes, and the stylesheets it
   * adds to the `<head>`. `sheets` has the URLs of those already in the page.
   */
  function run(
    themes: Record<string, ThemeStart>,
    page: { prefers?: "light" | "dark"; stored?: Record<string, string> | null; parsed?: boolean; sheets?: string[] },
  ): { attributes: Record<string, string>; written: string; added: string[] } {
    const attributes: Record<string, string> = {}
    let written = ""
    const added: string[] = []
    const link = () => ({
      rel: "", crossOrigin: "", href: "", nonce: "",
      setAttribute(name: "nonce", value: string) { this[name] = value },
      get outerHTML() { return `<link rel="${this.rel}" crossorigin="${this.crossOrigin}" href="${this.href}" nonce="${this.nonce}">` },
    })
    const script = firstPaintScript(manifest, themes, mainThemeRefs(manifest, themes, hasClasses), false)
    expect(script).not.toContain("</script>")
    runInNewContext(script, {
      document: {
        currentScript: { nonce: "abc" },
        documentElement: { setAttribute: (name: string, value: string) => void (attributes[name] = value) },
        readyState: page.parsed ? "interactive" : "loading",
        createElement: link,
        querySelectorAll: () => (page.sheets ?? []).map((href) => ({ href })),
        head: { appendChild: (el: ReturnType<typeof link>) => void added.push(el.outerHTML) },
        write: (html: string) => void (written += html),
      },
      matchMedia: (query: string) => ({ matches: query === `(prefers-color-scheme: ${page.prefers})` }),
      // Storage that's off throws at its first use.
      ...(page.stored === null ? {} : { localStorage: { getItem: (key: string) => page.stored?.[key] ?? null } }),
    })
    return { attributes, written, added }
  }
  const both = { palette: { default: "sepia", light: "light", dark: "dark", storageKey: "app-palette" } }

  it.each([
    ["the stored one, over the preference", { prefers: "light", stored: { "app-palette": "dark" } }, "dark"],
    ["the preference's", { prefers: "dark" }, "dark"],
    ["the preference's", { prefers: "light" }, "light"],
    ["the default, with no preference", {}, "sepia"],
    ["the preference's, where the stored one is gone", { prefers: "dark", stored: { "app-palette": "mauve" } }, "dark"],
    ["the preference's, where an object has the stored name", { prefers: "dark", stored: { "app-palette": "toString" } }, "dark"],
    ["the preference's, where storage is off", { prefers: "dark", stored: null }, "dark"],
  ] as const)("is %s", (_, page, variant) => {
    expect(run(both, page)).toEqual({ attributes: { "data-theme-palette": variant }, written: "", added: [] })
  })

  it("is the default where the option names none for the preference, and nothing stored counts without a key", () => {
    const themes = { palette: { default: "light", dark: "dark" }, size: { default: "golden" } }
    expect(run(themes, { prefers: "light", stored: { "": "sepia" } }).attributes).toEqual({
      "data-theme-palette": "light",
      "data-theme-size": "golden",
    })
    expect(run(themes, { prefers: "dark" }).attributes["data-theme-palette"]).toBe("dark")
  })

  it("has its CSS written after the script, with its nonce, where it's stored and not in the main CSS", () => {
    const themes = { palette: { ...both.palette, default: "light" } }
    const page = { prefers: "dark", stored: { "app-palette": "sepia" } } as const
    const attributes = { "data-theme-palette": "sepia" }
    const url = `__CCSS_THEME_SHEET_${Buffer.from("sepia.ccss").toString("hex")}__`
    const sheet = `<link rel="stylesheet" crossorigin="" href="${url}" nonce="abc">`
    expect(run(themes, page)).toEqual({ attributes, written: sheet, added: [] })
    // Run once the page is parsed, when a write would replace it: added to the head, once.
    expect(run(themes, { ...page, parsed: true })).toEqual({ attributes, written: "", added: [sheet] })
    expect(run(themes, { ...page, parsed: true, sheets: [url] })).toEqual({ attributes, written: "", added: [] })
  })

  it("asks for Vite's page hook only where the option is given", () => {
    expect(ccss().transformIndexHtml).toBeUndefined()
    expect(ccss({ themes: { palette: { default: "light" } } }).transformIndexHtml).toBeDefined()
  })
})

describe("generateThemeDts", () => {
  it("emits a ThemeAxes union per axis and an ambient module declaration", () => {
    const dts = generateThemeDts({
      alwaysOn: [],
      axes: { palette: { "cobalt-dark": "x", "cobalt-light": "y" }, typography: { regular: "z" } },
    })
    expect(dts).toContain(`"palette": "cobalt-dark" | "cobalt-light";`)
    expect(dts).toContain(`"typography": "regular";`)
    expect(dts).toContain(`declare module "virtual:ccss-themes"`)
    expect(dts).toContain(`TypedThemeRuntime<ThemeAxes>`)
    expect(dts).toContain(`export function inlineCss(selection: Partial<ThemeAxes>): string;`)
    expect(dts).toContain(`export const themeScript: string;`)
    // Must be a *script* (no top-level import/export) so the ambient module is
    // global; a top-level statement would demote it to a module augmentation.
    expect(dts).not.toMatch(/^(import|export)\b/m)
  })

  it("emits a Theme<Axis>Options alias and a ThemeContextDataAttributes bag", () => {
    const dts = generateThemeDts({
      alwaysOn: [],
      axes: {
        palette: { "cobalt-dark": "x", "cobalt-light": "y" },
        "border-color": { thin: "z" },
      },
    })
    // PascalCased axis name; leaf-variant union as the alias body.
    expect(dts).toContain(`export type ThemePaletteOptions = "cobalt-dark" | "cobalt-light";`)
    // Hyphenated axis → PascalCase across the hyphen.
    expect(dts).toContain(`export type ThemeBorderColorOptions = "thin";`)
    // Attribute bag keyed by data-theme-<axis>, typed to the matching alias.
    expect(dts).toContain(`export interface ThemeContextDataAttributes {`)
    expect(dts).toContain(`"data-theme-palette"?: ThemePaletteOptions;`)
    expect(dts).toContain(`"data-theme-border-color"?: ThemeBorderColorOptions;`)
    // Still a script, so the ambient module stays global.
    expect(dts).not.toMatch(/^(import|export)\b/m)
  })

  it("models an empty project as Record<string, never>", () => {
    const dts = generateThemeDts({ alwaysOn: [], axes: {} })
    expect(dts).toContain("export type ThemeAxes = Record<string, never>;")
    // No axes → no option aliases, but the (empty) attribute bag still emits.
    expect(dts).not.toContain("Options =")
    expect(dts).toContain("export interface ThemeContextDataAttributes {")
  })
})

// ── rendering on the server (real compiler) ──────────────────────────────────
//
// A framework that renders pages on the server takes a page's CSS from the server's modules, or
// from the CSS its server build writes. A `.ccss` import is in both, as a stylesheet's is.
describe("rendering on the server (real compiler)", () => {
  const here = fileURLToPath(import.meta.url)
  const realBinary = [
    resolve(here, "../../../../target/release/ccss"),
    resolve(here, "../../../../target/debug/ccss"),
  ].find(existsSync)
  const maybe = realBinary ? it : it.skip

  /** An app whose server renders `.page` and a stylesheet's `.plain`; how Vite is told of it. */
  function app() {
    const root = realpathSync(mkdtempSync(join(tmpdir(), "ccss-server-")))
    const files = {
      "src/server.js": 'import { pageStyles } from "./page.ccss"\nimport "./plain.css"\nexport const render = () => pageStyles\n',
      "src/page.ccss": ".page { padding: 4px; }",
      "src/plain.css": ".plain { gap: 9px; }",
    }
    mkdirSync(join(root, "src"))
    for (const [rel, src] of Object.entries(files)) writeFileSync(join(root, rel), src)
    const plugins: Plugin[] = [ccss({ binary: realBinary, srcDir: "src", cacheDir: ".cache" })]
    return { root, configFile: false as const, logLevel: "silent" as const, plugins }
  }

  maybe("in dev, the server's modules hold a .ccss module's CSS", async () => {
    const server = await createServer({ ...app(), appType: "custom", server: { middlewareMode: true, ws: false } })
    try {
      const { render } = await server.ssrLoadModule("/src/server.js")
      expect(render()).toBe("page")
      const css: string[] = []
      const seen = new Set<EnvironmentModuleNode>()
      const walk = (m: EnvironmentModuleNode) => {
        if (seen.has(m)) return
        seen.add(m)
        if (m.file?.endsWith(".css")) css.push(basename(m.file))
        m.importedModules.forEach(walk)
      }
      walk((await server.environments.ssr.moduleGraph.getModuleByUrl("/src/server.js"))!)
      expect(css).toEqual(["page.utilities.css", "plain.css"])
    } finally {
      await server.close()
    }
  }, 30_000)

  maybe("asks which of a page's classes nothing orders", async () => {
    const { root } = app()
    writeFileSync(join(root, "src/tight.ccss"), ".tight { padding: 0; }")
    const ask = (uses: string[]) => askUnordered(realBinary!, ["--src-dir", join(root, "src")], uses, ["page tight", "page plain"])
    expect(await ask([])).toEqual([{ later: "tightStyles", earlier: "pageStyles", prop: "padding", list: "page tight" }])
    expect(await ask(["tightStyles\tpageStyles"])).toEqual([])
  })

  maybe("only dev's module reads the page's class lists", async () => {
    const config = app()
    const server = await createServer({ ...config, appType: "custom", server: { middlewareMode: true, ws: false } })
    try {
      expect((await server.transformRequest("/src/page.ccss"))?.code).toContain(MET_ID)
      expect((await server.transformRequest(MET_ID))?.code).toContain(MET_EVENT)
    } finally {
      await server.close()
    }
    await build({ ...config, build: { lib: { entry: "src/server.js", formats: ["es"], cssFileName: "page" }, outDir: "dist" } })
    const written = readdirSync(join(config.root, "dist"), { recursive: true }) as string[]
    for (const f of written) expect(readFileSync(join(config.root, "dist", f), "utf-8"), f).not.toContain(MET_EVENT)
  }, 30_000)

  /** `config`'s dev server once a page has loaded `url`: what it sends the page, and a save of a file. */
  async function devPage(config: ReturnType<typeof app>, url: string) {
    // No watcher: it would see the stylesheets written in this app's cache, which an app's own
    // doesn't (node_modules/.cache).
    const server = await createServer({
      ...config,
      oxc: { jsx: { runtime: "classic", pragma: "h" } },
      appType: "custom",
      server: { middlewareMode: true, ws: false, watch: null },
    })
    const seen = new Set<string>()
    const load = async (url: string) => {
      if (seen.has(url)) return
      seen.add(url)
      await server.transformRequest(url)
      const m = await server.environments.client.moduleGraph.getModuleByUrl(url)
      for (const next of m?.importedModules ?? []) if (next.type !== "asset") await load(next.url)
    }
    await load(url)
    const send = vi.spyOn(server.environments.client.hot, "send")
    const save = (rel: string, src: string) => {
      writeFileSync(join(config.root, rel), src)
      server.watcher.emit("change", join(config.root, rel))
    }
    return { server, save, sent: () => JSON.stringify(send.mock.calls) }
  }

  maybe("in dev, a class passed in another's place is ordered though another plugin picks its file's modules", async () => {
    const config = app()
    const page = (name: string) => `import { Row } from "./Row"
import { tightStyles, wideStyles } from "./sizes.ccss"
export const styles = { tightStyles, wideStyles }
export const render = () => <Row className={${name}} />
import.meta.hot?.accept()
`
    const files = {
      "src/row.ccss": ".row { padding: 4px; }",
      "src/sizes.ccss": ".tight { padding: 0; }\n.wide { padding: 9px; }",
      "src/Row.jsx": 'import { rowStyles } from "./row.ccss"\nexport const Row = ({ className }) => <i className={[rowStyles, className].join(" ")} />\n',
      "src/page.jsx": page("tightStyles"),
    }
    for (const [rel, src] of Object.entries(files)) writeFileSync(join(config.root, rel), src)
    // Vue's plugin does this for a .vue file.
    config.plugins.push({ name: "own-modules", handleHotUpdate: ({ file, modules }) => modules.filter((m) => m.file === file) })
    const { server, save, sent } = await devPage(config, "/src/page.jsx")
    try {
      save("src/page.jsx", page("wideStyles"))
      await vi.waitFor(() => {
        expect(sent()).toContain("sizes.utilities.css")
        expect(sent()).toContain("page.jsx")
      }, { timeout: 5000 })
      expect(sent()).not.toContain("full-reload")
    } finally {
      await server.close()
    }
  }, 30_000)

  maybe("in dev, a .ccss file nothing imports reloads no page, though a plugin before this one would", async () => {
    const config = app()
    writeFileSync(join(config.root, "src/unused.ccss"), ".unused { gap: 1px; }")
    // Tailwind's plugin does this: it has Vite watch each file it scans, with no module of the file's own.
    const asked: number[] = []
    config.plugins.unshift({
      name: "reload-assets",
      enforce: "pre",
      transform(_, id) {
        if (id.endsWith("plain.css")) this.addWatchFile(join(config.root, "src/unused.ccss"))
      },
      hotUpdate({ modules }) {
        if (this.environment.name === "client") asked.push(modules.length)
        if (!modules.length || modules.some((m) => m.type !== "asset")) return
        this.environment.hot.send({ type: "full-reload" })
        return []
      },
    })
    const { server, save, sent } = await devPage(config, "/src/server.js")
    try {
      save("src/unused.ccss", ".unused { gap: 2px; }")
      await vi.waitFor(() => expect(asked).toEqual([0]), { timeout: 5000 })
      expect(sent()).not.toContain("full-reload")
    } finally {
      await server.close()
    }
  }, 30_000)

  maybe("a server build gives classes the names the page's build does", async () => {
    const config = app()
    const row = (list: string) => `import { firstStyles } from "@/row.ccss"\nexport const Row = ({ className }) => <i className={${list}} />\n`
    const files = {
      "package.json": JSON.stringify({ name: "page", type: "module", imports: { "#row": { browser: "./src/Row.jsx", default: "./src/Skeleton.jsx" } } }),
      // `first` and `third` share a rule until the page's Row says that `second` goes between them.
      "src/row.ccss": ".first { padding: 4px; }\n.second { padding: 0; }\n.third { padding: 4px; }\n.other { margin: 1px; }",
      "src/Row.jsx": row('[firstStyles, className].join(" ")'),
      "src/Skeleton.jsx": row("firstStyles"),
      "src/Cell.jsx": 'import { secondStyles } from "@/row.ccss"\nexport const Cell = ({ className }) => <b className={[secondStyles, className].join(" ")} />\n',
      "src/page.jsx": `import { Row } from "#row"
import { Cell } from "@/Cell"
import { firstStyles, secondStyles, thirdStyles, otherStyles } from "@/row.ccss"
const h = (type, props) => (typeof type === "function" ? type(props) : props.className)
export const names = { firstStyles, secondStyles, thirdStyles, otherStyles }
export const render = () => [<Row className={secondStyles} />, <Cell className={thirdStyles} />]
`,
    }
    for (const [rel, src] of Object.entries(files)) writeFileSync(join(config.root, rel), src)
    const names = async (outDir: string, options: object) => {
      await build({
        ...config,
        // Each of an app's builds has a plugin of its own.
        plugins: [ccss({ binary: realBinary, srcDir: "src", cacheDir: ".cache" })],
        resolve: { alias: { "@": join(config.root, "src") } },
        oxc: { jsx: { runtime: "classic", pragma: "h" } },
        build: { ...options, outDir },
      })
      return (await import(join(config.root, outDir, "page.js"))).names
    }
    const page = await names("dist/page", { lib: { entry: "src/page.jsx", formats: ["es"], cssFileName: "page" } })
    expect(page.thirdStyles).not.toBe(page.firstStyles)
    expect(await names("dist/server", { ssr: "src/page.jsx" })).toEqual(page)
  }, 30_000)

  for (const ssrEmitAssets of [true, false]) {
    maybe(`a server build ${ssrEmitAssets ? "that writes its CSS has" : "that writes no CSS runs without"} a .ccss module's`, async () => {
      const config = app()
      await build({ ...config, build: { ssr: "src/server.js", outDir: "dist", ssrEmitAssets } })
      const written = readdirSync(join(config.root, "dist"), { recursive: true }) as string[]
      const css = written.filter((f) => f.endsWith(".css")).map((f) => readFileSync(join(config.root, "dist", f), "utf-8")).join("")
      const { render } = await import(join(config.root, "dist", written.find((f) => /server\.m?js$/.test(f))!))
      expect(render()).toMatch(/^[\w-]+$/)
      if (ssrEmitAssets) {
        expect(css).toContain(`.${render()}{padding:4px}`)
        expect(css).toContain(".plain{gap:9px}")
      } else expect(css).toBe("")
    }, 30_000)
  }
})

describe("virtual:ccss-themes (real compiler)", () => {
  const here = fileURLToPath(import.meta.url)
  const realBinary = [
    resolve(here, "../../../../target/release/ccss"),
    resolve(here, "../../../../target/debug/ccss"),
  ].find(existsSync)
  const maybe = realBinary ? it : it.skip
  if (!realBinary) console.warn("[ccss test] skipping real-compiler theme tests; no built binary found")

  maybe("buildStart writes the manifest + d.ts, and the virtual module imports each chunk", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-themes-"))
    writeFileSync(join(dir, "palette.ccss"), "@palette[cobalt-dark] { --c: #000; }")
    writeFileSync(join(dir, "typo.ccss"), "@typography[regular] { --f: sans; }")
    writeFileSync(join(dir, "const.ccss"), "@constants { --z: 1; }")

    const cacheDir = join(dir, ".cache")
    const plugin = ccss({ binary: realBinary, srcDir: dir, cacheDir }) as any
    plugin.configResolved(SERVE(dir))
    await plugin.buildStart.call(pluginCtx())

    // Compiler emitted the project-wide manifest + typed declaration into the cache.
    const devCache = join(cacheDir, "dev")
    const manifest = JSON.parse(readFileSync(join(devCache, "themes.json"), "utf-8"))
    expect(manifest.axes.palette["cobalt-dark"]).toBe("palette.ccss")
    expect(manifest.alwaysOn).toContain("const.ccss")
    expect(readFileSync(join(devCache, "ccss-themes.d.ts"), "utf-8")).toContain(
      `"palette": "cobalt-dark";`,
    )
    // …and into the mode-independent mirror, the path consumers should reference
    // (it is also where `vite build` puts it, so one path works for both runs).
    expect(readFileSync(join(cacheDir, "types", "ccss-themes.d.ts"), "utf-8")).toContain(
      `"palette": "cobalt-dark";`,
    )

    // The virtual module resolves and generates a runnable binding. In dev each
    // loader fetches its chunk as a string (?inline) into a managed <style>, and a
    // hot handler swaps it on `ccss:theme-update` (live theme edits, no reload).
    expect(plugin.resolveId(THEME_VIRTUAL_ID)).toBe("\0" + THEME_VIRTUAL_ID)
    const code = await plugin.load.call(pluginCtx(), "\0" + THEME_VIRTUAL_ID)
    expect(code).toContain(`"cobalt-dark":`)
    expect(code).toContain("palette.utilities.css?inline")
    expect(code).toContain("const.utilities.css?inline") // always-on
    expect(code).toContain("createThemeRuntime")
    expect(code).toContain(`import.meta.hot.on("ccss:theme-update"`)
  })

  /** A built app with a page in a folder, its theme sheets and the `themes` option. */
  async function builtApp(base: string, themes: Record<string, ThemeStart>) {
    const root = mkdtempSync(join(tmpdir(), "ccss-first-paint-"))
    const page = (title: string) =>
      `<!doctype html><html><head><meta charset="utf-8"><title>${title}</title></head>` +
      `<body><script type="module" src="/src/main.js"></script></body></html>`
    const files = {
      "index.html": page("home"),
      "docs/index.html": page("docs"),
      "src/main.js": `import { theme } from "virtual:ccss-themes"\nimport "./theme.ccss"\nglobalThis.theme = theme\n`,
      "src/theme.ccss": "@palette[light] { --c: #fff; }\n@palette[dark] { --c: #000; }\n",
      "src/sepia.ccss": "@palette[sepia] { --c: tan; }\n",
      "src/const.ccss": "@constants { --z: 7; }\n",
    }
    for (const [rel, text] of Object.entries(files)) {
      mkdirSync(resolve(root, rel, ".."), { recursive: true })
      writeFileSync(join(root, rel), text)
    }
    const warnings: string[] = []
    await build({
      root,
      base,
      configFile: false,
      logLevel: "silent",
      html: { cspNonce: "abc" },
      plugins: [ccss({ binary: realBinary, themes })],
      resolve: { alias: { "@ccss-lang/runtime": resolve(here, "../../../runtime/src") } },
      build: {
        rollupOptions: {
          input: [join(root, "index.html"), join(root, "docs/index.html")],
          onwarn: (warning) => void warnings.push(warning.message),
        },
      },
    })
    const dist = join(root, "dist")
    const css = readdirSync(join(dist, "assets")).filter((f) => f.endsWith(".css"))
    const lazy = css.find((f) => f.startsWith("sepia"))
    const main = css.filter((f) => f !== lazy)
    const js = readdirSync(join(dist, "assets")).filter((f) => f.endsWith(".js"))
    return { dist, lazy, main, warnings, js: js.map((f) => readFileSync(join(dist, "assets", f), "utf-8")).join("\n") }
  }

  const themes = { palette: { default: "light", light: "light", dark: "dark", storageKey: "app-palette" } }

  maybe.each([
    ["/", "/assets/", "/assets/"],
    ["/a%20b/", "/a%20b/assets/", "/a%20b/assets/"],
    ["./", "./assets/", "../assets/"],
  ])("a build with base %s puts the first variants in the main CSS and the script in each page", async (base, home, docs) => {
    const { dist, lazy, main, warnings, js } = await builtApp(base, themes)
    // One main sheet, with the constants, though the app imports theme.ccss as well.
    expect(main).toHaveLength(1)
    const css = readFileSync(join(dist, "assets", main[0]), "utf-8")
    for (const rule of ["--z:7", "[data-theme-palette=light]{--c:#fff}", "[data-theme-palette=dark]{--c:#000}"]) {
      expect(css).toContain(rule)
    }
    expect(css).not.toContain("sepia")
    expect(readFileSync(join(dist, "assets", lazy!), "utf-8")).toContain("[data-theme-palette=sepia]{--c:tan}")
    expect(js).toContain(lazy)
    expect(warnings).toEqual([])
    for (const [page, assets] of [["index.html", home], ["docs/index.html", docs]]) {
      const html = readFileSync(join(dist, page), "utf-8")
      const script = html.indexOf(`<script nonce="abc">[{axis:"palette",key:"app-palette"`)
      expect(script).toBeGreaterThan(html.indexOf("<meta charset"))
      expect(script).toBeLessThan(html.search(/<link|<script [^>]*src=/))
      expect(html).toContain(`"sepia":"${assets}${lazy}"`)
      expect(html).not.toContain("__CCSS_THEME_SHEET_")
    }
  })

  maybe("a build stops at a `themes` option the project's variants don't have", async () => {
    await expect(builtApp("/", { palette: { default: "lihgt" } })).rejects.toThrow(
      "the `themes` option names `@palette[lihgt]`, and `palette` has",
    )
  })

  maybe("in dev, a `themes` entry of another shape is said, and the page goes on without it", async () => {
    const { createServer } = await import("vite")
    const root = realpathSync(mkdtempSync(join(tmpdir(), "ccss-themes-shape-")))
    mkdirSync(join(root, "src"))
    writeFileSync(join(root, "src", "theme.ccss"), "@palette[light] { --c: #fff; }\n@size[small] { --s: 1px; }\n")
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {})
    const server = await createServer({
      root,
      configFile: false,
      logLevel: "silent",
      appType: "custom",
      server: { middlewareMode: true, ws: false },
      plugins: [ccss({ binary: realBinary, themes: { palette: { default: "light" }, size: undefined as unknown as ThemeStart } })],
      resolve: { alias: { "@ccss-lang/runtime": resolve(here, "../../../runtime/src") } },
    })
    try {
      const html = await server.transformIndexHtml("/", "<!doctype html><html><head></head><body></body></html>")
      expect(html).toContain('axis:"palette"')
      expect(html).not.toContain('axis:"size"')
      expect((await server.transformRequest(THEME_VIRTUAL_ID))?.code).toContain("themeScript")
      expect(warn.mock.calls.flat().join("\n")).toContain("the `themes` option needs a `default` for `size`")
    } finally {
      await server.close()
      warn.mockRestore()
    }
  }, 30_000)

  maybe("api.generateTypes fills the types mirror with no Vite run (pretypecheck)", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-gentypes-"))
    const src = join(dir, "src")
    mkdirSync(join(src, "ui"), { recursive: true })
    writeFileSync(join(src, "ui", "button.ccss"), ".button { color: red; }")
    writeFileSync(join(src, "palette.ccss"), "@palette[cobalt-dark] { --c: #000; }")

    const cacheDir = join(dir, ".cache")
    const plugin = ccss({ binary: realBinary, srcDir: src, cacheDir }) as any
    // No configResolved/buildStart from a Vite run — only the api entry the
    // `ccss-types` bin calls. Root is the project dir, as `vite build` would set.
    await plugin.api.generateTypes(dir)

    const types = join(cacheDir, "types")
    expect(readFileSync(join(types, "ui", "button.ccss.d.ts"), "utf-8")).toContain("buttonStyles")
    expect(readFileSync(join(types, "ccss-themes.d.ts"), "utf-8")).toContain(
      `"palette": "cobalt-dark";`,
    )
    // Build-mode artifacts (not dev/): what `vite build` would write.
    expect(existsSync(join(cacheDir, "themes.json"))).toBe(true)
    expect(existsSync(join(cacheDir, "dev"))).toBe(false)
  })

  maybe("api.generateTypes rejects on a compile error instead of warning", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-gentypes-err-"))
    const src = join(dir, "src")
    mkdirSync(src, { recursive: true })
    writeFileSync(join(src, "broken.ccss"), "@class { this is not ccss")
    const plugin = ccss({ binary: realBinary, srcDir: src, cacheDir: join(dir, ".cache") }) as any
    await expect(plugin.api.generateTypes(dir)).rejects.toThrow(/failed to pre-compile/)
  })

  maybe("a theme value edit pushes ccss:theme-update with fresh CSS (no reload)", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-theme-hmr-"))
    const pal = join(dir, "pal.ccss")
    writeFileSync(pal, "@palette[cobalt-dark] { --c: #000; }")
    const plugin = ccss({ binary: realBinary, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))
    await plugin.buildStart.call(pluginCtx())

    // Edit the theme value.
    writeFileSync(pal, "@palette[cobalt-dark] { --c: #fff; }")
    const { server, messages } = fakeServer()
    await plugin.handleHotUpdate.handler({ file: pal, server, read: async () => readFileSync(pal, "utf8") })

    const ev = (messages as any[]).find((m) => m.event === "ccss:theme-update")
    expect(ev, "expected a ccss:theme-update event").toBeTruthy()
    expect(ev.data.chunks[0].css).toContain("#fff") // fresh value pushed to the client
    // Live swap — no full reload, and the CSS module is not returned for HMR.
    expect((messages as any[]).some((m) => m.type === "full-reload")).toBe(false)
  })

  maybe("regenerates the manifest on a fully-cached buildStart (no compile ran)", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-themes-cached-"))
    writeFileSync(join(dir, "palette.ccss"), "@palette[cobalt-dark] { --c: #000; }")
    const cacheDir = join(dir, ".cache")

    const make = () => {
      const p = ccss({ binary: realBinary, srcDir: dir, cacheDir }) as any
      p.configResolved(SERVE(dir))
      return p
    }

    // First run compiles everything (manifest written as a side effect).
    await make().buildStart.call(pluginCtx())
    const manifestPath = join(cacheDir, "dev", "themes.json")
    expect(existsSync(manifestPath)).toBe(true)

    // Delete the manifest, then run again — every file is now a cache hit, so no
    // per-file compile runs; the manifest must still be regenerated.
    unlinkSync(manifestPath)
    await make().buildStart.call(pluginCtx())
    expect(existsSync(manifestPath)).toBe(true)
    expect(JSON.parse(readFileSync(manifestPath, "utf-8")).axes.palette["cobalt-dark"]).toBe(
      "palette.ccss",
    )
  })
})

// ── theme sync wiring (real compiler) ────────────────────────────────────────

describe("theme sync wiring", () => {
  const REAL = resolve(process.cwd(), "../../target/debug/ccss")

  it("buildStart populates @axis[variant] blocks from @inject, preserving filled values", async () => {
    if (!existsSync(REAL)) {
      console.warn("[test] skipping: real ccss binary not built at " + REAL)
      return
    }
    const dir = mkdtempSync(join(tmpdir(), "ccss-sync-"))
    const src = join(dir, "src")
    mkdirSync(src)
    writeFileSync(join(dir, "ccss.json"), '{ "themeAxes": { "palette": ["color", "background"] } }')
    writeFileSync(
      join(src, "button.ccss"),
      ".button {\n  @inject { color; background; }\n}\n",
    )
    writeFileSync(
      join(src, "themes.ccss"),
      "@palette[dark] {\n}\n@palette[light] {\n  --button-color: #111;\n}\n",
    )

    const plugin = ccss({ binary: REAL, srcDir: src, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))
    await plugin.buildStart.call(pluginCtx())

    const themed = readFileSync(join(src, "themes.ccss"), "utf8")
    expect(themed).toContain("--button-color: unset;")       // new var in dark
    expect(themed).toContain("--button-background: unset;")
    expect(themed).toContain("--button-color: #111;")        // filled value preserved in light
  })

  it("buildStart says what the sync kept and removed, once", async () => {
    if (!existsSync(REAL)) return
    const dir = mkdtempSync(join(tmpdir(), "ccss-sync-says-"))
    const src = join(dir, "src")
    mkdirSync(src)
    writeFileSync(join(dir, "ccss.json"), '{ "themeAxes": { "palette": ["color", "background"] } }')
    writeFileSync(join(src, "button.ccss"), ".button {\n  @inject { background; }\n}\n")
    writeFileSync(join(src, "themes.ccss"), "@palette[dark] {\n  /* button */\n  --button-color: #111;\n}\n")
    const info = vi.spyOn(console, "info").mockImplementation(() => {})
    try {
      for (let start = 0; start < 2; start++) {
        const plugin = ccss({ binary: REAL, srcDir: src, cacheDir: join(dir, ".cache") }) as any
        plugin.configResolved(SERVE(dir))
        await plugin.buildStart.call(pluginCtx())
        plugin.closeBundle()
      }
      const said = info.mock.calls.map((c) => String(c[0]))
      expect(said.length).toBe(1)
      expect(said[0]).toMatch(/^\[ccss\] theme sync: kept `--button-color` in @palette\[dark\], /)
    } finally {
      info.mockRestore()
    }
  })

  it("does nothing when no ccss.json is present", async () => {
    if (!existsSync(REAL)) return
    const dir = mkdtempSync(join(tmpdir(), "ccss-sync-none-"))
    const src = join(dir, "src")
    mkdirSync(src)
    const themesPath = join(src, "themes.ccss")
    writeFileSync(join(src, "button.ccss"), ".button {\n  @inject { color; }\n}\n")
    writeFileSync(themesPath, "@palette[dark] {\n  --hand: #000;\n}\n")

    const plugin = ccss({ binary: REAL, srcDir: src, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))
    await plugin.buildStart.call(pluginCtx())

    // No config → sync is a no-op → hand-authored block untouched.
    expect(readFileSync(themesPath, "utf8")).toBe("@palette[dark] {\n  --hand: #000;\n}\n")
  })
})

// Scoped mode still syncs in a process of its own, before the build: the guard.
describe("theme sync's own writes, synced apart from the build (real compiler)", () => {
  const here = fileURLToPath(import.meta.url)
  const realBinary = [
    resolve(here, "../../../../target/release/ccss"),
    resolve(here, "../../../../target/debug/ccss"),
  ].find(existsSync)
  const maybe = realBinary ? it : it.skip

  /**
   * An @inject added to button.ccss: its sync rewrites themes.ccss, and that write's event is
   * handled while the sync is still running. The real compiler; a theme sync counts itself and
   * returns a while after its writes, as a slow machine's does.
   */
  async function injectWhileSyncing() {
    const dir = mkdtempSync(join(tmpdir(), "ccss-sync-race-"))
    const src = join(dir, "src")
    mkdirSync(src)
    writeFileSync(join(dir, "ccss.json"), '{ "resolution": "scoped", "themeAxes": { "palette": ["color"] } }')
    const button = join(src, "button.ccss")
    const themes = join(src, "themes.ccss")
    const empty = "@palette[dark] {\n}\n@palette[light] {\n}\n"
    writeFileSync(button, ".button {\n  color: red;\n}\n")
    writeFileSync(themes, empty)
    const syncs = join(dir, "syncs")
    const binary = mockBinary(
      `case "$*" in *--theme-sync*) echo x >> '${syncs}'; '${realBinary}' "$@"; rc=$?; sleep 0.5; exit $rc ;; esac\n` +
        `exec '${realBinary}' "$@"`,
    )
    const count = () => (existsSync(syncs) ? readFileSync(syncs, "utf8").split("\n").filter(Boolean).length : 0)
    const plugin = ccss({ binary, srcDir: src, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))
    await plugin.buildStart.call(pluginCtx())
    const atStart = count()
    const { server } = fakeServer()
    const hot = (file: string) => plugin.handleHotUpdate.handler({ file, server, read: async () => readFileSync(file, "utf-8") })

    writeFileSync(button, ".button {\n  @inject { color; }\n}\n")
    const edit = hot(button)
    for (let i = 0; readFileSync(themes, "utf8") === empty; i++) {
      if (i > 500) throw new Error("the sync never wrote themes.ccss")
      await new Promise((r) => setTimeout(r, 10))
    }
    const own = hot(themes)
    await Promise.all([edit, own])
    return { syncs: () => count() - atStart, hot, themes, empty }
  }

  maybe("a theme file's event during the sync that wrote it runs no sync of its own", async () => {
    const { syncs, themes } = await injectWhileSyncing()
    expect(syncs()).toBe(1) // the edit's
    expect(readFileSync(themes, "utf8")).toContain("--button-color: unset;")
  })

  maybe("after it, an edit of that theme file is the author's, and syncs", async () => {
    const { syncs, hot, themes, empty } = await injectWhileSyncing()
    const before = syncs()
    writeFileSync(themes, empty) // the author drops the line the sync added
    await hot(themes)
    expect(syncs()).toBe(before + 1)
    expect(readFileSync(themes, "utf8")).toContain("--button-color: unset;")
  })
})

// Global mode's build syncs themes itself (--build --sync-themes, or the daemon's request): one
// build a save, and no other compiler process. The palettes it rewrites fire their own events,
// which find their text built.
describe.each([
  { path: "one-shot build", daemon: false },
  { path: "daemon", daemon: true },
])("theme sync in the build, $path (real compiler)", ({ daemon }) => {
  const here = fileURLToPath(import.meta.url)
  const realBinary = [
    resolve(here, "../../../../target/release/ccss"),
    resolve(here, "../../../../target/debug/ccss"),
  ].find(existsSync)
  const maybe = realBinary ? it : it.skip
  const plugins: any[] = []
  afterEach(() => {
    for (const plugin of plugins.splice(0)) plugin.closeBundle()
  })

  /**
   * A project with two palettes, its compiler slowed: each build answers 0.5 s after its writes,
   * as a slow machine's does. Each compiler process counts itself by kind; the daemon's requests
   * are kept, so its builds can be counted.
   */
  async function project(opts: { config?: string } = {}) {
    const dir = mkdtempSync(join(tmpdir(), "ccss-sync-build-"))
    const src = join(dir, "src")
    mkdirSync(src)
    writeFileSync(join(dir, "ccss.json"), opts.config ?? '{ "themeAxes": { "palette": ["color"] } }')
    const button = join(src, "button.ccss")
    const dark = join(src, "dark.ccss")
    const light = join(src, "light.ccss")
    writeFileSync(button, ".button {\n  color: red;\n}\n")
    writeFileSync(dark, "@palette[dark] {\n}\n")
    writeFileSync(light, "@palette[light] {\n}\n")
    const runs = join(dir, "runs")
    const requests = join(dir, "requests")
    const binary = mockBinary(
      `case "$*" in *--daemon*) echo daemon >> '${runs}' ;; *--build*) echo build >> '${runs}' ;; *--theme-sync*) echo sync >> '${runs}' ;; *) echo other >> '${runs}' ;; esac\n` +
        `case "$*" in *--daemon*) tee -a '${requests}' | '${realBinary}' "$@" | ` +
        `while IFS= read -r l; do [ "$l" = DONE ] && sleep 0.5; printf '%s\\n' "$l"; done; exit ;; esac\n` +
        `case "$*" in *--build*) '${realBinary}' "$@"; rc=$?; sleep 0.5; exit $rc ;; esac\n` +
        `exec '${realBinary}' "$@"`,
    )
    const lines = (f: string) => (existsSync(f) ? readFileSync(f, "utf8").split("\n") : [])
    const count = (kind: string) => lines(runs).filter((l) => l === kind).length
    const total = () => count("build") + lines(requests).filter((l) => l === "END").length
    const processes = () => lines(runs).filter(Boolean).length
    const cacheDir = join(dir, ".cache")
    const plugin = ccss({ binary, srcDir: src, cacheDir, daemon }) as any
    plugin.configResolved(SERVE(dir))
    plugins.push(plugin)
    await plugin.buildStart.call(pluginCtx())
    expect(count("daemon")).toBe(daemon ? 1 : 0)
    const at = { build: total(), sync: count("sync"), processes: processes() }
    const { server, messages } = fakeServer()
    const hot = (file: string) => plugin.handleHotUpdate.handler({ file, server, read: async () => readFileSync(file, "utf-8") })
    /** Until the build has rewritten `file` (its text no longer `was`). */
    const written = async (file: string, was: string) => {
      for (let i = 0; readFileSync(file, "utf8") === was; i++) {
        if (i > 500) throw new Error(`${file} was never rewritten`)
        await new Promise((r) => setTimeout(r, 10))
      }
    }
    return {
      dir, src, button, dark, light, cacheDir, hot, written, messages,
      builds: () => total() - at.build,
      syncs: () => count("sync") - at.sync,
      processes: () => processes() - at.processes,
    }
  }

  const themeUpdates = (messages: Array<{ type: string }>) =>
    messages.filter((m: any) => m.type === "custom" && m.event === "ccss:theme-update") as any[]

  maybe("an @inject save is one build; its palettes' events during the build build nothing", async () => {
    const p = await project()
    const before = readFileSync(p.dark, "utf8")
    writeFileSync(p.button, ".button {\n  @inject { color; }\n}\n")
    const edit = p.hot(p.button)
    await p.written(p.dark, before)
    const own = [p.hot(p.dark), p.hot(p.light)]
    expect(await Promise.all(own)).toEqual([[], []])
    await edit
    expect(p.builds()).toBe(1)
    expect(p.syncs()).toBe(0)
    // One compiler process a save, or none: the daemon's already running.
    expect(p.processes()).toBe(daemon ? 0 : 1)
    for (const f of [p.dark, p.light]) expect(readFileSync(f, "utf8")).toContain("--button-color: unset;")
    // The edited file's update sent both palettes' new CSS.
    const chunks = themeUpdates(p.messages).flatMap((m) => m.data.chunks.map((c: any) => c.key))
    expect(chunks.some((k: string) => k.includes("dark.utilities.css"))).toBe(true)
    expect(chunks.some((k: string) => k.includes("light.utilities.css"))).toBe(true)
  })

  maybe("its palettes' events after the build ended build nothing", async () => {
    const p = await project()
    writeFileSync(p.button, ".button {\n  @inject { color; }\n}\n")
    await p.hot(p.button)
    expect(await Promise.all([p.hot(p.dark), p.hot(p.light)])).toEqual([[], []])
    expect(p.builds()).toBe(1)
    expect(p.processes()).toBe(daemon ? 0 : 1)
  })

  maybe("an author's edit of a palette during the build builds", async () => {
    const p = await project()
    const before = readFileSync(p.dark, "utf8")
    writeFileSync(p.button, ".button {\n  @inject { color; }\n}\n")
    const edit = p.hot(p.button)
    await p.written(p.dark, before)
    writeFileSync(p.dark, readFileSync(p.dark, "utf8").replace("--button-color: unset;", "--button-color: #123456;"))
    const own = p.hot(p.dark)
    await Promise.all([edit, own])
    expect(p.builds()).toBe(2)
    const css = readFileSync(join(p.cacheDir, "dev", "src", "dark.utilities.css"), "utf8")
    expect(css).toContain("#123456")
  })

  maybe("a save says what its sync kept and removed", async () => {
    const p = await project({ config: '{ "themeAxes": { "palette": ["color", "background"] } }' })
    writeFileSync(p.button, ".button {\n  @inject { color; }\n}\n")
    writeFileSync(p.dark, "@palette[dark] {\n  /* night */\n  /* button */\n  --button-color: #111; // ink\n}\n")
    await p.hot(p.button)
    const info = vi.spyOn(console, "info").mockImplementation(() => {})
    try {
      writeFileSync(p.button, ".button {\n  @inject { background; }\n}\n")
      await p.hot(p.button)
      expect(info.mock.calls.map((c) => String(c[0]).split(", though")[0])).toEqual([
        "[ccss] theme sync: kept `--button-color` in @palette[dark]",
        "[ccss] theme sync: removed `--button-color` from @palette[light]: still `unset`, and no `@inject` mints it there any more",
      ])
    } finally {
      info.mockRestore()
    }
    expect(readFileSync(p.dark, "utf8")).toBe(
      "@palette[dark] {\n  /* night */\n  --button-color: #111; // ink\n\n  /* button */\n  --button-background: unset;\n}\n",
    )
  })

  maybe("a sync that can't run is warned of once, and the build goes on", async () => {
    const p = await project()
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {})
    try {
      writeFileSync(p.button, ".button {\n  @inject { gap; }\n  color: blue;\n}\n")
      await p.hot(p.button)
      const failed = warn.mock.calls.filter((c) => String(c[0]).includes("theme sync failed"))
      expect(failed.length).toBe(1)
    } finally {
      warn.mockRestore()
    }
    expect(p.builds()).toBe(1)
    expect(readFileSync(join(p.cacheDir, "dev", "src", "button.utilities.css"), "utf8")).toContain("blue")
    expect(readFileSync(p.dark, "utf8")).toBe("@palette[dark] {\n}\n")
  })
})

// ── cross-file contextual @compose (real compiler, whole-program --build) ────────
//
// Dev resolves the whole tree, so a contextual `@compose` can pull in a component defined
// in another file, and a change to that other file reaches the file that composes it.
describe("cross-file contextual @compose (real compiler)", () => {
  const here = fileURLToPath(import.meta.url)
  const realBinary = [
    resolve(here, "../../../../target/release/ccss"),
    resolve(here, "../../../../target/debug/ccss"),
  ].find(existsSync)
  const maybe = realBinary ? it : it.skip
  if (!realBinary) {
    console.warn("[ccss test] skipping cross-file contextual compose tests; no built binary")
  }

  const cssPath = (dir: string) => join(dir, ".cache", "dev", "button.utilities.css")

  maybe("inlines a .focus-ring composed from another file into a state block", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-xfile-"))
    writeFileSync(join(dir, "ring.ccss"), ".focus-ring { outline: 2px solid red; }\n")
    writeFileSync(
      join(dir, "button.ccss"),
      ".button { &[data-focus-visible] { @compose { focus-ring; } } }\n",
    )

    const plugin = ccss({ binary: realBinary!, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))
    await plugin.buildStart.call(pluginCtx())

    const css = readFileSync(cssPath(dir), "utf8")
    // focus-ring (ring.ccss) inlined into button's state rule — cross-file.
    expect(css).toContain("[data-focus-visible]")
    expect(css).toContain("outline: 2px solid red")
  })

  maybe("recompiles the consumer when the composed file changes (staleness fix)", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-xfile-stale-"))
    const ring = join(dir, "ring.ccss")
    writeFileSync(ring, ".focus-ring { outline: 2px solid red; }\n")
    writeFileSync(
      join(dir, "button.ccss"),
      ".button { &[data-focus-visible] { @compose { focus-ring; } } }\n",
    )

    const plugin = ccss({ binary: realBinary!, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))
    await plugin.buildStart.call(pluginCtx())
    expect(readFileSync(cssPath(dir), "utf8")).toContain("outline: 2px solid red")

    // Edit ONLY ring.ccss. button.ccss is unchanged on disk, but its inlined output
    // must update — the whole-program rebuild propagates the cross-file change.
    writeFileSync(ring, ".focus-ring { outline: 9px dotted blue; }\n")
    const { server } = fakeServer()
    await plugin.handleHotUpdate.handler({ file: ring, server, read: async () => readFileSync(ring, "utf8") })

    const css = readFileSync(cssPath(dir), "utf8")
    expect(css).toContain("outline: 9px dotted blue")
    expect(css).not.toContain("2px solid red")
  })
})

// ── selective emit: unrelated files stay untouched (real compiler) ───────────────
//
// The whole-program build re-resolves every file, but only re-writes (and reports
// OK for) files whose output actually changed; unchanged files report SKIP. So an
// edit must not re-emit or HMR-invalidate independent files.
describe("selective emit (real compiler)", () => {
  const here = fileURLToPath(import.meta.url)
  const realBinary = [
    resolve(here, "../../../../target/release/ccss"),
    resolve(here, "../../../../target/debug/ccss"),
  ].find(existsSync)
  const maybe = realBinary ? it : it.skip
  if (!realBinary) {
    console.warn("[ccss test] skipping selective-emit tests; no built binary")
  }

  maybe("editing one file does not re-emit or invalidate independent files", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-sel-"))
    writeFileSync(join(dir, "a.ccss"), ".a { color: red; }\n")
    writeFileSync(join(dir, "b.ccss"), ".b { color: blue; }\n")
    writeFileSync(join(dir, "c.ccss"), ".c { color: green; }\n")

    const plugin = ccss({ binary: realBinary!, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))
    await plugin.buildStart.call(pluginCtx())

    const bCss = join(dir, ".cache", "dev", "b.utilities.css")
    const cCss = join(dir, ".cache", "dev", "c.utilities.css")
    const bBefore = statSync(bCss).mtimeMs
    const cBefore = statSync(cCss).mtimeMs

    // Edit only a.ccss.
    const a = join(dir, "a.ccss")
    writeFileSync(a, ".a { color: hotpink; }\n")
    const { server, invalidated } = fakeServer()
    await plugin.handleHotUpdate.handler({ file: a, server, read: async () => readFileSync(a, "utf8") })

    // a's modules are invalidated; b and c are neither rewritten nor invalidated.
    expect(invalidated.some((id) => id.includes("a.ccss") || id.includes("a.utilities.css"))).toBe(true)
    expect(invalidated.some((id) => id.includes("/b."))).toBe(false)
    expect(invalidated.some((id) => id.includes("/c."))).toBe(false)
    expect(statSync(bCss).mtimeMs).toBe(bBefore)
    expect(statSync(cCss).mtimeMs).toBe(cBefore)
  })
})

// ── daemon mode (real compiler, the default) ────────────────────────────────────
//
// By default (`daemon: true`) the plugin drives a long-lived `ccss --daemon` process for
// dev builds. These verify the end-to-end path: buildStart populates artifacts via
// the daemon, an edit re-emits only the changed file, and closeBundle tears it down.
describe("daemon mode (real compiler)", () => {
  const here = fileURLToPath(import.meta.url)
  const realBinary = [
    resolve(here, "../../../../target/release/ccss"),
    resolve(here, "../../../../target/debug/ccss"),
  ].find(existsSync)
  const maybe = realBinary ? it : it.skip
  if (!realBinary) {
    console.warn("[ccss test] skipping daemon tests; no built binary")
  }

  maybe("buildStart compiles via the daemon; an edit re-emits only the changed file", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-daemon-"))
    writeFileSync(join(dir, "a.ccss"), ".a { color: red; }\n")
    writeFileSync(join(dir, "b.ccss"), ".b { color: blue; }\n")

    const plugin = ccss({
      binary: realBinary!,
      srcDir: dir,
      cacheDir: join(dir, ".cache"),
      daemon: true,
    }) as any
    plugin.configResolved(SERVE(dir))

    try {
      await plugin.buildStart.call(pluginCtx())
      const dev = join(dir, ".cache", "dev")
      expect(existsSync(join(dev, "a.ts"))).toBe(true)
      expect(existsSync(join(dev, "b.ts"))).toBe(true)

      // Edit only a.ccss → daemon rebuild invalidates a's modules, not b's.
      const a = join(dir, "a.ccss")
      writeFileSync(a, ".a { color: hotpink; }\n")
      const { server, invalidated } = fakeServer()
      await plugin.handleHotUpdate.handler({ file: a, server, read: async () => readFileSync(a, "utf8") })

      expect(invalidated.some((id) => id.includes("a.ccss") || id.includes("a.utilities.css"))).toBe(true)
      expect(invalidated.some((id) => id.includes("/b."))).toBe(false)
      expect(readFileSync(join(dev, "a.utilities.css"), "utf8")).toContain("hotpink")
    } finally {
      plugin.closeBundle() // kill the daemon
    }
  })

  maybe("falls back to --build when the daemon binary is bogus", async () => {
    // A binary without a daemon makes the daemon request fail; `Compiler.build` must
    // fall back to a one-shot --build and still produce artifacts.
    const dir = mkdtempSync(join(tmpdir(), "ccss-daemon-fb-"))
    writeFileSync(join(dir, "x.ccss"), ".x { color: red; }\n")
    // A mock that ignores --daemon (exits) but handles --build via stdin.
    const runs = join(dir, "runs")
    const binary = mockBinary(`case "$*" in *--daemon*) echo daemon >> '${runs}' ;; esac\nexec '${mockCompiler()}' "$@"`)
    const plugin = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache"), daemon: true }) as any
    plugin.configResolved(SERVE(dir))
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {})
    try {
      await plugin.buildStart.call(pluginCtx())
      expect(existsSync(join(dir, ".cache", "dev", "x.ts"))).toBe(true)
      // It never answered: the next build doesn't ask it again.
      const x = join(dir, "x.ccss")
      writeFileSync(x, ".x { color: blue; }\n")
      const { server } = fakeServer()
      await plugin.handleHotUpdate.handler({ file: x, server, read: async () => readFileSync(x, "utf8") })
      expect(readFileSync(join(dir, ".cache", "dev", "x.utilities.css"), "utf8")).toContain("blue")
      expect(readFileSync(runs, "utf8").split("\n").filter(Boolean).length).toBe(1)
      // The terminal says so, once, and why.
      const lines = warn.mock.calls.map((c) => String(c[0])).filter((l) => l.includes("daemon"))
      expect(lines).toEqual([
        "[ccss] ccss daemon exited (code 1) before its first answer: hot updates build with a one-shot --build for this session, which is slower",
      ])
    } finally {
      warn.mockRestore()
      plugin.closeBundle()
    }
  })

  maybe("a daemon that stops answering is killed after its time limit; the save builds, the next starts it again", async () => {
    // The daemon's stand-in answers its first request (a one-shot build of its jobs), then hangs
    // without exiting.
    const dir = mkdtempSync(join(tmpdir(), "ccss-daemon-hung-"))
    const x = join(dir, "x.ccss")
    writeFileSync(x, ".x { color: red; }\n")
    const runs = join(dir, "runs")
    const binary = mockBinary(
      `case "$*" in *--daemon*)\n` +
        `  echo "daemon $$" >> '${runs}'; n=0; jobs=""\n` +
        `  while IFS= read -r l; do\n` +
        `    if [ "$l" = END ]; then\n` +
        `      n=$((n + 1)); [ $n -ge 2 ] && { echo hung >> '${runs}'; exec sleep 3600; }\n` +
        `      printf '%s' "$jobs" | '${realBinary}' $(echo "$@" | sed 's/--daemon/--build/'); echo DONE; jobs=""\n` +
        `    else jobs="$jobs$l\n"; fi\n` +
        `  done; exit ;;\n` +
        `esac\nexec '${realBinary}' "$@"`,
    )
    const plugin = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache"), daemon: true }) as any
    plugin.configResolved(SERVE(dir))
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {})
    const { server } = fakeServer()
    const save = async (color: string) => {
      writeFileSync(x, `.x { color: ${color}; }\n`)
      const t0 = performance.now()
      await plugin.handleHotUpdate.handler({ file: x, server, read: async () => readFileSync(x, "utf8") })
      expect(readFileSync(join(dir, ".cache", "dev", "x.utilities.css"), "utf8")).toContain(color)
      return performance.now() - t0
    }
    try {
      await plugin.buildStart.call(pluginCtx())
      const hung = await save("blue")
      expect(hung).toBeGreaterThanOrEqual(10_000)
      expect(hung).toBeLessThan(15_000)
      const lines = warn.mock.calls.map((c) => String(c[0])).filter((l) => l.includes("daemon"))
      expect(lines).toEqual([
        "[ccss] ccss daemon didn't answer in 10 s: this build is a one-shot --build, and the next starts the daemon again",
      ])
      // The hung daemon is gone (its stand-in exec'd into `sleep`, under the same pid), once reaped.
      const pids = () => readFileSync(runs, "utf8").split("\n").filter((l) => l.startsWith("daemon ")).map((l) => Number(l.slice(7)))
      const alive = (pid: number) => {
        try {
          process.kill(pid, 0)
          return true
        } catch {
          return false
        }
      }
      for (let i = 0; alive(pids()[0]) && i < 100; i++) await new Promise((r) => setTimeout(r, 20))
      expect(alive(pids()[0])).toBe(false)
      // The next save: a new daemon, which answers.
      expect(await save("green")).toBeLessThan(5_000)
      expect(readFileSync(runs, "utf8").split("\n").filter(Boolean).map((l) => l.split(" ")[0])).toEqual(["daemon", "hung", "daemon"])
      expect(pids()[1]).not.toBe(pids()[0])
      expect(warn.mock.calls.length).toBe(1)
    } finally {
      warn.mockRestore()
      plugin.closeBundle()
    }
  }, 30_000)
})

// ── diagnostics: errors at their place, warnings said once ──────────────────────

describe("readDiagnostic", () => {
  it("reads a diagnostic's place and message, and one with no place", () => {
    expect(readDiagnostic("/a/b.ccss:3:5: unknown property `colr`")).toEqual({
      file: "/a/b.ccss",
      line: 3,
      column: 5,
      message: "unknown property `colr`",
    })
    expect(readDiagnostic("/a:b/c.ccss:12:1: x: y")).toEqual({ file: "/a:b/c.ccss", line: 12, column: 1, message: "x: y" })
    expect(readDiagnostic("/a/b.ccss: `b.ccss` can't be read")).toEqual({ file: "/a/b.ccss", message: "`b.ccss` can't be read" })
    expect(readDiagnostic("no place, no colon")).toBeNull()
  })
})

describe("compileError", () => {
  it("is the first error's place, with its own file's lines around it", () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-diag-"))
    const imported = join(dir, "b.ccss")
    writeFileSync(imported, ".b {\n  color: red\n  background: blue;\n}\n")
    const first = `${imported}:3:3: a \`;\` is missing before \`background\`: declarations are separated by \`;\``
    const second = `${join(dir, "a.ccss")}:1:1: another`
    const error = compileError("ccss compile error in a.ccss", `${first}\t${second}`)
    expect(error.message).toBe(`ccss compile error in a.ccss:\n${first}\n${second}`)
    expect(error.id).toBe(imported)
    expect(error.loc).toEqual({ file: imported, line: 3, column: 2 })
    expect(error.frame).toBe(
      ["1  |  .b {", "2  |    color: red", "3  |    background: blue;", "   |    ^", "4  |  }", "5  |  "].join("\n"),
    )
  })

  it("is a place without a frame when the file can't be read", () => {
    const error = compileError("h", "/nonexistent-ccss-dir/x.ccss:2:4: an error")
    expect(error.id).toBe("/nonexistent-ccss-dir/x.ccss")
    expect(error.loc).toEqual({ file: "/nonexistent-ccss-dir/x.ccss", line: 2, column: 3 })
    expect(error.frame).toBeUndefined()
  })

  it("says an older compiler's payload whole, with no place", () => {
    const payload = "Lowering error: unknown class x at 3:5\tsecond"
    expect(compileError("h", payload)).toEqual({ message: `h:\n${payload}`, stack: "", plugin: "vite-plugin-ccss" })
  })

  it("an older compiler's ERR payload reaches this.error whole, without loc", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-old-err-"))
    writeFileSync(join(dir, "a.ccss"), ".a { color: red; }")
    // Its payload is a message with no path.
    const binary = mockBinary(
      `while IFS="$(printf '\\t')" read -r src out; do printf 'ERR\\t%s\\tLowering error: unknown class x at 3:5\\n' "$src"; done`,
    )
    const plugin = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    const ctx = pluginCtx()
    await expect(plugin.buildStart.call(ctx)).rejects.toThrow()
    expect(ctx.raised).toEqual([
      {
        message: `[ccss] failed to pre-compile ${join(dir, "a.ccss")}:\nLowering error: unknown class x at 3:5`,
        stack: "",
        plugin: "vite-plugin-ccss",
      },
    ])
  })

  it("a failure every job has is said once in dev, with the number of files", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-wide-"))
    for (const n of ["a", "b", "c"]) writeFileSync(join(dir, `${n}.ccss`), `.${n} { color: red; }`)
    const cycle = `${join(dir, "a.ccss")}:1:1: this @import closes a cycle`
    const binary = mockBinary(
      `while IFS="$(printf '\\t')" read -r src out; do printf 'ERR\\t%s\\t%s\\n' "$src" '${cycle}'; done`,
    )
    const plugin = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache"), daemon: false }) as any
    plugin.configResolved(SERVE(dir))
    const said: string[] = []
    const warn = vi.spyOn(console, "warn").mockImplementation((...args: unknown[]) => void said.push(args.join(" ")))
    try {
      await plugin.buildStart.call(pluginCtx())
    } finally {
      warn.mockRestore()
    }
    expect(said).toEqual([`[ccss] failed to pre-compile 3 files:\n${cycle}`])
  })

  it("a whole project's errors, on one line, are every failed job's", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-failed-"))
    for (const n of ["a", "b"]) writeFileSync(join(dir, `${n}.ccss`), `.${n} { color: red; }`)
    const errors = ["a", "b"].map((n) => `${join(dir, `${n}.ccss`)}:1:1: an error of ${n}`)
    const binary = mockBinary(
      `printf 'FAILED\\t%s\\t%s\\n' '${errors[0]}' '${errors[1]}'; while IFS="$(printf '\\t')" read -r src out; do printf 'ERR\\t%s\\n' "$src"; done`,
    )
    const plugin = ccss({ binary, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    const ctx = pluginCtx()
    await expect(plugin.buildStart.call(ctx)).rejects.toThrow()
    expect(ctx.raised[0].message).toBe(`[ccss] failed to pre-compile ${join(dir, "a.ccss")}:\n${errors.join("\n")}`)
    expect(ctx.raised[0].loc).toEqual({ file: join(dir, "a.ccss"), line: 1, column: 0 })
  })
})

describe("diagnostics from the compiler (real compiler)", () => {
  const here = fileURLToPath(import.meta.url)
  const realBinary = [
    resolve(here, "../../../../target/release/ccss"),
    resolve(here, "../../../../target/debug/ccss"),
  ].find(existsSync)
  const maybe = realBinary ? it : it.skip
  if (!realBinary) {
    console.warn("[ccss test] skipping diagnostics tests; no built binary")
  }
  const BUILD = (root: string) => ({ command: "build" as const, root, server: { fs: { allow: [] as string[] } } })
  const save = async (plugin: any, file: string, text: string) => {
    writeFileSync(file, text)
    const { server, messages } = fakeServer()
    await plugin.handleHotUpdate.handler({ file, server, read: async () => readFileSync(file, "utf8") })
    return messages
  }

  maybe("a save's error reaches the overlay at its place, with its lines", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-overlay-"))
    const a = join(dir, "a.ccss")
    writeFileSync(a, ".a { color: red; }\n")
    const plugin = ccss({ binary: realBinary!, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))
    try {
      await plugin.buildStart.call(pluginCtx())
      const messages = await save(plugin, a, ".a {\n  color: red\n  background: blue;\n}\n")
      const err = (messages.find((m) => m.type === "error") as any).err
      const file = realpathSync(a)
      expect(err.message).toBe(
        `ccss compile error in ${a}:\n${file}:3:3: a \`;\` is missing before \`background\`: declarations are separated by \`;\``,
      )
      expect(err.id).toBe(file)
      expect(err.loc).toEqual({ file, line: 3, column: 2 })
      expect(err.frame).toContain("3  |    background: blue;\n   |    ^")
    } finally {
      plugin.closeBundle()
    }
  }, 30_000)

  maybe("a save of one file says nothing of ten others' warnings", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-warned-"))
    for (let i = 0; i < 10; i++) writeFileSync(join(dir, `w${i}.ccss`), `.w${i} { colr: red; }\n`)
    const x = join(dir, "x.ccss")
    writeFileSync(x, ".x { color: red; }\n")
    const w0 = join(dir, "w0.ccss")
    const start = () => {
      const plugin = ccss({ binary: realBinary!, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
      plugin.configResolved(SERVE(dir))
      return plugin
    }
    const said: string[] = []
    const warn = vi.spyOn(console, "warn").mockImplementation((...args: unknown[]) => void said.push(args.join(" ")))
    let plugin = start()
    try {
      await plugin.buildStart.call(pluginCtx())
      expect(said).toHaveLength(10)
      expect(said).toContain(`[ccss] warning: ${realpathSync(w0)}:1:7: unknown property \`colr\`; did you mean \`color\`?`)

      said.length = 0
      await save(plugin, x, ".x { color: blue; }\n")
      expect(said).toEqual([])
      // A file's own warnings: nothing when they're gone, said when there's a new one.
      await save(plugin, w0, ".w0 { color: red; }\n")
      expect(said).toEqual([])
      await save(plugin, w0, ".w0 {\n  colr: red;\n}\n")
      expect(said).toEqual([`[ccss] warning: ${realpathSync(w0)}:2:3: unknown property \`colr\`; did you mean \`color\`?`])
      plugin.closeBundle()

      // Started again on the cache, every file cached: the tree's warnings, and a save nothing more.
      said.length = 0
      plugin = start()
      await plugin.buildStart.call(pluginCtx())
      expect(said).toHaveLength(10)
      said.length = 0
      await save(plugin, x, ".x { color: green; }\n")
      expect(said).toEqual([])
    } finally {
      warn.mockRestore()
      plugin.closeBundle()
    }
  }, 30_000)

  maybe("a build says each warning through this.warn, a file compiled alone's too", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-build-warn-"))
    const src = join(dir, "src")
    const other = join(dir, "other")
    mkdirSync(src)
    mkdirSync(other)
    writeFileSync(join(src, "a.ccss"), ".a { colr: red; }\n")
    writeFileSync(join(other, "b.ccss"), ".b { backgrund: red; }\n")
    const plugin = ccss({ binary: realBinary!, srcDir: src, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(BUILD(dir))
    const ctx = pluginCtx()
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {}) // "outside this build's whole-tree compile"
    try {
      await plugin.buildStart.call(ctx)
      expect(ctx.warnings).toEqual([`${realpathSync(join(src, "a.ccss"))}:1:6: unknown property \`colr\`; did you mean \`color\`?`])
      await plugin.load.call(ctx, join(other, "b.ccss"))
      expect(ctx.warnings.slice(1)).toEqual([
        `${realpathSync(join(other, "b.ccss"))}:1:6: unknown property \`backgrund\`; did you mean \`background\`?`,
      ])
    } finally {
      warn.mockRestore()
      plugin.closeBundle()
    }
  }, 30_000)

  maybe("a pinned reference sheet outside the installed version is said once, of ccss.json", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-pin-warn-"))
    const src = join(dir, "src")
    mkdirSync(src)
    mkdirSync(join(dir, "node_modules", "kb"), { recursive: true })
    writeFileSync(join(dir, "node_modules", "kb", "package.json"), '{ "name": "kb", "version": "0.14.0" }')
    writeFileSync(join(dir, "kb.css"), "@property --kb-x {}\n")
    writeFileSync(
      join(dir, "ccss.json"),
      '{ "references": [{ "sheet": "./kb.css", "package": "kb", "versions": ["0.13"] }] }',
    )
    const a = join(src, "a.ccss")
    writeFileSync(a, ".a { width: var(--kb-x); }\n")
    const plugin = ccss({ binary: realBinary!, srcDir: src, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(SERVE(dir))
    const said: string[] = []
    const warn = vi.spyOn(console, "warn").mockImplementation((...args: unknown[]) => void said.push(args.join(" ")))
    try {
      await plugin.buildStart.call(pluginCtx())
      expect(said).toEqual([
        `[ccss] warning: ${realpathSync(join(dir, "ccss.json"))}: './kb.css' was written for kb 0.13; 0.14.0 is installed`,
      ])
      said.length = 0
      await save(plugin, a, ".a { width: var(--kb-x); height: 1px; }\n")
      expect(said).toEqual([])
    } finally {
      warn.mockRestore()
      plugin.closeBundle()
    }
  }, 30_000)

  maybe("a scoped build says its warnings too", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-scoped-warn-"))
    writeFileSync(join(dir, "a.ccss"), ".a { colr: red; }\n")
    writeFileSync(join(dir, "ccss.json"), '{ "resolution": "scoped" }')
    const plugin = ccss({ binary: realBinary!, srcDir: dir, cacheDir: join(dir, ".cache") }) as any
    plugin.configResolved(BUILD(dir))
    const ctx = pluginCtx()
    await plugin.buildStart.call(ctx)
    expect(ctx.warnings).toHaveLength(1)
    expect(ctx.warnings[0]).toMatch(/a\.ccss:1:6: unknown property `colr`; did you mean `color`\?$/)
  }, 30_000)
})

// ── resolution ─────────────────────────────────────────────────────────────────

describe("resolution", () => {
  const here = fileURLToPath(import.meta.url)
  const realBinary = [
    resolve(here, "../../../../target/release/ccss"),
    resolve(here, "../../../../target/debug/ccss"),
  ].find(existsSync)
  const maybe = realBinary ? it : it.skip
  const BUILD = (root: string) => ({ command: "build" as const, root, server: { fs: { allow: [] as string[] } } })

  it("is ccss.json's: the option is an error that says so", () => {
    expect(() => ccss({ resolution: "scoped" } as any)).toThrow(
      '`resolution` isn\'t an option of the plugin\'s: set it in ccss.json, { "resolution": "scoped" }',
    )
  })

  it("so is the prefix", () => {
    expect(() => ccss({ prefix: "x" } as any)).toThrow('`prefix` isn\'t an option of the plugin\'s: set it in ccss.json, { "prefix": "x" }')
  })

  it("is global or scoped", () => {
    const dir = mkdtempSync(join(tmpdir(), "ccss-resolution-"))
    writeFileSync(join(dir, "ccss.json"), '{ "resolution": "local" }')
    const plugin = ccss({ binary: "/dev/null", srcDir: dir }) as any
    expect(() => plugin.configResolved(SERVE(dir))).toThrow(
      `${join(dir, "ccss.json")}: 'resolution' must be "global" or "scoped"`,
    )
  })

  // Two files' `.button`s are a duplicate in global resolution, two classes in scoped.
  maybe("is read from srcDir's ccss.json before the project root's", async () => {
    const errors = async (configs: Record<string, string>) => {
      const dir = mkdtempSync(join(tmpdir(), "ccss-resolution-"))
      mkdirSync(join(dir, "src"))
      writeFileSync(join(dir, "src", "a.ccss"), ".button { color: red; }\n")
      writeFileSync(join(dir, "src", "b.ccss"), ".button { color: blue; }\n")
      for (const [at, config] of Object.entries(configs)) writeFileSync(join(dir, at), config)
      const plugin = ccss({ binary: realBinary!, srcDir: join(dir, "src"), cacheDir: join(dir, ".cache") }) as any
      plugin.configResolved(BUILD(dir))
      const ctx = pluginCtx()
      await plugin.buildStart.call(ctx).catch(() => {})
      return ctx.errors
    }
    const global = { "ccss.json": '{ "resolution": "global" }' }
    expect((await errors(global)).join("\n")).toMatch(/duplicate class 'button'/)
    expect(await errors({ ...global, "src/ccss.json": '{ "resolution": "scoped" }' })).toEqual([])
  }, 30_000)
})
