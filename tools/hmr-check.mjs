#!/usr/bin/env node
/**
 * CONTRIBUTING.md's contract line 5: hot reload, fast and accurate.
 *
 * A corpus in a Vite dev server with the plugin, drawn in headless Chrome: a page that imports
 * every .ccss module and draws each class list (a string export, a component's base and each of
 * its variant options) on an element of its own, applies a theme, and re-draws from the new
 * module when one changes, as React Fast Refresh does in an app. Then, round-robin, each kind of
 * edit in the edits file is written, alternating between its two texts:
 *
 * - Time: from the edited file's write returning to the first frame whose requestAnimationFrame
 *   sees the watched element's property at its new computed value (that frame paints it): the
 *   value a cold start of the sources the edit leads to draws there, the reference the accuracy
 *   check compares with (below), built before the edit is timed. It's the value of the state of
 *   every edited file, not of the kind's own alone: an edit's value can depend on another kind's
 *   (an @inject's new variable is `unset`, so its color is inherited from a theme value another
 *   kind edits). An edit that would draw what's drawn before it can't be timed: the run stops,
 *   naming it. A frame that paints any other value on the way (a file read mid-write, say) isn't
 *   the edit's paint; such edits are counted, required 0. p90 and median per kind, required p90
 *   <= --target ms. An edit marked `reload` (it adds or removes a class) reloads the page by
 *   design: it's timed to the reloaded page's first frame, apart.
 *   Each time is split by marks from the server and the page:
 *     watcher      the write to Vite's watcher event
 *     theme sync   the plugin's `ccss --theme-sync`, as spawned
 *     compile      the plugin's `ccss --build` (or its daemon's answer)
 *     plugin       the rest of the plugin's handleHotUpdate, to the update's send
 *     Vite         Vite before the plugins and after them, to the update's send
 *     serve        the requests the page makes after the send, while the server answers them
 *     browser      the rest: the message, the module's evaluation, style, the frame
 *   Kept beside them, not in the time: the save, the edit's write from its start to its return,
 *   and the edits whose watcher event came before their save returned (on an ARM board's SD card
 *   the close can wait): each such time leaves out the server's work during the save.
 *   The floor is the same kind of edit to a plain .css file the page imports.
 * - Accuracy: after every edit, once the server is quiet, every computed property of every
 *   element compared with a cold start of the same sources (a second server on a copy, with an
 *   empty cache, its page in a second tab; one per state the edited files are in): (element,
 *   property) pairs that differ, required 0. Read apart, the same against a fresh load from the
 *   live server (in a frame the size of the window): what the page missed of what the server
 *   had. A page reload that no edit asked for is counted, required 0; so is an edit whose
 *   watched value never changes, or whose reload never comes.
 *
 * The dev server runs in a process of its own (Vite, the plugin, the marks, sent to the harness
 * over IPC), like an app's: the harness's memory would slow every process the plugin starts. Its
 * memory and the files it watches are reported. Machine, kernel, CPU, Chrome, Vite, node, the
 * binary's sha256, the harness's commit and the date go with every run, and every edit's marks
 * are kept (report.json). Chrome and the server are killed however the run ends.
 *
 * The host's network: Chrome cancels every request in flight, to 127.0.0.1 too, when the host's
 * addresses change (net::ERR_NETWORK_CHANGED; on the build host, IPv6 addresses renewed every few
 * minutes), and a module whose fetch failed stays failed in its page. A load, an edit or a fresh
 * load that Chrome failed a request of for the host is redone, and counted apart; every wait on a
 * page is limited in time.
 *
 * --control stale: the plugin rebuilds only the edited file (a build that skips the whole-tree
 * rebuild), so an edit to a style others compose leaves their rules stale: the accuracy line and
 * that kind's time must fail. Run it with `--n 1` and without `--daemon`: the daemon drops every
 * file it isn't sent, so nothing compiles, and a second edit undoes one the page never drew,
 * which stops the run.
 *
 * --tailwind: the app has Tailwind, its packages linked from that folder, and its ccss.json names
 * the Tailwind generator, with an entry of `@import "tailwindcss" prefix(tw);` alone (a project
 * may have classes of its own named as Tailwind's, such as `flex-row`, and composing one that's
 * both is an error). An edit kind marked `tailwind` runs only then. One marked `fresh` has `{n}` in its
 * second text, a number no edit before had, so each such edit composes a utility not yet made: its
 * time is that of those edits alone, not of the ones that take it out again.
 *
 * An edit kind marked `apart` is timed and checked like the others but kept out of the line's
 * time. After every edit, each hot update the server ran is kept with the compiler runs it made
 * (the plugin's handleHotUpdate is wrapped so each run and each send carries the file it's for):
 * those an edit's own writes set off (theme sync rewriting the theme files) are reported apart,
 * with when the server was done. Once every edit is undone, the sources are compared with the
 * start: theme sync's rewrites should be undone too.
 *
 * The server's and the compiler daemon's resident memory are reported at the start and after the
 * last edit; then, the page still open, their CPU time and the times their threads were scheduled
 * over a quiet --rest seconds (60), from /proc: at rest, both should be about 0. Once the server
 * has closed, what it wrote (its cache's dev outputs and theme manifest) is compared, file for
 * file by sha256, with a fresh `--build --dev` of the same final sources into a folder of its
 * own, each folder's path masked: a daemon's cache gone stale would show there, required equal.
 *
 * --self-test offline: the harness's own test. The first timed edit, the first fresh load and the
 * first reference each have a request failed as an offline host's would; each must be redone.
 * --self-test torn: the first timed edit of the first kind is written with a pause between its
 * file's truncation and its text, as a writer descheduled mid-write: a page that paints the
 * part-written file's value on the way must be caught (the painted-on-the-way line then fails).
 * Run it with `--kinds floor`: Vite loads a plain .css file when the page asks, empty or not,
 * while the plugin's hot update awaits Vite's read(), which waits out an empty file (up to 100 ms
 * for its mtime to change), so a .ccss edit torn this way builds its whole text.
 * --self-test expect: the first timed edit of the first kind that isn't a reload waits for a
 * value planted wrong, one no edit draws: it must be counted as never drawn.
 *
 * usage: node tools/hmr-check.mjs --ccss <binary> --src <corpus dir> --edits <edits.json>
 *        --node-modules <a node_modules holding vite> --esbuild <binary> --out <dir>
 *        [--config ccss.json] [--app-css <file>] [--tailwind <a node_modules holding tailwindcss and @tailwindcss/node>] [--n 30] [--target 100] [--busy] [--daemon]
 *        [--control stale] [--self-test offline|torn|expect] [--kinds a,b] [--cpu-prof <dir>] [--chrome google-chrome]
 *        [--timeout 10000] [--rest 60]
 *
 * The edits file is JSON: `themes`, the variant each axis starts with (`{ "palette": "dark" }`),
 * and `kinds`, the kinds of edit, each an object of:
 *   kind     its name in the report ("1")
 *   what     what it edits, in words
 *   file     the file it edits, by its path under --src
 *   values   the two texts it alternates between, the first in the file once
 *   watch    the class list and the property whose value it changes, such as
 *            ["button.ccss:_button.variant=default", "max-height"]: a file, then a string export
 *            (`cardStyles`), or a resolver (`_button`) alone or with one of its options
 *   reload, apart, tailwind, fresh   true for what each says above; a `reload` kind's second text is
 *            added to the end of the file
 */
import { AsyncLocalStorage } from "node:async_hooks"
import cp from "node:child_process"
import crypto from "node:crypto"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { syncBuiltinESMExports } from "node:module"
import { parseArgs, promisify } from "node:util"
import { fileURLToPath, pathToFileURL } from "node:url"

const HERE = path.dirname(fileURLToPath(import.meta.url))
const REPO = path.resolve(HERE, "..")

const { values: a } = parseArgs({
  options: {
    ccss: { type: "string" },
    src: { type: "string" },
    edits: { type: "string" },
    "node-modules": { type: "string" },
    esbuild: { type: "string" },
    out: { type: "string" },
    config: { type: "string" },
    "app-css": { type: "string" },
    tailwind: { type: "string" },
    n: { type: "string", default: "30" },
    target: { type: "string", default: "100" },
    busy: { type: "boolean", default: false },
    daemon: { type: "boolean", default: false },
    control: { type: "string" },
    chrome: { type: "string", default: "google-chrome" },
    timeout: { type: "string", default: "10000" },
    // the quiet seconds after the last edit over which the server's and the daemon's cost at rest is read
    rest: { type: "string", default: "60" },
    // the reference mode (a child process of the run): a cold start of <dir>, its page's styles
    reference: { type: "string" },
    "cdp-port": { type: "string" },
    "ref-out": { type: "string" },
    "plugin-mjs": { type: "string" },
    // the serve mode (a child process of the run): the measured dev server on <dir>
    serve: { type: "string" },
    // the harness's own test: the browser goes offline during the first timed edit, the first
    // fresh load and the first reference, which must then be redone
    "self-test": { type: "string" },
    // only these kinds of the edits file (comma-separated), e.g. one whose writes would disturb another's
    kinds: { type: "string" },
    // the dev server's process under V8's CPU profiler: a .cpuprofile in <dir> when it exits
    "cpu-prof": { type: "string" },
    // the measured dev server's Vite log level (info: its "page reload" lines, with their reason)
    "vite-log": { type: "string", default: "warn" },
  },
})
// Absolute, before the servers change folder.
for (const k of ["ccss", "src", "edits", "node-modules", "esbuild", "out", "config", "app-css", "tailwind", "reference", "ref-out", "plugin-mjs", "serve", "cpu-prof"]) {
  if (a[k]) a[k] = path.resolve(a[k])
}
const N = Number(a.n)
const TARGET = Number(a.target)
const TIMEOUT = Number(a.timeout)
const now = () => performance.timeOrigin + performance.now()
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
const sh = (cmd, args) => cp.execFileSync(cmd, args, { encoding: "utf-8" }).trim()
const sha256 = (p) => crypto.createHash("sha256").update(fs.readFileSync(p)).digest("hex")

// ── the DevTools protocol ────────────────────────────────────────────────────

