#!/usr/bin/env node
// `ccss` on PATH after an install: runs this machine's binary with the same arguments, streams
// and exit status.
import { spawnSync } from "node:child_process"
import { PACKAGES, binaryPath, noBinary, platform } from "../index.js"

const bin = binaryPath()
if (!bin) {
  console.error(`ccss: ${noBinary()}`)
  process.exit(1)
}
const run = spawnSync(bin, process.argv.slice(2), { stdio: "inherit" })
if (run.error) {
  // A package manager that ignores `libc` installs the glibc binary under musl, where it can't run.
  const why = platform() in PACKAGES ? "" : `. ${noBinary()}`
  console.error(`ccss: ${bin} didn't run: ${run.error.message}${why}`)
  process.exit(1)
}
process.exit(run.status ?? 1)
