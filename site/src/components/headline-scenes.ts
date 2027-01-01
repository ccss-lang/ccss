// What the headline's tiles do once a sentence has been read: each scene shows what its sentence
// says, with the part of ccss it names. Tiles change a line at a time or all together, and at most
// three times, so the headline doesn't flicker. Nothing has a hue: fills, outlines and shapes only.
import { theme } from "virtual:ccss-themes"
import { tileStyles } from "./sentence-tiles.ccss"
import type { Place, Scene } from "./tile-set"

export interface Stage {
  /** The sentence's tiles, in reading order, and where each one is. */
  tiles: HTMLElement[]
  places: Place[]
  /** Waits, and goes on waiting while the headline is paused. */
  hold(ms: number): Promise<void>
}

/** Takes back what a scene did that a new class name doesn't. Called once the letters are gone. */
export type Undo = () => void | Promise<void>

/** One small design system: a fill and a text color for each line, and the shape shared. */
const LINES = [
  { pour: "var(--text)", text: "var(--surface)" },
  { pour: "var(--text-muted)", text: "var(--surface)" },
  { pour: "var(--border)", text: "var(--text)" },
]

/** Resolves when the tiles' own transitions have finished. */
const still = (tiles: HTMLElement[]) => {
  tiles[0]?.getBoundingClientRect()
  return Promise.allSettled(
    tiles.flatMap((tile) => tile.getAnimations({ subtree: true })).map((motion) => motion.finished),
  )
}

function dress(tiles: HTMLElement[], look?: "solid" | "ghost" | "drained" | "wave") {
  for (const tile of tiles) tile.className = tileStyles({ state: "picked", look })
}

export const scenes: Record<Scene, (stage: Stage) => Promise<Undo | void>> = {
  /** Each line in turn gets design tokens of its own: its fill rises in its tiles, as a liquid would. */
  async tokens({ tiles, places, hold }) {
    for (const [row, line] of LINES.entries()) {
      tiles.forEach((tile, i) => {
        if (places[i]!.row !== row) return
        tile.style.setProperty("--tile-pour", line.pour)
        tile.style.setProperty("--tile-text", line.text)
        tile.className = tileStyles({ state: "picked", look: "poured" })
      })
      await hold(900)
    }
    await hold(2400)
    // The letters are gone by now: the fills drain, and then the tokens go.
    return async () => {
      dress(tiles, "drained")
      await still(tiles)
      for (const tile of tiles) {
        tile.style.removeProperty("--tile-pour")
        tile.style.removeProperty("--tile-text")
      }
    }
  },

  /** The sentence as one component, in two of its variants. */
  async variants({ tiles, hold }) {
    dress(tiles, "solid")
    await hold(1900)
    dress(tiles, "ghost")
    await hold(1900)
  },

  /** The headline goes through the variants of its own theme axis. */
  async themes({ hold }) {
    for (const variant of ["ink", "round", "type"] as const) {
      await theme.apply("tile", variant)
      await hold(2000)
    }
    return () => theme.apply("tile", "plain")
  },

  /** A gradient and a wave, in plain CSS. */
  async css({ tiles, hold }) {
    dress(tiles, "wave")
    await hold(3000)
  },
}