const VIEWPORT = { width: 1200, height: 900, deviceScaleFactor: 1, mobile: false }
/** The main page's connection's `send`, once it's open. */
let cdp = null
async function connect(wsUrl, onEvent = () => {}) {
  const ws = new WebSocket(wsUrl)
  await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = j)))
  let seq = 0
  const pending = new Map()
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data)
    if (m.id && pending.has(m.id)) {
      pending.get(m.id)(m)
      pending.delete(m.id)
    } else onEvent(m)
  }
  const send = (method, params = {}) =>
    new Promise((resolve) => {
      const id = ++seq
      pending.set(id, resolve)
      ws.send(JSON.stringify({ id, method, params }))
    })
  return { ws, send }
}
async function evaluate(expression, on = cdp) {
  const r = await on("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true })
  if (r.error) throw new Error(`${expression}: ${r.error.message}`)
  if (r.result.exceptionDetails) {
    throw new Error(`${expression}: ${r.result.exceptionDetails.exception?.description ?? r.result.exceptionDetails.text}`)
  }
  return r.result.result.value
}
/**
 * Chrome cancels every request in flight, to 127.0.0.1 too, when the host's addresses change (an
 * IPv6 address renewed or deprecated): `net::ERR_NETWORK_CHANGED`. A module whose fetch failed
 * stays failed in its document, so the page never runs. That's the host, not the dev server: a
 * load or an edit it spoils is redone, and counted. The others (refused, reset, a status) are the
 * server's, and fail the run as they come.
 */
const HOST_NET = /net::ERR_(NETWORK_CHANGED|NETWORK_IO_SUSPENDED|INTERNET_DISCONNECTED)\b/
/** Collects the host's network errors from a connection's Log events, by time. */
function hostNetWatch(into) {
  return (m) => {
    if (m.method === "Log.entryAdded" && HOST_NET.test(m.params.entry.text)) into.push({ t: now(), text: m.params.entry.text.slice(0, 300), url: m.params.entry.url ?? "" })
  }
}
const sinceT = (xs, t) => xs.filter((x) => x.t >= t)
/** Groups error times into events (a change cancels every request in flight at once). */
const events = (xs) => xs.reduce((n, x, i) => (i === 0 || x.t - xs[i - 1].t > 1000 ? n + 1 : n), 0)
/**
 * `--self-test offline`: once armed, a connection's next script request fails as an offline
 * host's would (net::ERR_INTERNET_DISCONNECTED), through the protocol's request interception.
 */
function failer() {
  let send = null
  let armed = false
  return {
    bind(s) {
      send = s
    },
    onEvent(m) {
      if (m.method !== "Fetch.requestPaused") return
      if (armed) {
        armed = false
        send("Fetch.failRequest", { requestId: m.params.requestId, errorReason: "InternetDisconnected" })
        send("Fetch.disable")
      } else send("Fetch.continueRequest", { requestId: m.params.requestId })
    },
    async arm() {
      armed = true
      await send("Fetch.enable", { patterns: [{ urlPattern: "*", resourceType: "Script", requestStage: "Request" }] })
    },
    async disarm() {
      if (!armed) return
      armed = false
      await send("Fetch.disable")
    },
  }
}

/** The page's id once it has drawn and applied its theme (after a reload, the new page's). */
async function pageReady(notId, limit = 60_000, on = cdp) {
  const t0 = now()
  let last = null
  for (;;) {
    try {
      const r = await evaluate(
        `window.__h && window.__h.id !== ${JSON.stringify(notId ?? "")} ? window.__h.ready.then(` +
          `() => ({ id: window.__h.id, readyAt: window.__h.readyAt, origin: performance.timeOrigin }),` +
          `(e) => ({ id: window.__h.id, error: String(e && e.stack || e) })) : null`,
        on,
      )
      if (r && !r.error) return r
      if (r) last = r.error
    } catch (e) {
      last = String(e)
    }
    if (now() - t0 > limit) throw new Error(`the page never became ready${last ? `: ${last}` : ""}`)
    await sleep(5)
  }
}

// ── the reference mode: a child process, a cold start of --reference's sources ─────────────

if (a.reference) {
  const vitePkg = path.join(path.resolve(a["node-modules"]), "vite")
  const vite = await import(pathToFileURL(path.join(vitePkg, JSON.parse(fs.readFileSync(path.join(vitePkg, "package.json"))).exports["."])).href)
  const { ccss } = await import(pathToFileURL(path.resolve(a["plugin-mjs"])).href)
  const binary = path.resolve(a.ccss)
  process.chdir(a.reference)
  const rs = await vite.createServer({
    root: a.reference,
    configFile: false,
    logLevel: "warn",
    clearScreen: false,
    server: { host: "127.0.0.1", port: 5391, strictPort: false },
    optimizeDeps: { noDiscovery: true, include: [] },
    plugins: [ccss({ binary, daemon: a.daemon })],
  })
  await rs.listen()
  const port = a["cdp-port"]
  const t = await (await fetch(`http://127.0.0.1:${port}/json/new?about:blank`, { method: "PUT" })).json()
  const net = []
  const onNet = hostNetWatch(net)
  const fail = failer()
  const conn = await connect(t.webSocketDebuggerUrl, (m) => {
    onNet(m)
    fail.onEvent(m)
  })
  fail.bind(conn.send)
  try {
    await conn.send("Log.enable")
    await conn.send("Emulation.setDeviceMetricsOverride", VIEWPORT)
    if (a["self-test"] === "offline") await fail.arm()
    await conn.send("Page.navigate", { url: rs.resolvedUrls.local[0] })
    const redone = []
    let notId = null
    for (let attempt = 0; ; attempt++) {
      const t0 = now()
      const r = await pageReady(notId, 30_000, conn.send).then(
        (x) => x,
        (e) => e,
      )
      const spoiled = sinceT(net, t0)
      if (!(r instanceof Error) && !spoiled.length) break
      if (!spoiled.length || attempt === 3) throw r instanceof Error ? r : new Error(`the host's network changed on every load: ${JSON.stringify(spoiled[0])}`)
      redone.push({ errors: spoiled.length, first: spoiled[0] })
      if (!(r instanceof Error)) notId = r.id
      await conn.send("Page.reload", { ignoreCache: true })
    }
    const r = await evaluate("({ digest: window.__h.digest(), styles: window.__h.all() })", conn.send)
    fs.writeFileSync(`${a["ref-out"]}.json`, JSON.stringify(r.styles))
    fs.writeFileSync(`${a["ref-out"]}.digest.json`, JSON.stringify(r.digest))
    fs.writeFileSync(`${a["ref-out"]}.redone.json`, JSON.stringify(redone))
  } finally {
    conn.ws.close()
    await fetch(`http://127.0.0.1:${port}/json/close/${t.id}`).catch(() => {})
    await rs.close()
  }
  process.exit(0)
}

// ── the serve mode: a child process, the measured dev server ─────────────────────────────────
//
// Only Vite, the plugin and the marks: the harness's own memory would make every process the
// plugin starts slower to start (fork copies the parent's page tables).

if (a.serve) {
  let inflight = 0
  const send = (msg) => process.send(msg)
  const act = () => send({ inflight, t: now() })
  const push = (m) => send({ m, inflight, t: now() })
  const mark = (k, extra = {}) => push({ k, t: now(), ...extra })
  // The file whose hot update is running (the plugin's handleHotUpdate, wrapped below): Vite
  // runs each watcher change's update at once, so an edit's and those its writes set off overlap.
  const by = new AsyncLocalStorage()

  // The plugin's compiler runs, timed from outside it: execFile (one-shot) and spawn (the
  // daemon), patched before the plugin is loaded. promisify(execFile) uses the original's custom
  // form, so the wrapper keeps it.
  const origExecFile = cp.execFile
  const origSpawn = cp.spawn
  const what = (args) => (Array.isArray(args) ? args.find((x) => x.startsWith("--")) ?? "file" : "?")
  // from the call: starting a process (fork, exec) is the compiler run's cost, not the plugin's
  const track = (child, w, t) => {
    const m = { k: "spawn", what: w, t, call: now() - t, for: by.getStore() }
    inflight++
    act()
    child.on("exit", () => {
      inflight--
      m.t1 = now()
      push(m)
    })
    return child
  }
  const wrapped = function (file, args, ...rest) {
    const t = now()
    return track(origExecFile.call(this, file, args, ...rest), what(args), t)
  }
  wrapped[promisify.custom] = (file, args, ...rest) => {
    const t = now()
    const p = origExecFile[promisify.custom](file, args, ...rest)
    track(p.child, what(args), t)
    return p
  }
  cp.execFile = wrapped
  cp.spawn = function (cmd, args, ...rest) {
    const child = origSpawn.call(this, cmd, args, ...rest)
    if (Array.isArray(args) && args.includes("--daemon")) {
      // One request at a time: a write to its stdin starts one, its answer's DONE line ends it.
      // (No timer: one in the server would wake it at rest, and count as the server's.)
      const write = child.stdin.write.bind(child.stdin)
      let open = null
      let tail = ""
      child.stdin.write = (chunk, ...r) => {
        open = { k: "spawn", what: "--daemon", t: now(), for: by.getStore() }
        tail = ""
        inflight++
        act()
        return write(chunk, ...r)
      }
      child.stdout.on("data", (chunk) => {
        if (!open) return
        tail = (tail + String(chunk)).slice(-6)
        if (tail === "DONE\n" || tail.endsWith("\nDONE\n")) {
          open.t1 = now()
          inflight--
          push(open)
          open = null
        }
      })
    }
    return child
  }
  // The plugin's reads under its cache, from outside it, while one of its hot updates runs: each
  // read of the theme manifest (themes.json), with its length and whether the update's own file is
  // among its sources; and any other read that came back empty. The compiler renames each file it
  // writes into place, so none should be read mid-write: a hot update that did read one so could
  // take another branch (a theme file's CSS handed to Vite as a module instead of sent as
  // ccss:theme-update).
  // Every theme source any read of the manifest named (the plugin's reads at startup too), so a hot
  // update is known for a theme file's even when it reads nothing.
  const themeRefs = new Set()
  const origRead = fs.readFileSync
  fs.readFileSync = function (p, ...rest) {
    const out = origRead.call(this, p, ...rest)
    const f = by.getStore()
    if (typeof p === "string" && p.includes("vite-plugin-ccss") && path.basename(p) === "themes.json") {
      let refs = null
      try {
        refs = []
        JSON.parse(String(out), (k, v) => (typeof v === "string" && v.endsWith(".ccss") && refs.push(v), v))
      } catch {
        refs = null
      }
      for (const r of refs ?? []) themeRefs.add(r)
      if (f) mark("read-manifest", { for: f, len: out.length, refs: refs?.length ?? null, theme: refs ? refs.some((r) => f.endsWith(path.sep + r)) : null })
    } else if (f && typeof p === "string" && p.includes("vite-plugin-ccss") && out.length === 0) {
      mark("read-empty", { for: f, file: path.basename(p) })
    }
    return out
  }
  syncBuiltinESMExports()

  const vitePkg = path.join(a["node-modules"], "vite")
  const vite = await import(pathToFileURL(path.join(vitePkg, JSON.parse(fs.readFileSync(path.join(vitePkg, "package.json"))).exports["."])).href)
  const { ccss } = await import(pathToFileURL(a["plugin-mjs"]).href)
  const harnessPre = {
    name: "hmr-check:pre",
    enforce: "pre",
    configureServer(server) {
      server.watcher.on("change", (f) => mark("watch", { f }))
      server.middlewares.use((req, res, next) => {
        const m = { k: "request", url: req.url, t: now() }
        inflight++
        act()
        res.on("close", () => {
          inflight--
          m.t1 = now()
          push(m)
        })
        next()
      })
      const wrap = (ch, name) => {
        if (!ch || ch.__hmrCheck) return
        const orig = ch.send.bind(ch)
        ch.send = (...args) => {
          const p = typeof args[0] === "object" ? args[0] : { type: args[0] }
          // A full-reload's path and triggeredBy say which update Vite reloaded for, when it's Vite's.
          const why = p.type === "full-reload" ? { path: p.path, triggeredBy: p.triggeredBy } : {}
          mark("send", { what: p.type === "custom" ? p.event : p.type, via: name, for: by.getStore(), ...why })
          return orig(...args)
        }
        ch.__hmrCheck = true
      }
      wrap(server.ws, "ws")
      wrap(server.hot, "hot")
      wrap(server.environments?.client?.hot, "client")
    },
    // The plugin's hook asks to run first: this one, asking too, comes before it.
    handleHotUpdate: {
      order: "pre",
      handler({ file }) {
        mark("hot", { f: file, theme: [...themeRefs].some((r) => file.endsWith(path.sep + r)) })
      },
    },
  }
  const harnessPost = {
    name: "hmr-check:post",
    enforce: "post",
    handleHotUpdate({ file }) {
      mark("hot-done", { f: file })
    },
  }
  /** The plugin with its handleHotUpdate run under `by`, the file it's for. */
  const tagged = (plugin) => {
    const h = plugin.handleHotUpdate
    if (!h) return plugin
    const fn = typeof h === "function" ? h : h.handler
    // What it returned, too: the modules Vite then updates (and reloads for, if one reaches no
    // module that accepts it).
    const run = function (ctx) {
      return by.run(ctx.file, async () => {
        const res = await fn.call(this, ctx)
        mark("returned", { f: ctx.file, ids: Array.isArray(res) ? res.map((m) => m.id ?? m.url ?? m.file) : res === undefined ? null : [] })
        return res
      })
    }
    plugin.handleHotUpdate = typeof h === "function" ? run : { ...h, handler: run }
    return plugin
  }
  // From the app's own folder, as an app's dev server runs (the plugin watches `**/*.ccss` there).
  process.chdir(a.serve)
  const server = await vite.createServer({
    root: a.serve,
    configFile: false,
    logLevel: a["vite-log"],
    clearScreen: false,
    server: { host: "127.0.0.1", port: 5291, strictPort: false },
    optimizeDeps: { noDiscovery: true, include: [] },
    plugins: [harnessPre, ...[ccss({ binary: a.ccss, daemon: a.daemon })].flat().map(tagged), harnessPost],
  })
  await server.listen()
  process.on("message", async (msg) => {
    if (msg === "watched") send({ watched: Object.values(server.watcher.getWatched()).reduce((n, f) => n + f.length, 0), rss: process.memoryUsage().rss })
    if (msg === "close") {
      await server.close()
      process.exit(0)
    }
  })
  process.on("disconnect", () => process.exit(0))
  send({ ready: server.resolvedUrls.local[0] })
  await new Promise(() => {}) // the server runs until the harness says close
}

for (const k of ["ccss", "src", "edits", "node-modules", "esbuild", "out"]) {
  if (!a[k]) {
    console.error(`hmr-check: --${k} is required`)
    process.exit(2)
  }
}

// ── the app ──────────────────────────────────────────────────────────────────

const out = path.resolve(a.out)
fs.rmSync(out, { recursive: true, force: true })
const app = path.join(out, "app")
fs.mkdirSync(app, { recursive: true })
fs.cpSync(path.resolve(a.src), path.join(app, "src"), { recursive: true })
if (a.config) fs.copyFileSync(a.config, path.join(app, "ccss.json"))
if (a.tailwind) {
  const config = a.config ? JSON.parse(fs.readFileSync(a.config, "utf-8")) : {}
  config.generators = { tailwind: { entry: "./tailwind.css" } }
  fs.writeFileSync(path.join(app, "ccss.json"), JSON.stringify(config, null, 2))
  fs.writeFileSync(path.join(app, "tailwind.css"), '@import "tailwindcss" prefix(tw);\n')
}
/** The packages the app in `dir` finds: the runtime, and Tailwind's with --tailwind. */
function linkPackages(dir) {
  const modules = path.join(dir, "node_modules")
  fs.mkdirSync(path.join(modules, "@ccss-lang"), { recursive: true })
  fs.symlinkSync(path.join(REPO, "packages", "runtime"), path.join(modules, "@ccss-lang", "runtime"))
  if (!a.tailwind) return
  for (const name of ["tailwindcss", "@tailwindcss"]) fs.symlinkSync(path.join(a.tailwind, name), path.join(modules, name))
}
const spec = JSON.parse(fs.readFileSync(a.edits, "utf-8"))
const ccssFiles = []
;(function walk(d) {
  for (const e of fs.readdirSync(d, { withFileTypes: true }).sort((x, y) => (x.name < y.name ? -1 : 1))) {
    const p = path.join(d, e.name)
    if (e.isDirectory()) walk(p)
    else if (e.name.endsWith(".ccss")) ccssFiles.push(path.relative(path.join(app, "src"), p))
  }
})(path.join(app, "src"))

fs.writeFileSync(path.join(app, "floor.css"), ".floor-probe {\n  padding-top: 1px;\n}\n")
if (a["app-css"]) fs.copyFileSync(a["app-css"], path.join(app, "app.css"))
fs.writeFileSync(
  path.join(app, "index.html"),
  `<!doctype html><html><head><meta charset="utf-8">
<style>html,body{margin:0;overflow:hidden}*,*::before,*::after{transition:none!important;animation:none!important}</style>
</head><body><div id="root"></div><script type="module" src="/main.js"></script></body></html>
`,
)
const imports = ccssFiles.map((f, i) => `import * as m${i} from "./src/${f}"`).join("\n")
fs.writeFileSync(
  path.join(app, "main.js"),
  `${imports}
import { theme, loaders } from "virtual:ccss-themes"
import "./floor.css"
${a["app-css"] ? 'import "./app.css"' : ""}

const FILES = ${JSON.stringify(ccssFiles)}
const MODS = [${ccssFiles.map((_, i) => `m${i}`).join(", ")}]
const THEMES = ${JSON.stringify(spec.themes ?? {})}
const fresh = new URLSearchParams(location.search).has("fresh")

// Each class list: a string export, a component's base and each of its variant options.
function lists() {
  const out = []
  FILES.forEach((file, i) => {
    for (const [name, v] of Object.entries(MODS[i])) {
      if (name.endsWith("Styles") && typeof v === "string") out.push([file + ":" + name, i, (m) => m[name]])
      else if (name.startsWith("_") && v && typeof v === "object" && "base" in v) {
        const r = name.slice(1) + "Styles"
        if (typeof MODS[i][r] !== "function") continue
        out.push([file + ":" + name, i, (m) => m[r]()])
        for (const [axis, opts] of Object.entries(v.variants || {}))
          for (const opt of Object.keys(opts)) out.push([file + ":" + name + "." + axis + "=" + opt, i, (m) => m[r]({ [axis]: opt })])
      }
    }
  })
  out.push(["floor", -1, () => "floor-probe"])
  return out
}
const els = new Map()
function render() {
  const root = document.getElementById("root")
  for (const [key, i, cls] of lists()) {
    let el = els.get(key)
    if (!el) {
      const host = document.createElement("div")
      host.style.cssText = "position:relative;contain:strict;width:400px;height:300px"
      el = document.createElement(${JSON.stringify(spec.tag ?? "div")})
      el.setAttribute("data-key", key)
      host.appendChild(el)
      root.appendChild(host)
      els.set(key, el)
    }
    el.className = cls(i < 0 ? null : MODS[i])
  }
}
render()
const ready = Promise.all(Object.keys(loaders).map((axis) => theme.apply(axis, THEMES[axis] ?? Object.keys(loaders[axis])[0])))
  .then(() => new Promise((r) => requestAnimationFrame(() => r())))

const T = () => performance.timeOrigin + performance.now()
const h = (window.__h = { id: Math.random().toString(36).slice(2), marks: [], ready, fresh })
ready.then(() => (h.readyAt = T()))

if (import.meta.hot) {
  import.meta.hot.accept(${JSON.stringify(ccssFiles.map((f) => "./src/" + f))}, (mods) => {
    mods.forEach((m, i) => { if (m) MODS[i] = m })
    render()
    h.marks.push({ k: "rendered", t: T() })
  })
  for (const ev of ["vite:beforeUpdate", "vite:afterUpdate", "vite:beforeFullReload", "ccss:theme-update"])
    import.meta.hot.on(ev, () => h.marks.push({ k: ev, t: T() }))
}

// Every computed property of every element, by key.
function styles(doc, elements) {
  const out = {}
  for (const [key, el] of elements) {
    const cs = doc.defaultView.getComputedStyle(el)
    const o = {}
    for (let j = 0; j < cs.length; j++) o[cs[j]] = cs.getPropertyValue(cs[j])
    out[key] = o
  }
  return out
}
let watching = null
// Watches until the property is at the value the edit sets (want; with none, any other value):
// each value painted on the way is recorded, since a frame that paints another value (a file read
// mid-write, say) isn't the edit's paint.
h.arm = (key, prop, want) => {
  const el = els.get(key)
  if (!el) throw new Error("no element " + key)
  const before = getComputedStyle(el).getPropertyValue(prop)
  h.marks = []
  const wrong = []
  watching = new Promise((resolve) => {
    const t0 = T()
    let last = before
    const tick = () => {
      const v = getComputedStyle(els.get(key)).getPropertyValue(prop)
      if (want == null ? v !== before : v === want) return resolve({ t: T(), value: v, wrong })
      if (v !== last) wrong.push({ t: T(), value: v })
      last = v
      if (T() - t0 > ${TIMEOUT}) return resolve({ timeout: true, value: v, wrong })
      requestAnimationFrame(tick)
    }
    requestAnimationFrame(tick)
  })
  return before
}
h.painted = () => watching.then((r) => ({ ...r, marks: h.marks }))
// Each element's computed properties, hashed (FNV-1a), to compare pages cheaply.
h.digest = () => {
  const out = {}
  for (const [key, el] of els) {
    const cs = getComputedStyle(el)
    let x = 0x811c9dc5
    for (let j = 0; j < cs.length; j++) {
      const t = cs[j] + ":" + cs.getPropertyValue(cs[j]) + ";"
      for (let c = 0; c < t.length; c++) x = Math.imul(x ^ t.charCodeAt(c), 16777619) >>> 0
    }
    out[key] = x.toString(16)
  }
  return out
}
h.all = () => styles(document, els)
h.props = (keys) => styles(document, new Map(keys.filter((k) => els.has(k)).map((k) => [k, els.get(k)])))
let snap = null
h.snap = () => { snap = styles(document, els); return Object.keys(snap).length }
h.diff = () => {
  const now = styles(document, els), out = []
  for (const k in now) for (const p in now[k]) if (now[k][p] !== snap[k][p]) out.push([k, p, snap[k][p], now[k][p]])
  return out
}
// A fresh load of the same sources, in a frame the size of the window, against this page.
h.check = () => new Promise((resolve, reject) => {
  const f = document.createElement("iframe")
  f.style.cssText = "position:fixed;left:0;top:0;width:100vw;height:100vh;border:0;opacity:0;pointer-events:none"
  f.src = "/?fresh=1"
  // a module that failed to load never runs: the frame's time is limited, not waited out
  const limit = (p, what) => Promise.race([p, new Promise((_, j) => setTimeout(() => j(new Error(what)), 15000))])
  f.onload = async () => {
    try {
      const w = f.contentWindow
      await limit((async () => { while (!w.__h) await new Promise((r) => setTimeout(r, 10)) })(), "the fresh load never ran its module")
      await limit(w.__h.ready, "the fresh load never drew")
      const fels = new Map([...w.document.querySelectorAll("[data-key]")].map((e) => [e.getAttribute("data-key"), e]))
      const mine = styles(document, els), theirs = styles(w.document, fels)
      let pairs = 0
      const sample = []
      const missing = [...els.keys()].filter((k) => !fels.has(k)).concat([...fels.keys()].filter((k) => !els.has(k)))
      for (const k in mine) {
        if (!theirs[k]) continue
        for (const p in theirs[k]) if (mine[k][p] !== theirs[k][p]) { pairs++; if (sample.length < 12) sample.push([k, p, mine[k][p], theirs[k][p]]) }
      }
      f.remove()
      resolve({ pairs, sample, missing, elements: els.size })
    } catch (e) { f.remove(); reject(e) }
  }
  document.body.appendChild(f)
})
`,
)
linkPackages(app)

// The plugin, from this checkout's source (bundled; patched for the control).
const harnessDir = path.join(out, "harness")
fs.mkdirSync(harnessDir)
fs.symlinkSync(path.resolve(a["node-modules"]), path.join(harnessDir, "node_modules"))
const pluginDir = path.join(REPO, "packages", "vite-plugin", "src")
const pluginSrc = new Map()
for (const f of fs.readdirSync(pluginDir).sort()) {
  if (/(?<!\.test)\.ts$/.test(f)) pluginSrc.set(f, fs.readFileSync(path.join(pluginDir, f), "utf-8"))
}
if (a.control === "stale") {
  const whole = "const files = walkCcssFiles(project.srcDir)"
  const parts = pluginSrc.get("hot-update.ts").split(whole)
  if (parts.length !== 2) throw new Error("--control stale: the plugin's whole-tree rebuild isn't where it was")
  pluginSrc.set("hot-update.ts", parts.join("const files = [file]"))
} else if (a.control) {
  throw new Error(`--control ${a.control}: the only control is stale`)
}
for (const [f, text] of pluginSrc) fs.writeFileSync(path.join(harnessDir, f), text)
cp.execFileSync(a.esbuild, [
  path.join(harnessDir, "index.ts"),
  "--bundle",
  "--packages=external",
  "--format=esm",
  "--platform=node",
  "--log-level=error",
  `--outfile=${path.join(harnessDir, "plugin.mjs")}`,
])
const vitePkg = path.join(a["node-modules"], "vite")

// ── the server, in a process of its own ──────────────────────────────────────

/** @type {{k: string, t: number, t1?: number, f?: string, what?: string}[]} */
const marks = []
let inflight = 0
let lastActivity = now()
/** Requests are kept only while an edit is timed: the checks between edits load the page whole. */
let recording = false
const srv = cp.fork(
  fileURLToPath(import.meta.url),
  ["--serve", app, "--plugin-mjs", path.join(harnessDir, "plugin.mjs"), "--node-modules", a["node-modules"], "--ccss", a.ccss, "--vite-log", a["vite-log"], ...(a.daemon ? ["--daemon"] : [])],
  {
    stdio: ["ignore", "inherit", "inherit", "ipc"],
    execArgv: a["cpu-prof"] ? ["--cpu-prof", "--cpu-prof-dir", a["cpu-prof"], "--cpu-prof-interval", "100"] : [],
  },
)
let watchedReply = null
srv.on("message", (msg) => {
  if (msg.inflight != null) {
    inflight = msg.inflight
    lastActivity = msg.t
  }
  if (msg.m && (msg.m.k !== "request" || recording)) marks.push(msg.m)
  if (msg.watched != null && watchedReply) {
    watchedReply(msg)
    watchedReply = null
  }
})
const url = await new Promise((resolve, reject) => {
  srv.on("message", (m) => m.ready && resolve(m.ready))
  srv.on("exit", (c) => reject(new Error(`the dev server exited (${c})`)))
})
/** The files the server watches, and its memory. */
const watchedFiles = () =>
  new Promise((r) => {
    watchedReply = r
    srv.send("watched")
  })

// ── the server's and the compiler daemon's memory and cost at rest, from /proc ──

const CLK_TCK = Number(sh("getconf", ["CLK_TCK"]))
const statFields = (s) => s.slice(s.lastIndexOf(")") + 2).split(" ") // field n is [n - 3]
/** Every process under `pid`. */
function descendants(pid) {
  const parent = new Map()
  for (const d of fs.readdirSync("/proc")) {
    if (!/^\d+$/.test(d)) continue
    try {
      parent.set(Number(d), Number(statFields(fs.readFileSync(`/proc/${d}/stat`, "utf-8"))[1]))
    } catch {}
  }
  const under = new Set([pid])
  for (let grew = true; grew; ) {
    grew = false
    for (const [p, pp] of parent) if (under.has(pp) && !under.has(p)) (under.add(p), (grew = true))
  }
  under.delete(pid)
  return [...under]
}
/** The compiler's daemon under the server, if one runs. */
const daemonPid = () =>
  descendants(srv.pid).find((p) => {
    try {
      return fs.readFileSync(`/proc/${p}/cmdline`, "utf-8").split("\0").includes("--daemon")
    } catch {
      return false
    }
  }) ?? null
/** A process's resident memory (bytes), CPU time (ms, every thread's) and the times its threads were scheduled. */
function usage(pid) {
  if (pid == null) return null
  try {
    const rss = Number(/^VmRSS:\s+(\d+) kB/m.exec(fs.readFileSync(`/proc/${pid}/status`, "utf-8"))[1]) * 1024
    const f = statFields(fs.readFileSync(`/proc/${pid}/stat`, "utf-8"))
    const cpu_ms = ((Number(f[11]) + Number(f[12])) * 1000) / CLK_TCK
    let runs = 0
    for (const t of fs.readdirSync(`/proc/${pid}/task`)) {
      try {
        runs += Number(fs.readFileSync(`/proc/${pid}/task/${t}/schedstat`, "utf-8").split(" ")[2])
      } catch {}
    }
    return { pid, rss, cpu_ms, runs }
  } catch {
    return null
  }
}

// ── the browser, over the DevTools protocol ──────────────────────────────────

const profile = path.join(out, "chrome-profile")
const chrome = cp.spawn(
  a.chrome,
  [
    "--headless=new",
    "--no-sandbox",
    "--disable-gpu",
    "--no-first-run",
    "--force-prefers-reduced-motion",
    "--disable-background-timer-throttling",
    "--disable-renderer-backgrounding",
    "--disable-backgrounding-occluded-windows",
    "--window-size=1200,900",
    `--user-data-dir=${profile}`,
    "--remote-debugging-port=0",
    url,
  ],
  { stdio: "ignore" },
)
const busy = []
const cleanup = async () => {
  for (const b of busy) b.kill("SIGKILL")
  chrome.kill("SIGKILL")
  srv.send("close")
  await new Promise((r) => (srv.exitCode != null ? r() : srv.on("exit", r)))
}
process.on("SIGINT", async () => {
  await cleanup()
  process.exit(130)
})
// however the run ends (a crash too), no browser is left to reconnect to the next run's server
process.on("exit", () => {
  for (const b of busy) b.kill("SIGKILL")
  chrome.kill("SIGKILL")
  srv.kill("SIGKILL")
})

let port
for (let i = 0; i < 200 && !port; i++) {
  await sleep(50)
  try {
    port = fs.readFileSync(path.join(profile, "DevToolsActivePort"), "utf-8").split("\n")[0]
  } catch {}
}
let target
for (let i = 0; i < 100 && !target; i++) {
  const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()
  target = list.find((t) => t.type === "page" && t.url.startsWith(url))
  if (!target) await sleep(50)
}
/** The page's console errors and uncaught exceptions, by time. */
const consoleLog = []
/** The host's network errors Chrome logged (HOST_NET), by time. */
const hostNet = []
const onHostNet = hostNetWatch(hostNet)
const fail = failer()
cdp = (
  await connect(target.webSocketDebuggerUrl, (m) => {
    onHostNet(m)
    fail.onEvent(m)
    if (m.method === "Runtime.consoleAPICalled" && ["error", "warning"].includes(m.params.type)) {
      consoleLog.push({ t: now(), type: m.params.type, text: m.params.args.map((x) => x.value ?? x.description ?? "").join(" ").slice(0, 500) })
    } else if (m.method === "Runtime.exceptionThrown") {
      const d = m.params.exceptionDetails
      consoleLog.push({ t: now(), type: "exception", text: (d.exception?.description ?? d.text ?? "").slice(0, 500) })
    }
  })
).send
fail.bind(cdp)

// ── the reference: a cold start of the same sources ─────────────────────────

const refDir = path.join(out, "ref")
fs.cpSync(app, refDir, { recursive: true, filter: (p) => !p.startsWith(path.join(app, "node_modules")) })
linkPackages(refDir)
/** By the state of the edited files: each element's digest and computed properties. */
const refs = new Map()
// In a child process, so that its server, its page's styles and its garbage stay out of the
// process whose plugin is timed.
// `edited`: a kind whose next edit isn't written yet, taken in the state that edit leads to: its
// file's copy is the edit's text, written after every copy, since kinds can share a file (3 and 3b).
async function reference(kinds, edited = null) {
  const key = kinds
    .map((k) => {
      const cur = k === edited ? 1 - k.cur : k.cur
      // a fresh kind's second state is another each time
      return k.fresh && cur === 1 ? `(1.${k === edited ? k.n + 1 : k.n})` : cur
    })
    .join("")
  if (refs.has(key)) return refs.get(key)
  const copy = (k) => path.join(refDir, path.relative(app, k.path))
  for (const k of kinds) fs.copyFileSync(k.path, copy(k))
  if (edited) fs.writeFileSync(copy(edited), nextText(edited, fs.readFileSync(edited.path, "utf-8")))
  fs.rmSync(path.join(refDir, "node_modules", ".cache"), { recursive: true, force: true })
  fs.rmSync(path.join(refDir, "node_modules", ".vite"), { recursive: true, force: true })
  const file = path.join(out, `ref-${key}`)
  const args = [
    fileURLToPath(import.meta.url),
    ...["--reference", refDir, "--cdp-port", String(port), "--ref-out", file],
    ...["--plugin-mjs", path.join(harnessDir, "plugin.mjs"), "--node-modules", a["node-modules"], "--ccss", a.ccss],
    ...(a.daemon ? ["--daemon"] : []),
  ]
  if (a["self-test"] === "offline" && refs.size === 0) args.push("--self-test", "offline")
  const err = []
  const code = await new Promise((resolve) => {
    const c = cp.spawn(process.execPath, args, { stdio: ["ignore", "ignore", "pipe"] })
    c.stderr.on("data", (d) => err.push(d))
    c.on("exit", resolve)
  })
  if (code !== 0) throw new Error(`the reference for ${key} failed: ${Buffer.concat(err).toString()}`)
  const styles = JSON.parse(fs.readFileSync(`${file}.json`, "utf-8"))
  const entry = {
    digest: JSON.parse(fs.readFileSync(`${file}.digest.json`, "utf-8")),
    file: `${file}.json`,
    redone: JSON.parse(fs.readFileSync(`${file}.redone.json`, "utf-8")),
    // each kind's watched value: what a timed edit into this state waits for
    watched: Object.fromEntries(kinds.filter((k) => k.watch).map((k) => [k.kind, styles[k.watch[0]]?.[k.watch[1]] ?? null])),
  }
  refs.set(key, entry)
  return entry
}
/** (element, property) pairs where the page draws other than the cold start of its sources. */
async function againstReference(kinds) {
  const ref = await reference(kinds)
  const mine = await evaluate("window.__h.digest()")
  const missing = Object.keys(mine).filter((k) => !(k in ref.digest)).concat(Object.keys(ref.digest).filter((k) => !(k in mine)))
  const differ = Object.keys(mine).filter((k) => k in ref.digest && mine[k] !== ref.digest[k])
  let pairs = 0
  const sample = []
  if (differ.length) {
    const props = await evaluate(`window.__h.props(${JSON.stringify(differ)})`)
    const styles = JSON.parse(fs.readFileSync(ref.file, "utf-8"))
    for (const k of differ) {
      for (const p in styles[k]) {
        if (props[k][p] !== styles[k][p]) {
          pairs++
          if (sample.length < 12) sample.push([k, p, props[k][p], styles[k][p]])
        }
      }
    }
  }
  return { pairs, missing, sample }
}
/** Waits for the server to have nothing in flight and nothing new for `quiet` ms. */
async function settle(quiet = 250) {
  const t0 = now()
  while (inflight > 0 || now() - lastActivity < quiet) {
    if (now() - t0 > 30_000) throw new Error("the server never went quiet")
    await sleep(10)
  }
}

await cdp("Emulation.setDeviceMetricsOverride", VIEWPORT)
await cdp("Runtime.enable")
await cdp("Log.enable")
/** What the host's network spoiled and was redone: loads, edits, fresh loads. */
const redone = { loads: [], edits: [], checks: [] }
/** A load of the page (by the harness or an edit) ready, redone while the host's network spoils it. */
async function ready(notId, limit = 60_000) {
  for (let attempt = 0; ; attempt++) {
    const t0 = now()
    const r = await pageReady(notId, limit).then(
      (x) => x,
      (e) => e,
    )
    const spoiled = sinceT(hostNet, t0)
    if (!(r instanceof Error) && !spoiled.length) return r
    if (!spoiled.length || attempt === 3) throw r instanceof Error ? r : new Error(`the host's network changed on every load: ${JSON.stringify(spoiled[0])}`)
    redone.loads.push({ t: t0, t1: now(), errors: spoiled.length, first: spoiled[0] })
    await cdp("Page.reload", { ignoreCache: false })
    notId = r instanceof Error ? notId : r.id
  }
}
let page = await ready()
await settle(500)
const watchedAtStart = await watchedFiles()
const usageAtStart = { server: usage(srv.pid), daemon: usage(daemonPid()) }

// ── the edits ────────────────────────────────────────────────────────────────

const only = a.kinds ? new Set(a.kinds.split(",")) : null
if (only) for (const name of only) if (!spec.kinds.some((k) => k.kind === name)) throw new Error(`--kinds: no kind ${name} in ${a.edits}`)
const kinds = spec.kinds.filter((k) => (only ? only.has(k.kind) : !k.tailwind || a.tailwind)).map((k) => {
  if (k.tailwind && !a.tailwind) throw new Error(`--kinds ${k.kind}: it needs --tailwind`)
  const file = k.file === "floor.css" ? path.join(app, "floor.css") : path.join(app, "src", k.file)
  const text = fs.readFileSync(file, "utf-8")
  if (!k.reload && text.split(k.values[0]).length !== 2) throw new Error(`${k.kind}: ${JSON.stringify(k.values[0])} isn't in ${k.file} once`)
  return { ...k, path: file, cur: 0, n: 0, samples: [] }
})
// --self-test torn: the pause between truncating the file and writing it, longer than the 50 ms
// within which Vite's watcher drops a file's next change event, so the write's own event arrives
const TORN_MS = 80
/** The kind's file's text after its next edit, from its `text` now. */
function nextText(k, text) {
  const next = 1 - k.cur
  if (k.reload && next === 0 && !text.endsWith(k.values[1])) throw new Error(`${k.kind}: the class it added is gone`)
  return k.reload
    ? next === 1
      ? text + k.values[1]
      : text.slice(0, text.length - k.values[1].length)
    : text.replace(valueOf(k, k.cur, k.n), () => valueOf(k, next, k.n + next))
}
/** The kind's text in state `state`, the `n`th time it's in its second. */
function valueOf(k, state, n) {
  return k.fresh ? k.values[state].replaceAll("{n}", String(n)) : k.values[state]
}
/** Writes the kind's other text in place (as an editor saving in place does); `gap` ms between
 *  the truncation and the text is a writer descheduled mid-write (--self-test torn). Returns when
 *  the write returned, the edit's time's start; `k.save` is how long the write took (on an ARM
 *  board's SD card, a truncated file's close can wait on the card while the server builds). */
function write(k, gap = 0) {
  const updated = nextText(k, fs.readFileSync(k.path, "utf-8"))
  k.cur = 1 - k.cur
  k.n += k.cur
  const start = now()
  if (gap) {
    const fd = fs.openSync(k.path, "w")
    Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, gap)
    fs.writeSync(fd, updated)
    fs.closeSync(fd)
  } else fs.writeFileSync(k.path, updated)
  const end = now()
  k.save = end - start
  return end
}

