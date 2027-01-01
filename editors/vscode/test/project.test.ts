import { chmodSync, mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { homedir, tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { afterEach, beforeEach, describe, expect, it } from "vitest"
import { PACKAGES } from "@ccss-lang/compiler"
import { findCompiler, projectRoot } from "../src/project"

let dir: string
const at = (path: string) => join(dir, path)
const put = (path: string, text = "") => {
  mkdirSync(dirname(at(path)), { recursive: true })
  writeFileSync(at(path), text)
}

beforeEach(() => void (dir = realpathSync(mkdtempSync(join(tmpdir(), "ccss-project-")))))
afterEach(() => rmSync(dir, { recursive: true, force: true }))

describe("a file's project", () => {
  it("is the nearest folder above with a ccss.json, one outside the workspace too", () => {
    put("app/ccss.json")
    put("app/src/package.json")
    expect(projectRoot(at("app/src/a/b.ccss"), at("app"))).toBe(at("app"))
    expect(projectRoot(at("app/src/a/b.ccss"), at("app/src"))).toBe(at("app"))
    expect(projectRoot(at("app/src/a/b.ccss"), undefined)).toBe(at("app"))
  })
  it("else the nearest with a package.json, up to the workspace folder", () => {
    put("package.json")
    put("repo/packages/ui/package.json")
    expect(projectRoot(at("repo/packages/ui/src/b.ccss"), at("repo"))).toBe(at("repo/packages/ui"))
    expect(projectRoot(at("repo/docs/b.ccss"), at("repo"))).toBe(at("repo"))
  })
  it("is none for a file in no workspace folder, whatever package.json is above it", () => {
    put("package.json")
    expect(projectRoot(at("downloads/b.ccss"), undefined)).toBe(undefined)
  })
})

describe("the project's compiler", () => {
  const key = `${process.platform}-${process.arch}${process.platform === "linux" ? "-gnu" : ""}`
  const platform = PACKAGES[key as keyof typeof PACKAGES]
  const program = (path: string) => {
    put(path)
    chmodSync(at(path), 0o755)
    return at(path)
  }

  it("is the setting's, from the project's folder or the home folder", () => {
    program("bin/ccss")
    const env = { CCSS_BINARY: "/elsewhere/ccss", PATH: at("bin") }
    expect(findCompiler(dir, "tools/ccss", env)).toBe(at("tools/ccss"))
    expect(findCompiler(dir, "/opt/ccss", env)).toBe("/opt/ccss")
    expect(findCompiler(dir, "~/ccss", env)).toBe(join(homedir(), "ccss"))
  })
  it("else CCSS_BINARY's", () => {
    program("bin/ccss")
    expect(findCompiler(dir, "", { CCSS_BINARY: "/elsewhere/ccss", PATH: at("bin") })).toBe("/elsewhere/ccss")
  })
  it.runIf(platform)("else the one npm installed, in the project or above it", () => {
    program("bin/ccss")
    put("node_modules/@ccss-lang/vite-plugin/package.json")
    put("node_modules/@ccss-lang/compiler/package.json")
    const binary = program(`node_modules/${platform}/bin/ccss`)
    expect(findCompiler(dir, "", { PATH: at("bin") })).toBe(binary)
    expect(findCompiler(at("packages/ui"), "", { PATH: at("bin") })).toBe(binary)
  })
  it.runIf(platform)("or pnpm did, which links only what a package itself depends on", () => {
    const store = "node_modules/.pnpm"
    put(`${store}/plugin@1/node_modules/@ccss-lang/vite-plugin/package.json`)
    put(`${store}/ccss@1/node_modules/@ccss-lang/compiler/package.json`)
    const binary = program(`${store}/platform@1/node_modules/${platform}/bin/ccss`)
    const link = (from: string, to: string) => {
      mkdirSync(dirname(at(from)), { recursive: true })
      symlinkSync(at(to), at(from))
    }
    link("node_modules/@ccss-lang/vite-plugin", `${store}/plugin@1/node_modules/@ccss-lang/vite-plugin`)
    link(`${store}/plugin@1/node_modules/@ccss-lang/compiler`, `${store}/ccss@1/node_modules/@ccss-lang/compiler`)
    link(`${store}/ccss@1/node_modules/${platform}`, `${store}/platform@1/node_modules/${platform}`)
    expect(findCompiler(dir, "", {})).toBe(binary)
  })
  it("else ccss on PATH, else none", () => {
    const binary = program("bin/ccss")
    expect(findCompiler(dir, "", { PATH: `${at("none")}:${at("bin")}` })).toBe(binary)
    expect(findCompiler(dir, "", { PATH: at("none") })).toBe(undefined)
  })
})
