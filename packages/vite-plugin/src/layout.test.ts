import { describe, expect, it } from "vitest"
import { layersGathered, smallestLayout } from "./layout.js"

describe("layersGathered", () => {
  it("writes each layer once, where it's first named, its rules in order", () => {
    const css = "@layer a,b;@layer a{.x{color:red}}@layer b{.y{color:red}}@layer a{.z{color:blue}}.w{top:0}"
    expect(layersGathered(css)).toBe("@layer a,b;@layer a{.x{color:red}.z{color:blue}}@layer b{.y{color:red}}.w{top:0}")
  })

  it("leaves a layer that has layers inside, and an anonymous one, where they are", () => {
    const css = "@layer t.a{.x{top:0}}@layer t{@layer b{.y{top:0}}}@layer t.a{.z{top:0}}@layer{.w{top:0}}@layer{.v{top:0}}"
    expect(layersGathered(css)).toBe(css)
  })

  it("gives back a sheet with layers inside another at-rule", () => {
    const css = "@layer a{.x{top:0}}@media print{@layer a{.y{top:0}}}@layer a{.x{top:1px}}"
    expect(layersGathered(css)).toBe(css)
  })
})

describe("smallestLayout", () => {
  it("gathers where that's smaller", () => {
    const css = Array.from({ length: 40 }, (_, i) => `@layer ${i % 2 ? "a" : "b"}{.r${i}{color:red}}`).join("")
    expect(smallestLayout(css)).toBe(layersGathered(css))
  })

  it("leaves like rules together where parting them costs more than the names", () => {
    // Pairs of alike blocks, each pair's text its own, and more than gzip's 32 KB of the one layer between.
    const noise = (seed: number) => {
      let s = seed
      return Array.from({ length: 3000 }, () => ((s = (s * 48271) % 2147483647) % 36).toString(36)).join("")
    }
    const css = Array.from({ length: 24 }, (_, i) => {
      const text = noise(i + 1)
      return `@layer a{.p${i}{--v:${text}}}@layer b{.q${i}{--v:${text}}}`
    }).join("")
    expect(smallestLayout(css)).toBe(css)
  })
})