/** Every source file's hash: theme sync rewrites sources too, and an edit undone should undo it. */
const sourceHashes = () => {
  const out = {}
  const walk = (d) => {
    for (const e of fs.readdirSync(d, { withFileTypes: true })) {
      const full = path.join(d, e.name)
      if (e.isDirectory()) walk(full)
      else out[path.relative(path.join(app, "src"), full)] = sha256(full)
    }
  }
  walk(path.join(app, "src"))
  return out
}
const sourcesAtStart = sourceHashes()
fs.cpSync(path.join(app, "src"), path.join(out, "src-start"), { recursive: true })

// Each edit's watched element draws a change (checked once, before any is timed).
for (const k of kinds) {
  if (k.reload) continue
  let diff, hit
  for (let attempt = 0; ; attempt++) {
    const t0 = now()
    await evaluate("window.__h.snap()")
    write(k)
    await sleep(100)
    await settle()
    await sleep(300)
    diff = await evaluate("window.__h.diff()")
    write(k)
    await sleep(100)
    await settle()
    hit = diff.find(([key, prop]) => key === k.watch[0] && prop === k.watch[1])
    const spoiled = sinceT(hostNet, t0)
    if (!spoiled.length || attempt === 3) break
    redone.loads.push({ t: t0, t1: now(), probe: k.kind, errors: spoiled.length, first: spoiled[0] })
    await cdp("Page.reload", { ignoreCache: false })
    page = await ready(page.id)
  }
  k.probe = { changed: diff.length, elements: [...new Set(diff.map((d) => d[0]))].length, sample: diff.slice(0, 8) }
  // the watched value in each of the kind's two states, as the probe saw them, every other kind
  // at its first text (a timed edit waits for its reference's value instead)
  k.expect = hit ? [hit[2], hit[3]] : null
  if (!hit && a.control !== "stale") {
    await cleanup()
    console.error(`hmr-check: ${k.kind}: the edit doesn't change ${k.watch.join(" ")} (it changes ${diff.length} pairs: ${JSON.stringify(diff.slice(0, 6))})`)
    process.exit(2)
  }
}
page = await ready()
await settle(500)

