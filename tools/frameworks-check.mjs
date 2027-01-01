#!/usr/bin/env node
/**
 * ccss in each framework that runs on Vite, as its users have it: the apps in examples/, each
 * installed outside the workspace with the packed ccss packages, typechecked, built, served and
 * driven in headless Chrome.
 *
 * For each app:
 * - types: its `typecheck` and `ccss-check`, which picks the framework's checker, pass, and fail once
 *   a component asks for a variant option that doesn't exist
 * - build: the production page, served, is drawn in the visitor's palette in every frame; a variant
 *   follows the component's state; the palette switches, and is kept after a reload
 * - dev: the same page, and three edits shown without a reload: a value in a class, a class list
 *   (an added `@compose`) and a theme value. Whether the component kept its state is reported.
 * Any error in the page's console fails the app.
 *
 * The ccss packages are unpacked into node_modules, so npm is never asked for one of their names.
 *
 * usage: node tools/frameworks-check.mjs --tarballs <dir from tools/pack.sh> --out <dir>
 *          [--with <package>@<version>]... [app]...
 *   --with   install this version in place of the one the app names (typescript@5.9.3)
 */
import { execFileSync, spawn, spawnSync } from "node:child_process"
import fs from "node:fs"
import net from "node:net"
import path from "node:path"
import { parseArgs } from "node:util"

const REPO = path.resolve(import.meta.dirname, "..")
const { values: opt, positionals } = parseArgs({
  allowPositionals: true,
  options: { tarballs: { type: "string" }, out: { type: "string" }, with: { type: "string", multiple: true, default: [] } },
})
if (!opt.tarballs || !opt.out) {
  console.error("frameworks-check: --tarballs and --out are required")
  process.exit(2)
}
const APPS = positionals.length ? positionals : ["react", "vue", "svelte", "solid"]
const CHECKER = { react: "tsc", vue: "vue-tsc", svelte: "svelte-check", solid: "tsc" }
const COMPONENT = { react: "App.tsx", vue: "App.vue", svelte: "App.svelte", solid: "App.tsx" }
const out = path.resolve(opt.out)
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

let failed = 0
const say = (ok, what, detail = "") => {
  if (!ok) failed++
  console.log(`  ${ok ? "ok  " : "FAIL"} ${what}${detail === "" ? "" : `: ${detail}`}`)
}

// ── an app, installed ────────────────────────────────────────────────────────
function install(name) {
  const dir = path.join(out, name)
  fs.rmSync(dir, { recursive: true, force: true })
  fs.cpSync(path.join(REPO, "examples", name), dir, { recursive: true, filter: (p) => !/node_modules|dist$/.test(p) })
  const file = path.join(dir, "package.json")
  const pkg = JSON.parse(fs.readFileSync(file, "utf-8"))
  for (const deps of [pkg.dependencies, pkg.devDependencies]) {
    for (const dep of Object.keys(deps)) if (dep.startsWith("@ccss-lang/")) delete deps[dep]
    for (const w of opt.with) {
      const at = w.lastIndexOf("@")
      if (deps[w.slice(0, at)]) deps[w.slice(0, at)] = w.slice(at + 1)
    }
  }
  fs.writeFileSync(file, JSON.stringify(pkg, null, 2))
  execFileSync("npm", ["install", "--no-audit", "--no-fund", "--loglevel=error"], { cwd: dir, stdio: ["ignore", "ignore", "inherit"] })
  const scope = path.join(dir, "node_modules", "@ccss-lang")
  for (const f of fs.readdirSync(opt.tarballs).filter((f) => /^ccss-lang-.*\.tgz$/.test(f))) {
    const to = path.join(scope, f.replace(/^ccss-lang-/, "").replace(/-\d+\.\d+\.\d+\.tgz$/, ""))
    fs.mkdirSync(to, { recursive: true })
    execFileSync("tar", ["xzf", path.resolve(opt.tarballs, f), "-C", to, "--strip-components=1"])
  }
  for (const [bin, js] of [["ccss-types", "cli.js"], ["ccss-check", "check.js"]]) {
    fs.symlinkSync(`../@ccss-lang/vite-plugin/dist/${js}`, path.join(dir, "node_modules", ".bin", bin))
    fs.chmodSync(path.join(scope, "vite-plugin", "dist", js), 0o755)
  }
  const version = (p) => JSON.parse(fs.readFileSync(path.join(dir, "node_modules", p, "package.json"), "utf-8")).version
  const names = [...Object.keys(pkg.dependencies), ...Object.keys(pkg.devDependencies)]
  console.log(`  ${names.map((n) => `${n} ${version(n)}`).join(", ")}`)
  return dir
}
const run = (dir, script) => command(dir, "npm", ["run", "--silent", script])
const command = (dir, name, args = []) => {
  const r = spawnSync(name, args, { cwd: dir, encoding: "utf-8", env: { ...process.env, CCSS_BINARY: "" } })
  return { ok: r.status === 0, text: (r.stdout + r.stderr).trim() }
}
const change = (file, from, to) => {
  const text = fs.readFileSync(file, "utf-8")
  if (!text.includes(from)) throw new Error(`${file} has no ${from}`)
  fs.writeFileSync(file, text.replace(from, () => to))
}

