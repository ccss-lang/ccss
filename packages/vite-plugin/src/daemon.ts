// The compiler kept running, for dev.

import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process"
import { mkdirSync } from "node:fs"
import { binaryFingerprint } from "./binary.js"
import { readResults, type BatchJob, type BatchResult } from "./compile.js"

/**
 * How long the daemon's first request may go unanswered: the whole tree, cold. On a 4-core ARM
 * board (an Orange Pi Zero 3), a whole-tree request takes about 1.5 s.
 */
const DAEMON_FIRST_MS = 60_000

/** How long a later request may: this, or five times the slowest answer so far, if longer. */
const DAEMON_HUNG_MS = 10_000

/** A daemon request that went unanswered for `ms`: the daemon is taken for hung, and killed. */
class DaemonHung extends Error {
  constructor(readonly ms: number) {
    super(`ccss daemon didn't answer in ${(ms / 1000).toFixed(0)} s`)
  }
}

/**
 * A long-lived `ccss --daemon` process for dev: it keeps the project's lowered IR
 * in memory and re-lowers only changed files per request, so a save of one file in a
 * large tree doesn't parse the rest again. Produces the same {@link BatchResult}
 * as {@link compileBatch} (OK = written, SKIP = unchanged).
 *
 * Robustness: requests are serialized; the child is respawned when it dies or when
 * the compiler binary's fingerprint changes (a rebuild). A request unanswered past its
 * time limit ({@link DAEMON_FIRST_MS}, {@link DAEMON_HUNG_MS}) kills the child. If a request
 * fails, the caller (`Compiler.build`) falls back to a one-shot `--build`.
 */
export class CompilerDaemon {
  private readonly args: string[]
  private child: ChildProcessWithoutNullStreams | null = null
  private spawnedFingerprint = ""
  private buf = ""
  /** The pending request, and the child it was sent to. */
  private waiter: { resolve: (s: string) => void; reject: (e: Error) => void; child: ChildProcessWithoutNullStreams } | null =
    null
  /** Serializes requests — the protocol streams one response at a time. */
  private chain: Promise<unknown> = Promise.resolve()
  /** Whether any request has been answered: a daemon that fails before one can't serve. */
  answered = false
  /** The slowest answer so far, ms. */
  private slowest = 0

  constructor(
    private readonly binary: string,
    srcDir: string,
    manifestOut: string,
    dev: boolean,
    layer: string[] = [],
  ) {
    this.args = ["--daemon", "--src-dir", srcDir, "--manifest-out", manifestOut, ...layer]
    if (dev) this.args.push("--dev")
  }

  /** (Re)spawn the child if absent, dead, or built by a different binary. */
  private ensure(): void {
    const fp = binaryFingerprint(this.binary)
    if (this.child && this.child.exitCode === null && this.spawnedFingerprint === fp) return
    this.killChild()
    const child = spawn(this.binary, this.args, { stdio: ["pipe", "pipe", "pipe"] })
    child.unref() // don't keep the parent process alive solely for the daemon
    this.spawnedFingerprint = fp
    this.buf = ""
    child.stdout.setEncoding("utf-8")
    child.stdout.on("data", (chunk: string) => {
      if (this.child !== child) return // a child replaced or killed: its late output isn't an answer
      this.buf += chunk
      this.tryComplete()
    })
    const fail = (e: Error) => {
      if (this.child === child) this.child = null
      const w = this.waiter
      if (w?.child !== child) return
      this.waiter = null
      w.reject(e)
    }
    // Its stderr, drained (a full pipe would stall it); the last line says why it exited.
    let stderr = ""
    child.stderr.setEncoding("utf-8")
    child.stderr.on("data", (chunk: string) => (stderr = (stderr + chunk).slice(-1000)))
    child.on("exit", (code, signal) => {
      const last = stderr.trim().split("\n").pop()
      fail(new Error(`ccss daemon exited (${signal ?? `code ${code}`})${last ? `: ${last}` : ""}`))
    })
    child.on("error", (e) => fail(e))
    child.stdin.on("error", () => {}) // EPIPE if the child dies mid-write
    this.child = child
  }

  /** Resolve the pending request once a complete `DONE`-terminated block arrives. */
  private tryComplete(): void {
    if (!this.waiter) return
    let start = 0
    while (true) {
      const nl = this.buf.indexOf("\n", start)
      if (nl < 0) return
      if (this.buf.slice(start, nl) === "DONE") {
        const resp = this.buf.slice(0, start)
        this.buf = this.buf.slice(nl + 1)
        const w = this.waiter
        this.waiter = null
        this.answered = true
        w.resolve(resp)
        return
      }
      start = nl + 1
    }
  }

  private killChild(signal: NodeJS.Signals = "SIGTERM"): void {
    if (this.child) {
      try {
        this.child.kill(signal)
      } catch {
        /* already gone */
      }
      this.child = null
    }
  }

  /**
   * Build `jobs` via the daemon. Each call is queued behind the previous. With `syncThemes` (a
   * `ccss.json`), the build syncs themes first, as `--build --sync-themes`.
   */
  async build(jobs: BatchJob[], syncThemes?: string, uses: string[] = []): Promise<BatchResult> {
    const run = this.chain.then(() => this.requestOnce(jobs, syncThemes, uses))
    // Keep the chain alive regardless of this request's outcome.
    this.chain = run.then(
      () => undefined,
      () => undefined,
    )
    const stdout = await run
    return readResults(stdout)
  }

  private requestOnce(jobs: BatchJob[], syncThemes: string | undefined, uses: string[]): Promise<string> {
    for (const { paths } of jobs) mkdirSync(paths.dir, { recursive: true })
    this.ensure()
    const sync = syncThemes ? `SYNC\t${syncThemes}\n` : ""
    const input = sync + uses.map((u) => `USE\t${u}\n`).join("") + jobs.map((j) => `${j.ccssFile}\t${j.paths.dir}`).join("\n") + "\nEND\n"
    const child = this.child!
    const limit = this.answered ? Math.max(DAEMON_HUNG_MS, 5 * this.slowest) : DAEMON_FIRST_MS
    const t0 = performance.now()
    return new Promise<string>((resolve, reject) => {
      const timer = setTimeout(() => {
        if (this.waiter?.child !== child) return
        this.waiter = null
        if (this.child === child) this.killChild("SIGKILL")
        reject(new DaemonHung(limit))
      }, limit)
      timer.unref()
      this.waiter = {
        resolve: (s) => {
          clearTimeout(timer)
          this.slowest = Math.max(this.slowest, performance.now() - t0)
          resolve(s)
        },
        reject: (e) => {
          clearTimeout(timer)
          reject(e)
        },
        child,
      }
      child.stdin.write(input)
    })
  }

  dispose(): void {
    if (this.child) {
      try {
        this.child.stdin.write("QUIT\n")
      } catch {
        /* ignore */
      }
    }
    this.killChild()
  }
}