if (a.busy) {
  for (let i = 0; i < os.cpus().length; i++) busy.push(cp.spawn("sh", ["-c", "while :; do :; done"], { stdio: "ignore" }))
  await sleep(500)
}

/** Splits one edit's time by the marks between its write and its paint. */
function stages(k, t0, paint, from) {
  const ms = marks.slice(from)
  const isFile = (f) => f && path.resolve(f) === k.path
  const watch = ms.find((m) => m.k === "watch" && isFile(m.f))?.t
  const hot = ms.find((m) => m.k === "hot" && isFile(m.f))?.t
  const done = ms.find((m) => m.k === "hot-done" && isFile(m.f))?.t
  // another file's update (a theme file theme sync rewrote) isn't this edit's
  const own = (m) => m.for == null || isFile(m.for)
  const send = ms.find((m) => m.k === "send" && m.t >= (hot ?? t0) && m.what !== "connected" && m.what !== "ping" && own(m))
  if (watch == null || hot == null || done == null || send == null) return { incomplete: true }
  const until = Math.min(send.t, done)
  const clip = (m) => Math.max(0, Math.min(m.t1 ?? m.t, until) - Math.max(m.t, hot))
  const spawns = ms.filter((m) => m.k === "spawn" && m.t1 != null && own(m))
  const themeSync = spawns.filter((m) => m.what === "--theme-sync").reduce((s, m) => s + clip(m), 0)
  // `--out-dir`: a file compiled alone
  const compile = spawns.filter((m) => ["--build", "--batch", "--daemon", "--out-dir"].includes(m.what)).reduce((s, m) => s + clip(m), 0)
  // the union of the requests answered between the send and the paint
  const reqs = ms
    .filter((m) => m.k === "request" && m.t1 != null && m.t1 > send.t && m.t < paint && !m.url.startsWith("/__h"))
    .map((m) => [Math.max(m.t, send.t), Math.min(m.t1, paint)])
    .sort((x, y) => x[0] - y[0])
  let serve = 0
  let end = -Infinity
  for (const [s, e] of reqs) {
    if (e <= end) continue
    serve += e - Math.max(s, end)
    end = e
  }
  return {
    watcher: watch - t0,
    "theme sync": themeSync,
    compile,
    plugin: until - hot - themeSync - compile,
    Vite: hot - watch + Math.max(0, send.t - done),
    serve,
    browser: paint - send.t - serve,
    sent: send.what,
    requests: reqs.length,
  }
}