const servers = new Set()
/** Vite serving `dir` (`args`: a mode of its CLI), at a free port. */
async function serve(dir, args) {
  const port = await new Promise((r) => {
    const s = net.createServer().listen(0, "127.0.0.1", () => {
      const { port } = s.address()
      s.close(() => r(port))
    })
  })
  const child = spawn("node", ["node_modules/vite/bin/vite.js", ...args, "--host", "127.0.0.1", "--port", String(port), "--strictPort"], { cwd: dir, stdio: ["ignore", "pipe", "pipe"] })
  servers.add(child)
  child.once("exit", () => servers.delete(child))
  let log = ""
  for (const s of [child.stdout, child.stderr]) s.on("data", (d) => (log += d))
  const url = `http://127.0.0.1:${port}/`
  for (let i = 0; ; i++) {
    if (await fetch(url).then((r) => r.ok, () => false)) break
    if (i > 150) throw new Error(`vite ${args.join(" ")} didn't start: ${log}`)
    await sleep(100)
  }
  return { url, log: () => log, close: () => new Promise((r) => (child.once("exit", r), child.kill())) }
}

// ── Chrome ───────────────────────────────────────────────────────────────────
fs.mkdirSync(out, { recursive: true })
const profile = fs.mkdtempSync(path.join(out, "chrome-"))
const chrome = spawn("google-chrome", ["--headless=new", "--no-first-run", "--disable-extensions", "--disable-background-networking", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "about:blank"], { stdio: ["ignore", "ignore", "pipe"] })
const socket = await new Promise((resolve, reject) => {
  let s = ""
  chrome.stderr.on("data", (d) => {
    const m = /listening on (ws:\S+)/.exec((s += d))
    if (m) resolve(m[1])
  })
  setTimeout(() => reject(new Error(`Chrome didn't start: ${s}`)), 15000)
})
const ws = new WebSocket(socket)
await new Promise((r) => (ws.onopen = r))
let id = 0
const waiting = new Map()
const errors = []
ws.onmessage = ({ data }) => {
  const m = JSON.parse(data)
  if (m.id) {
    const [ok, no] = waiting.get(m.id)
    waiting.delete(m.id)
    m.error ? no(new Error(JSON.stringify(m.error))) : ok(m.result)
  } else if (m.method === "Runtime.exceptionThrown") errors.push(m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text)
  else if (m.method === "Runtime.consoleAPICalled" && m.params.type === "error") errors.push(m.params.args.map((a) => a.value ?? a.description).join(" "))
  else if (m.method === "Log.entryAdded" && m.params.entry.level === "error" && !/favicon/.test(m.params.entry.url ?? "")) errors.push(m.params.entry.text)
}
const send = (method, params = {}, sessionId) =>
  new Promise((ok, no) => {
    waiting.set(++id, [ok, no])
    ws.send(JSON.stringify({ id, method, params, sessionId }))
  })
const { targetId } = await send("Target.createTarget", { url: "about:blank" })
const { sessionId: S } = await send("Target.attachToTarget", { targetId, flatten: true })
for (const domain of ["Page", "Runtime", "Log"]) await send(`${domain}.enable`, {}, S)
await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "dark" }] }, S)
// Every frame that has the card: its background, each time it changes.
await send("Page.addScriptToEvaluateOnNewDocument", { source: `window.__frames = [];
  (function frame() { const m = document.querySelector("main")
    if (m) { const c = getComputedStyle(m).backgroundColor; if (__frames.at(-1) !== c) __frames.push(c) }
    requestAnimationFrame(frame) })()` }, S)
const page = async (expression) => {
  const r = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true }, S)
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text)
  return r.result.value
}
/** Waits for `expression` to be `want`; the last value it had, and how long it took. */
async function until(expression, want, ms = 8000) {
  const start = performance.now()
  for (;;) {
    const got = await page(expression).catch((e) => `(${e.message.split("\n")[0]})`)
    const took = Math.round(performance.now() - start)
    if (got === want || took > ms) return { ok: got === want, got, took }
    await sleep(15)
  }
}
const CARD = `getComputedStyle(document.querySelector("main")).backgroundColor`
const button = (n) => `document.querySelectorAll("main button")[${n}]`
const BG = (n) => `getComputedStyle(${button(n)}).backgroundColor`
const DARK = "rgb(29, 29, 31)", LIGHT = "rgb(255, 255, 255)", ACCENT = "rgb(122, 162, 255)", DANGER = "rgb(198, 40, 40)"
const expect = async (what, expression, want) => {
  const r = await until(expression, want)
  say(r.ok, what, r.ok ? "" : `${JSON.stringify(r.got)}, not ${JSON.stringify(want)}`)
}
const open = async (url) => {
  await send("Page.navigate", { url }, S)
  await until(`!!document.querySelector("main button")`, true)
}

