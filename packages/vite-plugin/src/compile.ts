// Runs of the compiler, a process each, and the lines it answers with.

import { execFile } from "node:child_process"
import { mkdirSync } from "node:fs"
import { resolve } from "node:path"
import { promisify } from "node:util"
import type { ArtifactPaths } from "./artifacts.js"
import type { LeftOut } from "./cache.js"

/**
 * Promisified `execFile`: the compiler's runs are awaited, so a slow one doesn't stall Vite's
 * event loop (other files' HMR, requests).
 */
export const execFileAsync = promisify(execFile)

/**
 * Compile a single `.ccss` file. Resolves to its warnings. Rejects, with an ERR payload as the
 * error's message (see {@link compileError}), when the compile fails — callers translate that
 * into a Vite error overlay or a build failure.
 */
export async function compileFile(
  ccssFile: string,
  binary: string,
  paths: ArtifactPaths,
  dev: boolean,
  global: GlobalConfig,
  layer: string[] = [],
): Promise<string[]> {
  mkdirSync(paths.dir, { recursive: true })
  if (global && !dev) {
    // A production file compiled alone (outside the whole-tree build): against the tree's
    // registry, with its own sheet and long names (see `load`).
    const args = [ccssFile, "--out-dir", paths.dir, "--global", "--src-dir", global.srcDir]
    for (const d of global.extraSrcDirs) args.push("--src-dir", d)
    args.push("--manifest-out", global.manifestOut, ...layer)
    return compileAlone(binary, args)
  }
  if (global) {
    // Whole-program build (resolves the tree, emits just this file) so a file's
    // cross-file contextual `@compose` resolves. Per-file failures are reported on
    // stdout as ERR (not a non-zero exit), so re-throw them to match the
    // single-file invocation's throw-on-failure contract that callers catch.
    const results = await compileBatch([{ ccssFile, paths }], binary, dev, global, undefined, layer)
    const outcome = results.get(ccssFile)
    if (outcome && outcome.ok === false) throw new Error(outcome.error)
    return results.warnings?.get(ccssFile) ?? []
  }
  const args = [ccssFile, "--out-dir", paths.dir, ...layer]
  if (dev) args.push("--dev")
  return compileAlone(binary, args)
}

/**
 * Run the compiler on one file (`ccss <file> …`). Resolves to the warnings its stderr's
 * `warning: ` lines say. When it fails, rejects with an ERR payload as the error's message: its
 * stderr's `error: ` lines, tab-separated; or, with none (a panic, a spawn that failed), its whole
 * stderr, or the spawn's error.
 */
async function compileAlone(binary: string, args: string[]): Promise<string[]> {
  const said = (stderr: string, prefix: string) =>
    stderr.split("\n").filter((l) => l.startsWith(prefix)).map((l) => l.slice(prefix.length))
  try {
    const { stderr } = await execFileAsync(binary, args)
    return said(stderr, "warning: ")
  } catch (e: unknown) {
    const stderr = String((e as { stderr?: unknown }).stderr ?? "")
    const errors = said(stderr, "error: ")
    throw new Error(errors.length ? errors.join("\t") : stderr.trim() || (e instanceof Error ? e.message : String(e)))
  }
}

/** One unit of work for {@link compileBatch}: a source file and its output dir. */
export interface BatchJob {
  ccssFile: string
  paths: ArtifactPaths
}

/**
 * Resolution config passed to every compile. `null` selects scoped (per-file
 * `@import`) resolution; the object selects global resolution: `srcDir` is the
 * root scanned for the project-wide registry, and `manifestOut` is where the
 * project-wide theme manifest (`themes.json` + `themes.d.ts`) is emitted.
 */
export type GlobalConfig = { srcDir: string; extraSrcDirs: string[]; manifestOut: string } | null

/**
 * Where a whole-tree production build puts its shared sheets (see the compiler's `prod` module).
 * Its names' prefix is `ccss.json`'s, which the compiler reads. Absent in dev.
 */
export type WholeConfig = { sheetOut: string } | undefined

/**
 * Per-file outcome reported by {@link compileBatch}, keyed by absolute path; and, from a build that
 * synced themes (`--sync-themes`), the files it rewrote with the text it built them from, what it
 * said of them (its `SYNCSAID` lines), and why a sync couldn't run.
 */
export type BatchResult = Map<string, { ok: true; changed: boolean } | { ok: false; error: string }> & {
  synced?: Map<string, string>
  syncSaid?: string[]
  syncErrors?: string[]
  /** Each job's warnings (its `WARN` lines), by its source file. */
  warnings?: Map<string, string[]>
  /** What composing left out of each job's class lists (its `LEFT` line), by its source file. */
  leftOut?: Map<string, LeftOut>
  /** The pairs of classes the app puts together that no order can keep (its `UNMET` lines), by {@link useKey}. */
  unmet?: string[]
}

/** A pair of classes, the one to win first, as the compiler's `USE` and `UNMET` lines have it. */
export const useKey = (use: { over: string; under: string }) => `${use.over}\t${use.under}`