/**
 * After an edit, once the server is quiet: each hot update it ran (the edited file's, and those
 * its writes set off, as theme sync's rewrites of the theme files), with the compiler runs each
 * made, from the write; and when the server was done (its last mark).
 */
function chain(k, t0, from) {
  const ms = marks.slice(from)
  const hots = ms.filter((m) => m.k === "hot")
  return {
    hots: hots.map((h, i) => {
      const next = hots.slice(i + 1).find((x) => x.f === h.f)?.t ?? Infinity
      const done = ms.find((m) => m.k === "hot-done" && m.f === h.f && m.t >= h.t)
      const runs = ms.filter((m) => m.k === "spawn" && m.t1 != null && m.for === h.f && m.t >= h.t && m.t < next)
      return {
        file: path.relative(path.join(app, "src"), h.f),
        edited: path.resolve(h.f) === k.path,
        hot: h.t - t0,
        done: done ? done.t - t0 : null,
        builds: runs.filter((m) => m.what !== "--theme-sync").map((m) => m.t1 - m.t),
        syncs: runs.filter((m) => m.what === "--theme-sync").map((m) => m.t1 - m.t),
      }
    }),
    quiet: Math.max(...ms.filter((m) => m.k !== "request").map((m) => m.t1 ?? m.t)) - t0,
    // every compiler run the edit set off, its own and its writes' (a daemon request counts one):
    // from its first hot update on, both times the server's (t0 is the harness's clock)
    processes: ms.filter((m) => m.k === "spawn" && m.t >= (hots[0]?.t ?? t0)).length,
  }
}

