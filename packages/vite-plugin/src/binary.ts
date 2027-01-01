// The compiler's binary: which one, and whether it's this plugin's version.

import { execFileSync } from "node:child_process"
import { accessSync, constants, existsSync, statSync } from "node:fs"
import { delimiter, join, resolve } from "node:path"
import { PACKAGES, binaryPath, noBinary, platform, platformOf } from "@ccss-lang/compiler"

/**
 * The version of this plugin, of the `ccss` compiler it runs and of every ccss package:
 * they're released together (a test holds them equal).
 */
export const VERSION = "0.1.0"

/** The compiler binary, and where it was found (said when it's refused). */
export interface Binary {
  path: string
  from: string
}

/** `Binary.from` for the installed platform package's binary. */
const FROM_PACKAGE = "the @ccss-lang/compiler package"

/**
 * Resolve the `ccss` compiler binary. See {@link CCSSOptions.binary} for the
 * precedence rules. Throws, naming this machine's platform and the supported
 * ones, when nothing resolves.
 */
export function resolveBinary(opt: string | undefined): Binary {
  if (opt) return { path: located(opt), from: "the plugin's `binary` option" }
  if (process.env.CCSS_BINARY) return { path: located(process.env.CCSS_BINARY), from: "CCSS_BINARY" }
  const installed = binaryPath()
  if (installed) return { path: installed, from: FROM_PACKAGE }
  // From the built module at `<root>/packages/vite-plugin/dist/binary.js`, the
  // workspace `target/` is four segments up (binary.js → dist → vite-plugin →
  // packages → root): this resolves only in the ccss repository's own workspace.
  const here = new URL(import.meta.url).pathname
  for (const profile of ["release", "debug"]) {
    const built = resolve(here, `../../../../target/${profile}/ccss`)
    if (existsSync(built)) return { path: built, from: `the workspace's ${profile} build` }
  }
  // A native executable only: the `@ccss-lang/compiler` package's launcher (a Node script) is on
  // PATH, in node_modules/.bin, wherever the package is installed, and runs the platform binary
  // that wasn't found above.
  for (const dir of (process.env.PATH ?? "").split(delimiter)) {
    const found = join(dir, "ccss")
    if (dir && platformOf(found)) return { path: found, from: "PATH" }
  }
  throw new Error(noBinary())
}

/**
 * The file a given binary is: a path as it is, and a bare name (`ccss`) the executable the system
 * would find on `PATH`, so that {@link binaryFingerprint} sees a change to it. A name that isn't on
 * `PATH` stays as it is, for the error of running it.
 */
function located(binary: string): string {
  if (binary.includes("/")) return binary
  for (const dir of (process.env.PATH ?? "").split(delimiter)) {
    const file = resolve(dir, binary)
    try {
      accessSync(file, constants.X_OK)
      if (statSync(file).isFile()) return file
    } catch {
      // Not in this folder.
    }
  }
  return binary
}

/**
 * Refuse a binary that doesn't run, or whose `--version` isn't {@link VERSION}: the
 * plugin reads the compiler's outputs and passes it flags, which change together.
 */
export function checkBinary(binary: Binary): void {
  let said: string
  try {
    said = execFileSync(binary.path, ["--version"], { encoding: "utf-8", stdio: ["ignore", "pipe", "pipe"] })
  } catch (e) {
    // A package manager that ignores `libc` installs the glibc binary under musl, where it can't run.
    const why = binary.from === FROM_PACKAGE && !(platform() in PACKAGES) ? `. ${noBinary()}` : ""
    throw new Error(`the ccss binary from ${binary.from} (${binary.path}) didn't run: ${(e as Error).message}${why}`)
  }
  const version = said.trim().replace(/^ccss /, "")
  if (version !== VERSION) {
    throw new Error(
      `the ccss binary from ${binary.from} (${binary.path}) is version ${version}, and @ccss-lang/vite-plugin is ${VERSION}: ` +
        "they must be the same version",
    )
  }
}

/**
 * The compiler binary's size and mtime, which tell that it changed (a `cargo build`, or a
 * debug↔release switch), so that every file is compiled again. Its version doesn't: a rebuild
 * keeps it.
 *
 * `""` for a binary that isn't there.
 */
export function binaryFingerprint(binaryPath: string): string {
  try {
    const st = statSync(binaryPath)
    return `${st.size}:${Math.round(st.mtimeMs)}`
  } catch {
    return ""
  }
}