/** Note a job's warning (a `WARN` line, written before the job's result) in `result`. */
function addWarning(result: BatchResult, file: string, warning: string): void {
  const all = (result.warnings ??= new Map())
  const list = all.get(file)
  if (list) list.push(warning)
  else all.set(file, [warning])
}

/** Read what a build wrote to its stdout, a line for each result, warning or sync, `--build`'s or the daemon's. */
export function readResults(stdout: string): BatchResult {
  const result: BatchResult = new Map()
  // The whole project's errors: a job's ERR line with none of its own stands for them.
  let failed = ""
  for (const line of stdout.split("\n")) {
    if (!line) continue
    const [status, file, ...rest] = line.split("\t")
    if (status === "LEFT" && file) {
      const [declarations, bytes] = rest.map(Number)
      ;(result.leftOut ??= new Map()).set(file, { declarations, bytes })
    } else if (status === "UNMET" && file) (result.unmet ??= []).push([file, ...rest].join("\t"))
    // OK = artifacts (re)written; SKIP = output identical, nothing written (the
    // whole-program build re-resolved it but it didn't change). Both are success.
    else if (status === "OK" && file) result.set(file, { ok: true, changed: true })
    else if (status === "SKIP" && file) result.set(file, { ok: true, changed: false })
    else if (status === "FAILED") failed = [file, ...rest].join("\t")
    else if (status === "ERR" && file) result.set(file, { ok: false, error: rest.join("\t") || failed })
    else if (status === "WARN" && file) addWarning(result, file, rest.join("\t"))
    // A file theme sync rewrote, and its text (a JSON string) as the build compiled it.
    else if (status === "SYNCED" && file) (result.synced ??= new Map()).set(resolve(file), JSON.parse(rest.join("\t")))
    else if (status === "SYNCSAID" && file) (result.syncSaid ??= []).push(file)
    else if (status === "SYNCERR") (result.syncErrors ??= []).push([file, ...rest].join("\t"))
  }
  return result
}

/**
 * Compile many files in one run of the compiler: `ccss --build`, or `--batch` in scoped mode.
 *
 * The jobs are `<input>\t<out_dir>` lines on its stdin, and each one's result an `OK`, `SKIP` or
 * `ERR` line of its stdout (see the compiler's `run_build` and `run_batch`). A file that fails
 * doesn't fail the run: its error is in the result map, so the caller can warn (dev) or fail the
 * build (prod) per file.
 */
export async function compileBatch(
  jobs: BatchJob[],
  binary: string,
  dev: boolean,
  global: GlobalConfig,
  whole?: WholeConfig,
  layer: string[] = [],
  syncThemes?: string,
  uses: string[] = [],
): Promise<BatchResult> {
  if (jobs.length === 0) return new Map()

  for (const { paths } of jobs) mkdirSync(paths.dir, { recursive: true })

  // How the app puts its classes together is a whole program's: scoped mode has none.
  const stdin = [...(global ? uses.map((u) => `USE\t${u}`) : []), ...jobs.map((j) => `${j.ccssFile}\t${j.paths.dir}`)].join("\n") + "\n"
  // Global mode uses the whole-program `--build` (resolve the tree once, emit each
  // job from the merged graph) so cross-file contextual `@compose` resolves; scoped
  // mode keeps the per-file `--batch`. Both share the same stdin/stdout protocol.
  const args = global ? ["--build"] : ["--batch"]
  args.push(...layer)
  if (dev) args.push("--dev")
  if (global) {
    args.push("--src-dir", global.srcDir)
    for (const d of global.extraSrcDirs) args.push("--src-dir", d)
    args.push("--manifest-out", global.manifestOut)
    // Theme sync in the same process, from the build's own lowering, before it emits.
    if (syncThemes) args.push("--sync-themes", syncThemes)
  }
  // A production build is one whole-tree build: one plan, short names, one sheet.
  if (!dev && whole) {
    args.push("--sheet-out", whole.sheetOut)
  }

  const child = execFile(binary, args)
  // Ignore stdin pipe errors: a binary that exits before reading its job list (a
  // fatal early error, or a stub) closes the pipe, making the write EPIPE. The
  // failure is already surfaced via exit code / stderr below.
  child.stdin?.on("error", () => {})
  let stdout = ""
  let stderr = ""
  child.stdout?.on("data", (chunk) => {
    stdout += chunk
  })
  child.stderr?.on("data", (chunk) => {
    stderr += chunk
  })
  const done = new Promise<number>((resolveDone, rejectDone) => {
    child.on("error", rejectDone)
    child.on("close", (code) => resolveDone(code ?? 0))
  })
  child.stdin?.end(stdin)
  const code = await done

  const result = readResults(stdout)

  // A non-zero exit is a catastrophic failure (fatal compiler error / unreadable
  // input) — no per-job line was emitted. Surface stderr against every job so the
  // caller reports it rather than silently treating the job as missing.
  if (code !== 0) {
    const msg = stderr.trim() || `compiler exited with code ${code}`
    for (const j of jobs) {
      if (!result.has(j.ccssFile)) result.set(j.ccssFile, { ok: false, error: msg })
    }
  }
  return result
}