let unexpectedReloads = 0
const accuracy = []
/** The first timed edit of the first kind that isn't a reload: --self-test expect plants its value. */
const plantedKind = kinds.find((k) => !k.reload)
for (let i = 0; i < N; i++) {
  for (const k of kinds) {
    for (let attempt = 0; ; attempt++) {
      // The value the edit leads to, from a cold start of the sources after it, built while the
      // server is quiet, before the edit's time starts (and kept for the accuracy check after
      // it). Worked out for each attempt: a redone edit is the kind's next write, from the state
      // the spoiled one left.
      const leadsTo = k.reload ? null : (await reference(kinds, k)).watched[k.kind]
      if (!k.reload && leadsTo == null) {
        await cleanup()
        console.error(`hmr-check: the reference for edit ${i} of kind ${k.kind} draws no ${k.watch.join(" ")}`)
        process.exit(2)
      }
      const from = marks.length
      const tEdit = now()
      recording = true
      if (k.reload) {
        const t0 = write(k)
        const next = await pageReady(page.id, TIMEOUT).catch((e) => ({ failed: String(e.message) }))
        if (next.failed) {
          // recorded with what the server did and the page said, then the page is reloaded by hand
          k.samples.push({
            timeout: true,
            state: k.cur,
            why: next.failed,
            marks: marks.slice(from).map((m) => ({ k: m.k, what: m.what, url: m.url, ms: m.t - t0 })),
            console: consoleLog.filter((c) => c.t >= t0).map((c) => ({ ...c, t: c.t - t0 })),
          })
          await cdp("Page.reload", { ignoreCache: false })
          page = await ready(page.id)
        } else {
          // the reloaded page's first frame after it drew and applied its theme
          k.samples.push({ ms: next.readyAt - t0, split: [t0, next.readyAt, from], state: k.cur, save: k.save })
          page = next
        }
      } else {
        const planted = a["self-test"] === "expect" && i === 0 && k === plantedKind && attempt === 0
        const want = planted ? "a value planted by --self-test expect" : leadsTo
        const before = await evaluate(`window.__h.arm(${JSON.stringify(k.watch[0])}, ${JSON.stringify(k.watch[1])}, ${JSON.stringify(want)})`)
        if (before === want) {
          await cleanup()
          console.error(`hmr-check: edit ${i} of kind ${k.kind} changes nothing drawn in this state: ${k.watch.join(" ")} is ${want} before it and after it`)
          process.exit(2)
        }
        if (a["self-test"] === "offline" && i === 0 && k === kinds[0] && attempt === 0) await fail.arm()
        const torn = a["self-test"] === "torn" && i === 0 && k === kinds[0] && attempt === 0
        const t0 = write(k, torn ? TORN_MS : 0)
        // The page can go away while the edit is timed (on an ARM board, the server sent full-reload
        // mid-edit): recorded, then redone if the host's network spoiled the edit, else counted
        // below as a reload no edit asked for.
        const r = await evaluate("window.__h.painted()").catch((e) => {
          if (/navigated or closed/.test(e.message)) return { navigated: true }
          throw e
        })
        // values painted on the way that the edit didn't set, from its write's return
        const wrong = (r.wrong ?? []).map((w) => ({ value: w.value, ms: w.t - t0 }))
        if (r.navigated) k.samples.push({ timeout: true, navigated: true, state: k.cur, before, chainFrom: [t0, from] })
        else if (r.timeout) k.samples.push({ timeout: true, state: k.cur, before, want, last: r.value, wrong, torn, planted, chainFrom: [t0, from] })
        else
          k.samples.push({
            ms: r.t - t0,
            split: [t0, r.t, from],
            page: r.marks.map((m) => ({ k: m.k, ms: m.t - t0 })),
            before,
            after: r.value,
            want,
            wrong,
            torn,
            state: k.cur,
            save: k.save,
            calls: marks.slice(from).filter((m) => m.k === "spawn").map((m) => [m.what, m.call]),
          })
      }
      await fail.disarm()
      await settle()
      recording = false
      // split once the server is quiet: a mark comes over IPC, the daemon's at its answer's DONE
      const last = k.samples.at(-1)
      if (last?.split) {
        last.stages = stages(k, ...last.split)
        last.chain = chain(k, last.split[0], last.split[2])
        delete last.split
      } else if (last?.chainFrom) {
        last.chain = chain(k, ...last.chainFrom)
        delete last.chainFrom
      }
      const spoiled = sinceT(hostNet, tEdit)
      const id = await evaluate("window.__h.id").catch(() => null)
      if (spoiled.length && attempt < 3) {
        // the page may hold a module that failed: loaded again, and the edit redone
        const bad = k.samples.pop()
        redone.edits.push({ kind: k.kind, edit: i, t: tEdit, t1: now(), errors: spoiled.length, first: spoiled[0], sample: bad })
        if (id === page.id) await cdp("Page.reload", { ignoreCache: false })
        page = await ready(page.id)
        await settle(250)
        continue
      }
      if (id !== page.id) {
        unexpectedReloads++
        page = await ready(page.id)
      }
      let c
      for (let tries = 0; ; tries++) {
        const t0 = now()
        if (a["self-test"] === "offline" && i === 0 && k === kinds[0] && tries === 0) await fail.arm()
        c = await evaluate("window.__h.check()").then(
          (x) => x,
          (e) => e,
        )
        await fail.disarm()
        const spoiledCheck = sinceT(hostNet, t0)
        if (!(c instanceof Error) && !spoiledCheck.length) break
        if (!spoiledCheck.length || tries === 3) throw c instanceof Error ? c : new Error(`the host's network changed on every fresh load: ${JSON.stringify(spoiledCheck[0])}`)
        redone.checks.push({ kind: k.kind, edit: i, t: t0, t1: now(), errors: spoiledCheck.length, first: spoiledCheck[0] })
        await settle(100)
      }
      await settle(100)
      const cold = await againstReference(kinds)
      accuracy.push({
        kind: k.kind,
        edit: i,
        states: kinds.map((x) => x.cur).join(""),
        pairs: cold.pairs,
        missing: cold.missing.length,
        sample: cold.sample,
        delivery: { pairs: c.pairs, missing: c.missing.length, sample: c.sample },
      })
      k.samples.at(-1).accuracy = cold.pairs
      await settle(100)
      break
    }
  }
}
const watchedAtEnd = await watchedFiles()
const usageAtEnd = { server: usage(srv.pid), daemon: usage(daemonPid()) }
// at rest: --rest quiet seconds after the last edit, the page open
let atRest = null
if (Number(a.rest) > 0) {
  const pids = { server: srv.pid, daemon: daemonPid() }
  const u0 = { server: usage(pids.server), daemon: usage(pids.daemon) }
  await sleep(Number(a.rest) * 1000)
  const u1 = { server: usage(pids.server), daemon: usage(pids.daemon) }
  const d = (x0, x1) => (x0 && x1 ? { pid: x0.pid, cpu_ms: x1.cpu_ms - x0.cpu_ms, runs: x1.runs - x0.runs } : null)
  atRest = { seconds: Number(a.rest), server: d(u0.server, u1.server), daemon: d(u0.daemon, u1.daemon) }
}
// each kind back at its first text: every source should be as it was before the first edit
const sourcesAtEnd = kinds.every((k) => k.cur === 0) ? sourceHashes() : null
const sourcesChanged = sourcesAtEnd
  ? [...new Set([...Object.keys(sourcesAtStart), ...Object.keys(sourcesAtEnd)])].filter((f) => sourcesAtStart[f] !== sourcesAtEnd[f])
  : null
