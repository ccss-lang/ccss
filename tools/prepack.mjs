// A package's last step before it's packed, run in its directory by its `prepack` script (after
// its build, where it has one). Copies the repository's LICENSE into the package, and skills/ into
// one whose `files` names it, and refuses a platform package (one with `os` and `cpu`) whose
// `bin/ccss` is missing, not executable, or built for another platform than the package's.
import { copyFileSync, cpSync, readFileSync, rmSync, statSync } from "node:fs"
import { join } from "node:path"
import { platformOf } from "../packages/ccss/index.js"

const fail = (why) => {
  console.error(`prepack: ${pkg.name}: ${why}`)
  process.exit(1)
}

const pkg = JSON.parse(readFileSync("package.json", "utf-8"))
// A package whose manifest points at `src/` in the repository is packed pointing at `dist/` by
// its `publishConfig`, which pnpm applies and npm ignores (npm would pack the `src/` manifest).
if (!process.env.npm_config_user_agent?.startsWith("pnpm/")) fail("pack it with pnpm (`pnpm pack`), which applies publishConfig")
const license = join(import.meta.dirname, "..", "LICENSE")
try {
  copyFileSync(license, "LICENSE")
} catch {
  fail(`the repository's LICENSE (${license}) isn't there to copy`)
}

if (pkg.files?.some((f) => f.startsWith("skills/"))) {
  rmSync("skills", { recursive: true, force: true })
  cpSync(join(import.meta.dirname, "..", "skills"), "skills", { recursive: true })
}

if (pkg.os && pkg.cpu) {
  const bin = join("bin", "ccss")
  let mode
  try {
    mode = statSync(bin).mode
  } catch {
    fail(`${bin} is missing: copy the release binary for ${pkg.os[0]}-${pkg.cpu[0]} there first`)
  }
  if ((mode & 0o111) === 0) fail(`${bin} isn't executable`)
  const found = platformOf(bin)
  const want = `${pkg.os[0]}-${pkg.cpu[0]}`
  if (found !== want) fail(`${bin} is ${found ? `a binary for ${found}` : "no 64-bit ELF or Mach-O executable"}, not one for ${want}`)
}