async function works(url, where) {
  await open(url)
  await page("localStorage.clear()")
  await open(url)
  await expect(`${where}: the visitor's palette`, CARD, DARK)
  if (where === "build") await expect("build: no frame in another palette", "JSON.stringify(__frames)", JSON.stringify([DARK]))
  await expect(`${where}: a variant`, BG(1), ACCENT)
  await page(`${button(1)}.click()`)
  await expect(`${where}: the variant follows the component's state`, BG(1), DANGER)
  await page(`${button(0)}.click()`)
  await expect(`${where}: the palette switches`, CARD, LIGHT)
  await expect(`${where}: the component hears of it`, `${button(0)}.textContent.trim().replace(/\\s+/g, " ")`, "Use the dark palette")
  await open(url)
  await expect(`${where}: the choice is kept after a reload`, CARD, LIGHT)
  await page("localStorage.clear()")
}

for (const name of APPS) {
  console.log(`\n${name}`)
  errors.length = 0
  try {
    const dir = install(name)
    const src = (f) => path.join(dir, "src", f)

    const types = run(dir, "typecheck")
    say(types.ok, "types: the app typechecks", types.ok ? "" : `\n${types.text}`)
    const check = () => command(dir, path.join(dir, "node_modules", ".bin", "ccss-check"))
    const right = check()
    const checker = /\] (\S+) [^\n]*: no errors$/.exec(right.text)?.[1]
    say(right.ok && checker === CHECKER[name], "types: ccss-check passes", right.ok && checker === CHECKER[name] ? checker : `\n${right.text}`)
    change(src(COMPONENT[name]), /vue$/.test(COMPONENT[name]) ? "'danger'" : '"danger"', /vue$/.test(COMPONENT[name]) ? "'loud'" : '"loud"')
    const wrong = run(dir, "typecheck")
    say(!wrong.ok && /loud/.test(wrong.text), "types: an option that doesn't exist is an error", !wrong.ok && /loud/.test(wrong.text) ? "" : wrong.text.slice(-400))
    const caught = check()
    say(!caught.ok && /loud/.test(caught.text), "types: ccss-check fails on it", !caught.ok && /loud/.test(caught.text) ? "" : caught.text.slice(-400))
    change(src(COMPONENT[name]), /vue$/.test(COMPONENT[name]) ? "'loud'" : '"loud"', /vue$/.test(COMPONENT[name]) ? "'danger'" : '"danger"')

    const built = run(dir, "build")
    say(built.ok, "build", built.ok ? "" : `\n${built.text}`)
    const preview = await serve(dir, ["preview"])
    await works(preview.url, "build")
    await preview.close()

    fs.writeFileSync(src("frame.ccss"), ".frame {\n  outline: 3px solid rgb(1, 2, 3);\n}\n")
    const dev = await serve(dir, [])
    await works(dev.url, "dev")
    await open(dev.url)
    await page(`window.__same = true; ${button(1)}.click()`)
    await until(BG(1), DANGER)
    const edit = async (what, file, from, to, expression, want) => {
      change(src(file), from, to)
      const r = await until(expression, want)
      const same = await page("window.__same === true")
      const kept = (await page(`${button(1)}.textContent.trim()`)) === "Danger"
      say(r.ok && same, `dev: ${what}, shown without a reload`, `${r.ok ? `${r.took} ms` : `${JSON.stringify(r.got)}, not ${want}`}${same ? "" : ", the page reloaded"}, the component's state ${kept ? "kept" : "lost"}`)
      if (!same || !kept) {
        await page(`window.__same = true; ${kept ? "0" : `${button(1)}.click()`}`)
        await sleep(100)
      }
    }
    await edit("a value", "button.ccss", "#c62828", "#00695c", BG(1), "rgb(0, 105, 92)")
    await edit("a class list", "card.ccss", ".card {\n", ".card {\n  @compose { frame; }\n", `getComputedStyle(document.querySelector("main")).outlineColor`, "rgb(1, 2, 3)")
    await edit("a theme value", "theme.ccss", "--surface: #1d1d1f", "--surface: #0a0a0a", CARD, "rgb(10, 10, 10)")
    await dev.close()
    say(!/error/i.test(dev.log()), "dev: no error from the server", /error/i.test(dev.log()) ? dev.log().slice(-600) : "")
    say(errors.length === 0, "no error in the page", errors.length ? `\n    ${[...new Set(errors)].join("\n    ").slice(0, 900)}` : "")
  } catch (e) {
    say(false, "the check ran", e.message.slice(0, 900))
  } finally {
    // A check that threw left its server running.
    for (const server of servers) server.kill()
  }
}

ws.close()
chrome.kill()
await sleep(300)
fs.rmSync(profile, { recursive: true, force: true })
console.log(`\nframeworks-check: ${failed ? `${failed} failed` : "PASS"}`)
process.exit(failed ? 1 : 0)
