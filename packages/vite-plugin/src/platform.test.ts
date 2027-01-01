import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { tmpdir } from "node:os"
import { ccss } from "./index.js"

// The `@ccss-lang/compiler` package as it is on another machine (vi.mock is hoisted above the
// imports): its platform, and an installed binary that doesn't run (as the glibc binary doesn't
// under musl).
const machine = vi.hoisted(() => ({ platform: "linux-x64-musl" }))
vi.mock("@ccss-lang/compiler", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@ccss-lang/compiler")>()),
  platform: () => machine.platform,
  binaryPath: () => "/nonexistent/ccss-package/bin/ccss",
  noBinary: () => `no ccss binary for this machine (${machine.platform})`,
}))

const ctx = {
  error(e: string | { message: string }): never {
    throw new Error(typeof e === "string" ? e : e.message)
  },
  warn(): void {},
}

describe("the installed binary that doesn't run", () => {
  let saved: string | undefined
  beforeEach(() => {
    saved = process.env.CCSS_BINARY
    delete process.env.CCSS_BINARY
  })
  afterEach(() => {
    if (saved !== undefined) process.env.CCSS_BINARY = saved
    machine.platform = "linux-x64-musl"
  })

  async function started(): Promise<string> {
    const plugin = ccss({ srcDir: "/nonexistent-src-dir-xyz" }) as any
    plugin.configResolved({ root: tmpdir(), command: "serve", server: { fs: { allow: [] } } })
    return plugin.buildStart.call(ctx).then(
      () => "started",
      (e: Error) => e.message,
    )
  }

  it("says the platform error on a machine ccss has no binary for", async () => {
    const message = await started()
    expect(message).toContain("the ccss binary from the @ccss-lang/compiler package (/nonexistent/ccss-package/bin/ccss) didn't run")
    expect(message).toContain("no ccss binary for this machine (linux-x64-musl)")
  })

  it("says only that it didn't run on a machine ccss has a binary for", async () => {
    machine.platform = "linux-x64-gnu"
    const message = await started()
    expect(message).toContain("didn't run")
    expect(message).not.toContain("no ccss binary for this machine")
  })
})