const sourcesDiff = (sourcesChanged ?? []).map((f) => ({
  file: f,
  diff: cp.spawnSync("diff", ["-u", path.join(out, "src-start", f), path.join(app, "src", f)], { encoding: "utf-8" }).stdout,
}))
await cleanup()

// ── what the server wrote, against a fresh --build of the same sources ───────

/** The plugin's dev outputs and theme manifest, file for file, against `ccss --build --dev` of the final sources. */
function outputsAgainstBuild() {
  const served = path.join(app, "node_modules", ".cache", "vite-plugin-ccss", "dev")
  const fresh = path.join(out, "fresh-build")
  const srcDir = path.join(app, "src")
  if (!fs.existsSync(served)) return { error: `nothing at ${served}` }
  fs.rmSync(fresh, { recursive: true, force: true })
  const jobs = fs
    .readdirSync(srcDir, { recursive: true })
    .filter((f) => f.endsWith(".ccss"))
    .map((f) => path.join(srcDir, f))
    .sort()
    .map((f) => {
      const dir = path.resolve(fresh, path.relative(app, path.dirname(f)))
      fs.mkdirSync(dir, { recursive: true })
      return `${f}\t${dir}`
    })
  const r = cp.spawnSync(a.ccss, ["--build", "--dev", "--src-dir", srcDir, "--manifest-out", fresh], { input: jobs.join("\n") + "\n", encoding: "utf-8" })
  // Each job's answer; its warnings (`WARN` lines, written before it) aren't answers.
  const answers = r.stdout.split("\n").filter((l) => l && !l.startsWith("WARN\t"))
  if (r.status !== 0 || !answers.every((l) => /^(OK|SKIP)\t/.test(l))) return { error: `the fresh build: exit ${r.status}, ${answers.find((l) => !/^(OK|SKIP)\t/.test(l)) ?? r.stderr.slice(0, 300)}` }
  const files = (root) => fs.readdirSync(root, { recursive: true }).filter((f) => fs.statSync(path.join(root, f)).isFile())
  const masked = (root, f) => crypto.createHash("sha256").update(fs.readFileSync(path.join(root, f), "utf-8").replaceAll(root, "<out>")).digest("hex")
  const built = files(fresh)
  // the plugin's own files there: its manifest, the theme types it writes
  const own = new Set(["manifest.json", "ccss-themes.d.ts"])
  const servedFiles = new Set(files(served))
  const missing = built.filter((f) => !servedFiles.has(f))
  const differ = built.filter((f) => servedFiles.has(f) && masked(fresh, f) !== masked(served, f))
  const extra = [...servedFiles].filter((f) => !own.has(f) && !built.includes(f))
  return { files: built.length, missing, differ, extra }
}
const outputs = outputsAgainstBuild()

// ── report ───────────────────────────────────────────────────────────────────

const q = (xs, p) => {
  if (!xs.length) return NaN
  const s = [...xs].sort((x, y) => x - y)
  return s[Math.min(s.length - 1, Math.ceil(p * s.length) - 1)]
}
const meta = {
  date: new Date().toISOString(),
  machine: os.hostname(),
  kernel: os.release(),
  cpu: os.cpus()[0]?.model,
  cores: os.cpus().length,
  load: os.loadavg()[0],
  node: process.version,
  chrome: sh(a.chrome, ["--version"]),
  vite: JSON.parse(fs.readFileSync(path.join(vitePkg, "package.json"))).version,
  ccss: path.resolve(a.ccss),
  ccss_sha256: sha256(a.ccss),
  plugin_sha256: crypto.createHash("sha256").update(JSON.stringify([...pluginSrc])).digest("hex"),
  commit: (() => {
    try {
      return sh("git", ["-C", HERE, "describe", "--always", "--dirty"])
    } catch {
      return ""
    }
  })(),
  src: path.resolve(a.src),
  files: ccssFiles.length,
  edits_per_kind: N,
  cores_busy: a.busy,
  daemon: a.daemon,
  control: a.control ?? null,
  watched_files: [watchedAtStart.watched, watchedAtEnd.watched],
  server_rss: [watchedAtStart.rss, watchedAtEnd.rss],
  usage: { start: usageAtStart, end: usageAtEnd },
  at_rest: atRest,
  outputs_against_build: outputs,
}
const STAGES = ["watcher", "theme sync", "compile", "plugin", "Vite", "serve", "browser"]
/** The hot updates an edit's writes set off (other files'), over a kind's edits; null if none. */
function followups(samples) {
  const cs = samples.map((s) => s.chain).filter(Boolean)
  const other = cs.map((c) => c.hots.filter((h) => !h.edited))
  if (!other.some((o) => o.length)) return null
  const builds = other.flat().flatMap((h) => h.builds)
  const ownBuilds = cs.flatMap((c) => c.hots.filter((h) => h.edited).flatMap((h) => h.builds))
  return {
    per_edit: q(other.map((o) => o.length), 0.5),
    per_edit_max: Math.max(...other.map((o) => o.length)),
    files: [...new Set(other.flat().map((h) => h.file))],
    builds_per_edit: q(other.map((o) => o.reduce((n, h) => n + h.builds.length, 0)), 0.5),
    build_median: q(builds, 0.5),
    build_p90: q(builds, 0.9),
    own_build_median: q(ownBuilds, 0.5),
    started_median: q(other.flat().map((h) => h.hot), 0.5),
    quiet_median: q(cs.map((c) => c.quiet), 0.5),
    quiet_p90: q(cs.map((c) => c.quiet), 0.9),
  }
}
/** The compiler runs an edit set off: median, least and most, over the edits. */
function processes(samples) {
  const n = samples.map((s) => s.chain?.processes).filter((x) => x != null)
  return n.length ? { median: q(n, 0.5), min: Math.min(...n), max: Math.max(...n) } : null
}
const summary = kinds.map((k) => {
  const ok = k.samples.filter((s) => !s.timeout && (!k.fresh || s.state === 1))
  const ms = ok.map((s) => s.ms)
  const st = {}
  for (const name of STAGES) st[name] = q(ok.filter((s) => s.stages && !s.stages.incomplete).map((s) => s.stages[name]), 0.5)
  const saves = ok.map((s) => s.save).filter((x) => x != null)
  return {
    kind: k.kind,
    what: k.what,
    reload: !!k.reload,
    apart: !!k.apart,
    floor: !!k.floor,
    edits: k.samples.length,
    timeouts: k.samples.filter((s) => s.timeout).length,
    median: q(ms, 0.5),
    p90: q(ms, 0.9),
    max: Math.max(...ms),
    stage_medians: st,
    // the edit's write, start to return; and the edits whose server had the change (Vite's
    // watcher event) before their write returned, the time's start: each such time leaves out
    // the part of the server's work that ran during the write
    save: { median: q(saves, 0.5), max: saves.length ? Math.max(...saves) : null },
    before_save_returned: ok.filter((s) => s.stages && !s.stages.incomplete && s.stages.watcher < 0).length,
    probe: k.probe,
    expect: k.expect,
    followups: followups(ok),
    processes: processes(ok),
  }
})
// Edits whose page painted the watched property at a value the edit didn't set before its own
// (or never reached its own): each such frame would have been timed as the paint by the first
// change, and accuracy sees it only if it stays.
const paintedWrong = kinds.flatMap((k) =>
  k.samples.map((s, i) => ({ kind: k.kind, edit: i, s })).filter(({ s }) => s.wrong?.length),
)
const pairs = accuracy.reduce((s, x) => s + x.pairs + x.missing, 0)
const editsWithPairs = accuracy.filter((x) => x.pairs + x.missing > 0)
const delivery = accuracy.reduce((s, x) => s + x.delivery.pairs + x.delivery.missing, 0)
// Each hot update the plugin ran, the branch it took and why: whether it ran a theme sync (the
// guard let it) or not, what it read of the theme manifest and whether its file was a source
// there, the outputs it read empty, whether it sent ccss:theme-update, and the modules it returned.
const rel = (f) => (f ? path.relative(path.join(app, "src"), f) : f)
const themeSources = new Set(marks.filter((m) => (m.k === "read-manifest" || m.k === "hot") && m.theme).map((m) => m.for ?? m.f))
const branches = marks
  .filter((m) => m.k === "hot")
  .map((h) => {
    const ret = marks.find((m) => m.k === "returned" && m.f === h.f && m.t >= h.t)
    const end = ret ? ret.t : Infinity
    const under = marks.filter((m) => m.for === h.f && m.t >= h.t && m.t <= end)
    const manifest = under.filter((m) => m.k === "read-manifest").map((m) => ({ at: m.t - h.t, len: m.len, refs: m.refs, theme: m.theme }))
    return {
      file: rel(h.f),
      at: h.t,
      returnedAt: ret?.t ?? null,
      // a theme file: a source of some manifest read in the run, whatever this update read
      theme: themeSources.has(h.f),
      sync: under.some((m) => m.k === "spawn" && m.what === "--theme-sync"),
      manifest,
      // the last read decides whether the plugin handles the file's CSS as a theme chunk
      themeFile: manifest.length ? manifest[manifest.length - 1].theme : null,
      emptyReads: under.filter((m) => m.k === "read-empty").map((m) => m.file),
      themeUpdate: under.some((m) => m.k === "send" && m.what === "ccss:theme-update"),
      returned: ret ? ret.ids : undefined,
    }
  })
const report = {
  meta,
  summary,
  accuracy,
  unexpectedReloads,
  sources_changed: sourcesChanged,
  sources_diff: sourcesDiff,
  host_network: { errors: hostNet, events: events(hostNet), redone, references_redone: [...refs].filter(([, r]) => r.redone.length).map(([key, r]) => ({ key, redone: r.redone })) },
  references: refs.size,
  console: consoleLog,
  samples: Object.fromEntries(kinds.map((k) => [k.kind, k.samples])),
  marks,
  branches,
}
fs.writeFileSync(path.join(out, "report.json"), JSON.stringify(report, null, 1))

