#!/usr/bin/env node
// `ccss-check` — whether a project's ccss is right, for CI, a commit hook or a coding agent.
//
// 1. Compiles every `.ccss` file, and says every error and warning at its place.
// 2. Says which theme files are out of date with the `@inject`s, and leaves them as they are.
// 3. Runs the project's own type checker, which finds a wrong variant or a class that's gone.
//
// Exits 1 if there's an error, a file out of date or a type error. A warning doesn't fail it.
//
// Usage: ccss-check [--root <dir>] [--config <vite.config>]

import { spawn } from "node:child_process"
import { relative } from "node:path"
import type { Problem } from "./options.js"
import { loadPlugin } from "./load.js"
import { typeChecks, type TypeChecker } from "./typecheck.js"

const USAGE = `Usage: ccss-check [--root <dir>] [--config <vite.config>]

Compiles every .ccss file, checks that theme files are up to date, and runs the project's type
checker (svelte-check, vue-tsc or tsc). Exits 1 if anything is wrong. A warning isn't, nor are
types that couldn't be checked, which it names.`

const count = (n: number, what: string) => `${n} ${what}${n === 1 ? "" : "s"}`

/** `<path>:<line>:<column>: <kind>: <message>`, the path from the working folder. */
function said(kind: string, { file, line, column, message }: Problem): string {
  if (file === undefined) return `${kind}: ${message}`
  const place = line === undefined ? "" : `:${line}:${column}`
  return `${relative(process.cwd(), file)}${place}: ${kind}: ${message}`
}

/** Run a type checker, which writes its own output; whether it found nothing wrong. */
function run({ bin, args }: TypeChecker): Promise<boolean> {
  return new Promise((done, failed) => {
    spawn(bin, args, { stdio: "inherit" })
      .on("error", failed)
      .on("close", (code) => done(code === 0))
  })
}

async function main(): Promise<boolean> {
  if (process.argv.includes("--help") || process.argv.includes("-h")) {
    console.log(USAGE)
    return true
  }
  const { api, root, viteDir } = await loadPlugin(process.argv, "check")
  const { files, errors, warnings, outOfDate } = await api.check(root)
  for (const w of warnings) console.log(said("warning", w))
  for (const e of errors) console.log(said("error", e))
  for (const file of outOfDate) {
    console.log(said("error", { file, message: "out of date with the `@inject`s: the dev server or a build updates it" }))
  }
  const found = [count(errors.length + outOfDate.length, "error"), count(warnings.length, "warning")]
  console.log(`[ccss-check] ${count(files, ".ccss file")}: ${found.join(", ")}`)
  if (errors.length) {
    // A file that fails has no declaration, or its last one: what the checker said would be noise.
    console.log("[ccss-check] types not checked: fix what's above first")
    return false
  }

  const { checkers, unchecked } = typeChecks(root, viteDir)
  let ok = outOfDate.length === 0
  for (const checker of checkers) {
    const right = await run(checker)
    console.log(`[ccss-check] ${checker.name} (${relative(process.cwd(), checker.config)}): ${right ? "no errors" : "failed"}`)
    ok = right && ok
  }
  for (const what of unchecked) console.log(`[ccss-check] types not checked: ${what}`)
  return ok
}

main().then(
  (ok) => process.exit(ok ? 0 : 1),
  (e: unknown) => {
    console.error(`[ccss-check] ${e instanceof Error ? e.message : String(e)}`)
    process.exit(1)
  },
)
