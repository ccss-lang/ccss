// The compiler's errors, read back, and as Vite shows them.

import { readFileSync } from "node:fs"
import { isAbsolute } from "node:path"

/** A compiler diagnostic read back: its file, its place if it has one, and its message. */
export interface Diagnostic {
  file: string
  /** From 1. */
  line?: number
  /** From 1, in characters. */
  column?: number
  message: string
}

/**
 * Read a compiler diagnostic as the compiler's `diag::read` does: `<path>:<line>:<column>:
 * <message>`, or `<path>: <message>` for one with no place. The path runs to the first
 * `:<digits>:<digits>: `, so it may hold a colon. Null for text in neither form.
 */
export function readDiagnostic(text: string): Diagnostic | null {
  for (let i = text.indexOf(":"); i >= 0; i = text.indexOf(":", i + 1)) {
    const place = /^(\d+):(\d+): /.exec(text.slice(i + 1))
    if (place) {
      const message = text.slice(i + 1 + place[0].length)
      return { file: text.slice(0, i), line: Number(place[1]), column: Number(place[2]), message }
    }
  }
  const colon = text.indexOf(": ")
  return colon < 0 ? null : { file: text.slice(0, colon), message: text.slice(colon + 2) }
}

/**
 * The lines of `source` around `line` (from 1), numbered, with a `^` under `column` (from 1, in
 * characters), as Vite frames an error.
 */
function codeFrame(source: string, line: number, column: number): string {
  const lines = source.split(/\r?\n/)
  const last = Math.min(lines.length, line + 2)
  const width = Math.max(3, String(last).length + 1)
  const frame: string[] = []
  for (let n = Math.max(1, line - 2); n <= last; n++) {
    frame.push(`${String(n).padEnd(width)}|  ${lines[n - 1]}`)
    if (n === line) {
      // A tab before the column stays a tab, so the `^` is under it.
      const lead = Array.from(lines[n - 1]).slice(0, column - 1).map((c) => (c === "\t" ? "\t" : " "))
      frame.push(`${" ".repeat(width)}|  ${lead.join("")}^`)
    }
  }
  return frame.join("\n")
}

/**
 * A compile's error, for `this.error` and for Vite's overlay (its `ErrorPayload`'s `err`).
 * `loc.column` counts from 0, as Rollup and Vite count it.
 */
export interface CompileError {
  message: string
  stack: string
  plugin: string
  id?: string
  loc?: { file: string; line: number; column: number }
  frame?: string
}

/**
 * The error for a job's ERR payload: its message is `heading`, then each of the payload's errors
 * on a line. The payload is the compiler's: diagnostics, tab-separated (the compiler writes none
 * with a tab in it). `id`, `loc` and `frame` are the first error's: its file (an error in an
 * `@import`ed file is said in that file), its place, and the lines around it, read from that file;
 * when the file can't be read there's no frame. A payload whose first field isn't a diagnostic
 * with an absolute path (an older compiler's) is said whole, with no place.
 */
export function compileError(heading: string, payload: string): CompileError {
  const fields = payload.split("\t")
  const first = readDiagnostic(fields[0])
  if (!first || !isAbsolute(first.file)) {
    return { message: `${heading}:\n${payload}`, stack: "", plugin: "vite-plugin-ccss" }
  }
  const error: CompileError = {
    message: `${heading}:\n${fields.join("\n")}`,
    stack: "",
    plugin: "vite-plugin-ccss",
    id: first.file,
  }
  if (first.line !== undefined && first.column !== undefined) {
    error.loc = { file: first.file, line: first.line, column: first.column - 1 }
    try {
      error.frame = codeFrame(readFileSync(first.file, "utf-8"), first.line, first.column)
    } catch {
      // The file can't be read: the place, without the lines.
    }
  }
  return error
}