const f = (x) => (Number.isFinite(x) ? x.toFixed(1) : "-")
console.log(
  `hmr-check ${meta.date} ${meta.machine} (${meta.cpu}, ${meta.cores} cores, ${meta.kernel}), harness at ${meta.commit},` +
    ` ccss ${meta.ccss_sha256.slice(0, 12)}, ${meta.chrome}, Vite ${meta.vite}, node ${meta.node}`,
)
console.log(
  `corpus ${meta.src}: ${meta.files} files; ${a.busy ? "every core busy" : "idle"}, daemon ${a.daemon ? "on" : "off"}` +
    `${a.control ? `, control: ${a.control}` : ""}; ${N} edits of each kind`,
)
const lines = []
for (const s of summary) {
  const st = STAGES.map((n) => `${n} ${f(s.stage_medians[n])}`).join(", ")
  const head = s.reload || s.apart ? "  apart" : s.floor ? "  floor" : "  line 5"
  // a reload edit, or one kept apart, isn't held to the time, but its reload or its change must come
  const free = s.reload || s.apart
  const pass = s.floor ? "" : free ? (s.timeouts ? " FAIL" : "") : s.p90 <= TARGET && s.timeouts === 0 ? " PASS" : " FAIL"
  if (!s.floor) lines.push(free ? s.timeouts === 0 : s.p90 <= TARGET && s.timeouts === 0)
  console.log(
    `${head}, ${s.kind} (${s.what}): p90 ${f(s.p90)} ms, median ${f(s.median)}, max ${f(s.max)}` +
      `${free || s.floor ? "" : ` (required p90 <= ${TARGET})`}${s.timeouts ? `, ${s.timeouts} of ${s.edits} never ${s.reload ? "reloaded" : "drew"}` : ""}${pass}`,
  )
  console.log(`      medians: ${st}`)
  console.log(
    `      the save (the edit's write, start to return): median ${f(s.save.median)} ms, max ${f(s.save.max)};` +
      ` edits the server had before their save returned (left out of their time): ${s.before_save_returned}`,
  )
  if (s.processes) console.log(`      compiler processes a save: median ${f(s.processes.median)} (min ${s.processes.min}, max ${s.processes.max})`)
  const fu = s.followups
  if (fu)
    console.log(
      `      set off by its writes: ${f(fu.per_edit)} other files' hot updates an edit (max ${fu.per_edit_max}; ${fu.files.join(", ")}),` +
        ` ${f(fu.builds_per_edit)} whole-tree builds, each median ${f(fu.build_median)} ms, p90 ${f(fu.build_p90)}, starting at median ${f(fu.started_median)} ms;` +
        ` the edit's own build median ${f(fu.own_build_median)}; the server done at median ${f(fu.quiet_median)} ms, p90 ${f(fu.quiet_p90)}`,
    )
}
lines.push(pairs === 0, unexpectedReloads === 0)
console.log(
  `  line 5, accuracy: (element, property) pairs unlike a cold start of the same sources, over ${accuracy.length} edits` +
    ` (${refs.size} states): ${pairs} (required 0) ${pairs === 0 ? "PASS" : "FAIL"}` +
    `${editsWithPairs.length ? `; on ${editsWithPairs.length} edits, of kinds ${[...new Set(editsWithPairs.map((x) => x.kind))].join(", ")}` : ""}`,
)
for (const x of editsWithPairs.slice(0, 6)) console.log(`      ${x.kind} #${x.edit}: ${x.pairs} pairs, e.g. ${JSON.stringify(x.sample.slice(0, 3))}`)
console.log(`      of which the page missed what the server had (unlike a fresh load from it): ${delivery}`)
lines.push(paintedWrong.length === 0)
console.log(
  `  line 5, edits that painted a value they don't set on the way to their own: ${paintedWrong.length} (required 0) ${paintedWrong.length === 0 ? "PASS" : "FAIL"}` +
    `${paintedWrong.length ? `; of kinds ${[...new Set(paintedWrong.map((x) => x.kind))].join(", ")}` : ""}`,
)
for (const { kind, edit, s } of paintedWrong.slice(0, 6))
  console.log(
    `      ${kind} #${edit}${s.torn ? " (torn by the self-test)" : ""}: ${s.before} -> ${s.wrong.map((w) => `${w.value} at ${f(w.ms)} ms`).join(" -> ")}` +
      ` -> ${s.timeout ? `never ${s.want} (last ${s.last})` : `${s.after} at ${f(s.ms)} ms`}`,
  )
if (a["self-test"] === "expect") {
  // the kind's line and the painted-on-the-way line fail by design here: this says whether the
  // edit that never drew is the planted one
  const ok = kinds.some((k) => k.samples.some((s) => s.planted && s.timeout))
  console.log(`  self-test expect: the edit whose value was planted wrong never drew: ${ok ? "PASS" : "FAIL"}`)
  lines.push(ok)
}
if (a["self-test"] === "torn") {
  // the line above fails by design here: this says whether it caught the torn edit
  const ok = paintedWrong.some((x) => x.s.torn)
  console.log(`  self-test torn: the edit written with ${TORN_MS} ms between its file's truncation and its text painted another value on the way: ${ok ? "PASS" : "FAIL"}`)
  lines.push(ok)
}
console.log(`  line 5, reloads no edit asked for: ${unexpectedReloads} (required 0) ${unexpectedReloads === 0 ? "PASS" : "FAIL"}`)
// Who sent each full-reload: the plugin (a send under its handleHotUpdate) or Vite, and for what;
// and the branch each hot update that returned just before it took (see `branches`).
for (const r of marks.filter((m) => m.k === "send" && m.what === "full-reload").slice(0, 6)) {
  const before = branches.filter((b) => b.returnedAt != null && b.returnedAt <= r.t && b.returnedAt >= r.t - 100)
  console.log(
    `      a full-reload the server sent: ${r.for ? `by the plugin, in ${rel(r.for)}'s hot update` : "by Vite, not under the plugin's hot update"};` +
      ` path ${r.path ?? "-"}, triggeredBy ${rel(r.triggeredBy) ?? "-"}; the hot updates that returned in the 100 ms before it:`,
  )
  for (const b of before) console.log(`        ${JSON.stringify({ ...b, returnedAt: undefined })}`)
}
{
  const th = branches.filter((b) => b.theme)
  const n = (f) => th.filter(f).length
  console.log(
    `      theme files' hot updates: ${th.length}; ran a sync of their own (the guard let them) ${n((b) => b.sync)};` +
      ` sent ccss:theme-update ${n((b) => b.themeUpdate)}; returned modules ${n((b) => b.returned?.length)};` +
      ` read the manifest empty or unparsed ${n((b) => b.manifest.some((x) => x.refs == null))};` +
      ` last read it without their file ${n((b) => b.themeFile === false)}; read other outputs empty ${n((b) => b.emptyReads.length > 0)}`,
  )
  for (const b of th.filter((b) => b.sync || b.returned?.length || b.themeFile === false || b.emptyReads.length || b.manifest.some((x) => x.refs == null)).slice(0, 8))
    console.log(`        ${JSON.stringify({ ...b, at: undefined, returnedAt: undefined })}`)
}
{
  const mb = (x) => (x ? `${(x.rss / 2 ** 20).toFixed(1)}` : "-")
  const { start, end } = meta.usage
  console.log(
    `  memory (RSS, MB), at the start and after the last edit: server ${mb(start.server)} -> ${mb(end.server)};` +
      ` daemon ${start.daemon || end.daemon ? `${mb(start.daemon)} -> ${mb(end.daemon)}${start.daemon && end.daemon && start.daemon.pid !== end.daemon.pid ? " (another process: it was started again)" : ""}` : "none"}`,
  )
  const r = (x) => (x ? `CPU ${x.cpu_ms.toFixed(0)} ms, scheduled ${x.runs} times` : "none")
  if (atRest) console.log(`  at rest, ${atRest.seconds} s after the last edit, the page open: server ${r(atRest.server)}; daemon ${r(atRest.daemon)}`)
  const ok = !outputs.error && outputs.missing.length === 0 && outputs.differ.length === 0
  lines.push(ok)
  console.log(
    outputs.error
      ? `  outputs against a fresh --build of the final sources: not compared (${outputs.error}) FAIL`
      : `  outputs against a fresh --build of the final sources, by sha256, folders masked: ${outputs.files} files, ${outputs.differ.length} differ,` +
          ` ${outputs.missing.length} missing (required 0) ${ok ? "PASS" : "FAIL"}${outputs.extra.length ? `; ${outputs.extra.length} more in the server's (none built fresh): ${outputs.extra.slice(0, 4).join(", ")}` : ""}`,
  )
  for (const f of [...outputs.differ ?? [], ...outputs.missing ?? []].slice(0, 6)) console.log(`      ${f}`)
}
console.log(
  sourcesChanged == null
    ? `  sources at the end: not compared (an odd number of edits leaves some kinds at their second text)`
    : `  sources at the end, every edit undone: ${sourcesChanged.length ? `${sourcesChanged.length} files unlike the start: ${sourcesChanged.join(", ")}` : "as at the start"}`,
)
for (const d of sourcesDiff.slice(0, 2)) {
  const hunk = d.diff.split("\n").filter((l) => /^[-+@]/.test(l) && !/^(---|\+\+\+) /.test(l)).slice(0, 8)
  console.log(`      ${d.file}: ${hunk.join(" | ")}`)
}
{
  const refsRedone = [...refs.values()].reduce((n, r) => n + r.redone.length, 0)
  console.log(
    `  host: requests Chrome failed for the host's network (net::ERR_NETWORK_CHANGED and the like) in the measured page: ${events(hostNet)} times; redone:` +
      ` ${redone.edits.length} edits (${[...new Set(redone.edits.map((x) => x.kind))].join(", ") || "none"}), ${redone.checks.length} fresh loads,` +
      ` ${redone.loads.length} page loads, ${refsRedone} references`,
  )
  if (a["self-test"] === "offline") {
    const ok = redone.edits.length >= 1 && redone.checks.length >= 1 && refsRedone >= 1
    console.log(`  self-test offline: an edit, a fresh load and a reference redone: ${ok ? "PASS" : "FAIL"}`)
    lines.push(ok)
  }
}
// an error logged while a load or an edit the host's network spoiled was redone is the host's
const spans = [...redone.edits, ...redone.checks, ...redone.loads]
const byHost = (c) => spans.some((x) => c.t >= x.t && c.t <= x.t1 + 1000)
const errors = consoleLog.filter((c) => c.type !== "warning" && !byHost(c))
const hostErrors = consoleLog.filter((c) => c.type !== "warning" && byHost(c))
if (errors.length) console.log(`  the page's console: ${errors.length} errors, e.g. ${JSON.stringify(errors.slice(0, 3).map((c) => c.text))}`)
if (hostErrors.length) console.log(`      and ${hostErrors.length} while what the host's network spoiled was redone, e.g. ${JSON.stringify(hostErrors[0].text.slice(0, 160))}`)
console.log(`  raw results: ${path.join(out, "report.json")}`)
process.exit(lines.every(Boolean) ? 0 : 1)
