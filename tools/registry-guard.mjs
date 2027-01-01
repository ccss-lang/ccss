// A registry for an install to use in place of its own: forwards each GET to the real one, except
// a GET for a ccss package, by its name (`@ccss-lang/compiler`, `@ccss-lang/compiler-<platform>`,
// `@ccss-lang/runtime`, `@ccss-lang/vite-plugin`, `@ccss-lang/codemirror`) or one it could be
// mistaken for (`ccss`, `vite-plugin-ccss`, `@ccss/*`), which it answers 404 itself, so a lookup of a ccss name fails the install and never leaves the machine. It reads URLs, not
// bodies, so it forwards nothing but GETs: any other request (npm's audit, a POST whose body
// names every package installed) it answers 405 itself. An install needs only GETs. Every request
// is logged, one line each: `<method> <package> <url>`, and `REFUSED` before the refused.
//
// usage: node tools/registry-guard.mjs <upstream registry URL> <log file> <port file>
//   Listens on 127.0.0.1 at a free port, and writes the port to <port file> once it listens.
import { appendFileSync, writeFileSync } from "node:fs"
import { createServer, request as httpRequest } from "node:http"
import { request as httpsRequest } from "node:https"

const [upstreamArg, log, portFile] = process.argv.slice(2)
if (!portFile) {
  console.error("usage: node tools/registry-guard.mjs <upstream registry URL> <log file> <port file>")
  process.exit(2)
}
const upstream = new URL(upstreamArg.endsWith("/") ? upstreamArg : `${upstreamArg}/`)
const send = upstream.protocol === "https:" ? httpsRequest : httpRequest

/** The package a registry URL path asks for: `/@scope%2fname/...` or `/name/...`. */
function packageOf(path) {
  const parts = decodeURIComponent(path.split("?")[0]).replace(/^\/+/, "").split("/")
  return parts[0].startsWith("@") ? `${parts[0]}/${parts[1] ?? ""}` : parts[0]
}
const isCcss = (name) =>
  /^@ccss-lang\/(compiler(-[a-z0-9-]+)?|runtime|vite-plugin|codemirror)$/.test(name) ||
  name === "ccss" ||
  name === "vite-plugin-ccss" ||
  name.startsWith("@ccss/")

/** Answers `req` here, and logs it as refused. */
function refuse(req, res, name, status, why) {
  appendFileSync(log, `REFUSED ${req.method} ${name} ${req.url}\n`)
  req.resume()
  res.writeHead(status, { "content-type": "application/json" })
  res.end(JSON.stringify({ error: `registry-guard: ${why}` }))
}

const server = createServer((req, res) => {
  const name = packageOf(req.url)
  if (req.method !== "GET") return refuse(req, res, name, 405, `${req.method}: only GETs leave this machine`)
  if (isCcss(name)) return refuse(req, res, name, 404, `${name} is a ccss package, never asked of the registry`)
  appendFileSync(log, `${req.method} ${name} ${req.url}\n`)
  const to = new URL(req.url.replace(/^\/+/, ""), upstream)
  const out = send(to, { method: req.method, headers: { ...req.headers, host: to.host } }, (up) => {
    res.writeHead(up.statusCode ?? 502, up.headers)
    up.pipe(res)
  })
  out.on("error", (e) => {
    if (!res.headersSent) res.writeHead(502)
    res.end(`registry-guard: ${to}: ${e.message}`)
  })
  out.end()
})
server.listen(0, "127.0.0.1", () => {
  writeFileSync(portFile, String(server.address().port))
})
