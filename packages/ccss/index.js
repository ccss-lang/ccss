// The ccss compiler's binary for this machine, from the platform package the install chose.
import { closeSync, existsSync, openSync, readSync } from "node:fs"
import { createRequire } from "node:module"
import { dirname, join } from "node:path"

const require = createRequire(import.meta.url)

/** The platforms a binary is built for, as `platform()` names them, and each one's package. */
export const PACKAGES = Object.freeze({
  "linux-x64-gnu": "@ccss-lang/compiler-linux-x64-gnu",
  "linux-arm64-gnu": "@ccss-lang/compiler-linux-arm64-gnu",
  "darwin-x64": "@ccss-lang/compiler-darwin-x64",
  "darwin-arm64": "@ccss-lang/compiler-darwin-arm64",
})

/**
 * The oldest glibc the Linux binaries run on. They're linked against glibc 2.17's symbol versions
 * (`cargo zigbuild --target <triple>.2.17`), so none references a later `GLIBC_` version.
 */
export const GLIBC_FLOOR = "2.17"

/** This machine as `PACKAGES` names a platform: `<os>-<cpu>`, and on Linux `-gnu` or `-musl`. */
export function platform() {
  const name = `${process.platform}-${process.arch}`
  if (process.platform !== "linux") return name
  // A Node built against glibc reports glibc's version; under musl it reports none.
  const glibc = /** @type {{ header?: { glibcVersionRuntime?: string } }} */ (process.report.getReport()).header
    ?.glibcVersionRuntime
  return `${name}-${glibc ? "gnu" : "musl"}`
}

/**
 * The installed binary's path, or null when this machine's platform package isn't installed
 * or holds no binary (as in the ccss repository's own workspace).
 */
export function binaryPath() {
  // Linux is only ever the glibc build: a package manager that honours `libc` leaves it out
  // under musl, and one that doesn't installs a binary that won't run there.
  const key = `${process.platform}-${process.arch}${process.platform === "linux" ? "-gnu" : ""}`
  const pkg = PACKAGES[/** @type {keyof typeof PACKAGES} */ (key)]
  if (!pkg) return null
  let dir
  try {
    dir = dirname(require.resolve(`${pkg}/package.json`))
  } catch {
    return null
  }
  const bin = join(dir, "bin", "ccss")
  return existsSync(bin) ? bin : null
}

/**
 * The platform a native executable is built for, as `PACKAGES` names one without its C library
 * (`linux-x64`, `darwin-arm64`, …), read from its 64-bit ELF or Mach-O header; null for any
 * other file (a script, say), or one that can't be read.
 */
export function platformOf(file) {
  const b = Buffer.alloc(20)
  try {
    const fd = openSync(file, "r")
    try {
      if (readSync(fd, b, 0, 20, 0) < 20) return null
    } finally {
      closeSync(fd)
    }
  } catch {
    return null
  }
  if (b.readUInt32BE(0) === 0x7f454c46 && b[4] === 2) {
    return `linux-${{ 0x3e: "x64", 0xb7: "arm64" }[b.readUInt16LE(18)] ?? `e_machine-${b.readUInt16LE(18)}`}`
  }
  if (b.readUInt32LE(0) === 0xfeedfacf) {
    return `darwin-${{ 0x01000007: "x64", 0x0100000c: "arm64" }[b.readUInt32LE(4)] ?? `cputype-${b.readUInt32LE(4)}`}`
  }
  return null
}

/** Why no binary was found, and what to do: for an error when `binaryPath()` is null. */
export function noBinary() {
  const here = platform()
  const supported = Object.keys(PACKAGES).join(", ")
  const why =
    here in PACKAGES
      ? `its package, ${PACKAGES[/** @type {keyof typeof PACKAGES} */ (here)]}, isn't installed: install again without leaving out optional dependencies`
      : `ccss has binaries for ${supported} (Linux with glibc ${GLIBC_FLOOR} or later)`
  return (
    `no ccss binary for this machine (${here}): ${why}. ` +
    "Elsewhere, build ccss from its repository (`cargo build --release`) and set CCSS_BINARY to the binary."
  )
}
