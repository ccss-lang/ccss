// Runs the VS Code extension's tests in VS Code (editors/vscode/test/editor/tests.cjs): completion,
// diagnostics, navigation, rename, formatting, colors and typing, with the extension built from this
// checkout and a real compiler. No window opens, and your own VS Code's settings, extensions and
// windows aren't touched: it has a profile of its own, in a temporary folder.
//
// usage: node tools/vscode-check.mjs [--code <VS Code's executable>] [--ccss <compiler>]
//   --code  /usr/share/code/code, or the app's Contents/MacOS/Electron on macOS (not the `code`
//           command, which returns before the tests end)
//   --ccss  target/release/ccss
import { spawnSync } from "node:child_process"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { parseArgs } from "node:util"

const repo = resolve(import.meta.dirname, "..")
const { values } = parseArgs({
  options: {
    code: { type: "string", default: process.platform === "darwin" ? "/Applications/Visual Studio Code.app/Contents/MacOS/Electron" : "/usr/share/code/code" },
    ccss: { type: "string", default: join(repo, "target/release/ccss") },
  },
})
for (const [option, file] of Object.entries(values)) {
  if (!existsSync(file)) {
    console.error(`vscode-check: no ${file}: name one with --${option}`)
    process.exit(2)
  }
}
const extension = join(repo, "editors/vscode")
const built = spawnSync(process.execPath, ["build.mjs"], { cwd: extension, stdio: "inherit" })
if (built.status !== 0) process.exit(1)

const files = {
  "package.json": "{}",
  "src/base.ccss": ".focus-ring {\n  outline: 2px solid;\n}\n",
  "src/theme.ccss": "@palette[dark] {\n  --accent: #2557d6;\n}\n",
  "src/card.ccss": ".card {\n  @compose {\n    focus-ring;\n  }\n  color: var(--acent);\n  @variants {\n    intent {\n      quiet { opacity: 0.5; }\n    }\n  }\n}\n",
  "src/wide.ccss": ".wide { transition: color 150ms ease, background-color 150ms ease }\n",
  "src/typed.ccss": "",
  "packages/ui/package.json": "{}",
  "packages/ui/src/panel.ccss": ".panel {\n  @compose { focus-ring; }\n}\n",
}
const scratch = mkdtempSync(join(tmpdir(), "ccss-vscode-"))
const at = (path) => join(scratch, path)
try {
  for (const [path, text] of Object.entries(files)) {
    mkdirSync(dirname(at(`app/${path}`)), { recursive: true })
    writeFileSync(at(`app/${path}`), text)
  }
  const trusted = run("trusted", { "ccss.path": resolve(values.ccss) }, ["--disable-workspace-trust"], {})
  // The workspace now names a program of its own, which must not run.
  mkdirSync(at("app/.vscode"), { recursive: true })
  writeFileSync(at("app/.vscode/settings.json"), JSON.stringify({ "ccss.path": "./program" }))
  writeFileSync(at("app/program"), `#!/bin/sh\ntouch '${at("ran")}'\n`, { mode: 0o755 })
  const untrusted = run("untrusted", { "security.workspace.trust.startupPrompt": "never" }, [], { CCSS_CHECK_RAN: at("ran") })
  process.exitCode = trusted && untrusted ? 0 : 1
} finally {
  rmSync(scratch, { recursive: true, force: true })
}

/** Runs the tests in a VS Code with these settings and arguments, and whether they passed. */
function run(name, settings, args, env) {
  const profile = at(name)
  mkdirSync(join(profile, "User"), { recursive: true })
  const quiet = { "telemetry.telemetryLevel": "off", "update.mode": "none", "extensions.autoCheckUpdates": false, "workbench.enableExperiments": false }
  writeFileSync(join(profile, "User/settings.json"), JSON.stringify({ ...quiet, ...settings }))
  const log = at(`${name}.log`)
  writeFileSync(log, "")
  // Headless, whatever display there is.
  const { DISPLAY, WAYLAND_DISPLAY, ELECTRON_RUN_AS_NODE, ...rest } = process.env
  const code = spawnSync(
    values.code,
    [
      at("app"), "--ozone-platform=headless", "--disable-gpu", "--no-cached-data", "--skip-welcome", "--skip-release-notes", ...args,
      `--user-data-dir=${profile}`, `--extensions-dir=${at("extensions")}`,
      `--extensionDevelopmentPath=${extension}`, `--extensionTestsPath=${join(extension, "test/editor/tests.cjs")}`,
    ],
    { env: { ...rest, ...env, CCSS_CHECK_LOG: log }, encoding: "utf8", timeout: 180_000 },
  )
  const said = readFileSync(log, "utf8")
  process.stdout.write(said)
  if (said.includes("FAIL")) {
    const outputs = readdirSync(join(profile, "logs"), { recursive: true }).filter((file) => file.endsWith("-CCSS.log"))
    for (const file of outputs) console.log(`\nCCSS's output:\n${readFileSync(join(profile, "logs", file), "utf8")}`)
  } else if (code.status !== 0) {
    // It never got to the tests, and says why.
    console.error(code.stdout, code.stderr, code.error ?? "")
  }
  return code.status === 0 && said !== ""
}
