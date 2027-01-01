/** The platforms a binary is built for, as `platform()` names them, and each one's package. */
export declare const PACKAGES: Readonly<{
  "linux-x64-gnu": "@ccss-lang/compiler-linux-x64-gnu"
  "linux-arm64-gnu": "@ccss-lang/compiler-linux-arm64-gnu"
  "darwin-x64": "@ccss-lang/compiler-darwin-x64"
  "darwin-arm64": "@ccss-lang/compiler-darwin-arm64"
}>
/**
 * The oldest glibc the Linux binaries run on. They're linked against glibc 2.17's symbol versions
 * (`cargo zigbuild --target <triple>.2.17`), so none references a later `GLIBC_` version.
 */
export declare const GLIBC_FLOOR: string
/** This machine as `PACKAGES` names a platform: `<os>-<cpu>`, and on Linux `-gnu` or `-musl`. */
export declare function platform(): string
/**
 * The installed binary's path, or null when this machine's platform package isn't installed
 * or holds no binary (as in the ccss repository's own workspace).
 */
export declare function binaryPath(): string | null
/**
 * The platform a native executable is built for, as `PACKAGES` names one without its C library
 * (`linux-x64`, `darwin-arm64`, …), read from its 64-bit ELF or Mach-O header; null for any
 * other file (a script, say), or one that can't be read.
 */
export declare function platformOf(file: string): string | null
/** Why no binary was found, and what to do: for an error when `binaryPath()` is null. */
export declare function noBinary(): string
