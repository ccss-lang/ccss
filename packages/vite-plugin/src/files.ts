// Reading, writing and finding files.

import { createHash } from "node:crypto"
import { chmodSync, lstatSync, mkdirSync, readdirSync, readFileSync, realpathSync, renameSync, statSync, unlinkSync, writeFileSync, type Dirent } from "node:fs"
import { basename, dirname, resolve } from "node:path"

export function sha1(s: string): string {
  return createHash("sha1").update(s, "utf-8").digest("hex").slice(0, 12)
}

export function readIfExists(p: string): string | null {
  try {
    return readFileSync(p, "utf-8")
  } catch {
    return null
  }
}

export function writeIfChanged(p: string, content: string): boolean {
  if (readIfExists(p) === content) return false
  mkdirSync(dirname(p), { recursive: true })
  writeAtomic(p, content)
  return true
}

let nextTemporary = 0

/**
 * Write `content` to `p` so that a reader (tsc, an editor, Vite, a server started after this one
 * was killed) sees the file whole or as it was, never empty or part-written as an in-place
 * write's truncation shows it: into a temporary file in the same folder, then renamed over `p`.
 * No fsync: the point is what a reader sees, not a crash. A symlink is written through (its
 * target is replaced, the link kept), and a file that exists keeps its mode. The temporary's name
 * is dot-prefixed and ends `.tmp`, so neither a `.d.ts` glob nor a `.ccss` or `.css` watcher
 * takes it for one of theirs; it's removed on failure.
 */
export function writeAtomic(p: string, content: string): void {
  let target = p
  if (isLink(p)) {
    try {
      target = realpathSync(p)
    } catch {
      // a link to nothing: write through it, as an in-place write would
      writeFileSync(p, content)
      return
    }
  }
  let mode: number | undefined
  try {
    mode = statSync(target).mode & 0o7777
  } catch {
    /* a new file */
  }
  const tmp = resolve(dirname(target), `.${basename(target)}.${process.pid}-${nextTemporary++}.tmp`)
  try {
    writeFileSync(tmp, content, { flag: "wx" })
    if (mode !== undefined) chmodSync(tmp, mode)
    renameSync(tmp, target)
  } catch (e) {
    try {
      unlinkSync(tmp)
    } catch {
      /* never made, or already renamed */
    }
    throw e
  }
}

/** Whether `p` is a symlink (to anything, or nothing). */
function isLink(p: string): boolean {
  try {
    return lstatSync(p).isSymbolicLink()
  } catch {
    return false
  }
}

/** `p` with its links resolved, as Vite names a module; `p` itself when it can't be read. */
export function realPath(p: string): string {
  try {
    return realpathSync(p)
  } catch {
    return p
  }
}

/** Recursively collect every `*.ccss` file under `dir` (absolute paths).
 *  Missing/unreadable directories yield nothing. */
export function walkCcssFiles(dir: string): string[] {
  let results: string[] = []
  let entries: Dirent[]
  try {
    entries = readdirSync(dir, { withFileTypes: true })
  } catch {
    return results
  }
  for (const e of entries) {
    const full = resolve(dir, e.name)
    if (e.isDirectory()) results = results.concat(walkCcssFiles(full))
    else if (e.isFile() && e.name.endsWith(".ccss")) results.push(full)
  }
  return results
}
