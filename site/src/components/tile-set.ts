// The tiles behind the landing page's headline: one ordered set of letters that spells every sentence.

/** What a sentence's tiles do once it has been read. */
export type Scene = "tokens" | "variants" | "themes" | "css"

/** A sentence as its lines, in lower case. */
export interface Spoken {
  lines: string[]
  scene?: Scene
}

/** A sentence, and the tile that shows each of its letters, in reading order. */
export interface Sentence extends Spoken {
  tiles: number[]
}

interface Tile {
  letter: string
  sentences: number[]
}

/** Orders tried when looking for the smallest set: every order of up to seven sentences. */
const MAX_ORDERS = 5040

/** The smallest set found that has each sentence's letters in order, and the tiles each one uses. */
export function tileSet(sentences: Spoken[]): { count: number; sentences: Sentence[] } {
  const words = sentences.map(({ lines }) => lines.join("").replaceAll(" ", ""))
  let best: Tile[] | undefined
  let tried = 0
  for (const order of orders(words.map((_, n) => n))) {
    const set = order.reduce<Tile[]>((tiles, n) => merge(tiles, words[n]!, n), [])
    if (!best || set.length < best.length) best = set
    if (++tried === MAX_ORDERS) break
  }
  const set = best ?? []
  return {
    count: set.length,
    sentences: sentences.map((sentence, n) => ({
      ...sentence,
      tiles: set.flatMap((tile, i) => (tile.sentences.includes(n) ? [i] : [])),
    })),
  }
}

/** Where a letter goes. */
export interface Place {
  letter: string
  x: number
  y: string
  row: number
}

/**
 * Where each letter of a sentence goes: `x` in columns, where a space is a third of one, and `y` in
 * rows, as CSS, with the sentence in the middle of the grid's `--rows`.
 */
export function places(lines: string[]): Place[] {
  return lines.flatMap((line, row) => {
    const y = `(${row} + (var(--rows) - ${lines.length}) / 2)`
    let x = 0
    return [...line].flatMap((letter) => {
      if (letter === " ") {
        x += 1 / 3
        return []
      }
      return [{ letter, x: x++, y, row }]
    })
  })
}

/** Adds a sentence's letters to the set, using a tile already there wherever the order allows. */
function merge(tiles: Tile[], word: string, sentence: number): Tile[] {
  // length[i][j]: the fewest tiles that hold tiles[i..] and word[j..].
  const length = Array.from({ length: tiles.length + 1 }, () => Array<number>(word.length + 1).fill(0))
  for (let i = tiles.length; i >= 0; i--) {
    for (let j = word.length; j >= 0; j--) {
      if (i === tiles.length) length[i]![j] = word.length - j
      else if (j === word.length) length[i]![j] = tiles.length - i
      else if (tiles[i]!.letter === word[j]) length[i]![j] = 1 + length[i + 1]![j + 1]!
      else length[i]![j] = 1 + Math.min(length[i + 1]![j]!, length[i]![j + 1]!)
    }
  }
  const merged: Tile[] = []
  let i = 0
  let j = 0
  while (i < tiles.length || j < word.length) {
    const tile = tiles[i]
    if (tile && tile.letter === word[j]) {
      merged.push({ letter: tile.letter, sentences: [...tile.sentences, sentence] })
      i++
      j++
    } else if (tile && (j === word.length || length[i + 1]![j]! <= length[i]![j + 1]!)) {
      merged.push(tile)
      i++
    } else {
      merged.push({ letter: word[j]!, sentences: [sentence] })
      j++
    }
  }
  return merged
}

function* orders(items: number[]): Generator<number[]> {
  if (items.length < 2) {
    yield items
    return
  }
  for (const [n, first] of items.entries()) {
    for (const rest of orders(items.toSpliced(n, 1))) yield [first, ...rest]
  }
}
