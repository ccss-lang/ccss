// What the last build made of each file (`manifest.json`), and what a new one changed.

import { mkdirSync, readFileSync } from "node:fs"
import { resolve } from "node:path"
import { valueExportNames, type ArtifactPaths } from "./artifacts.js"
import { readIfExists, sha1, writeAtomic } from "./files.js"
import type { Project } from "./project.js"

interface CacheEntry {
  sourceHash: string
  /**
   * Hash of the *value* export name set only (the `export declare const` idents).
   * Distinguishes a binding-graph change (a class added/removed, which importers
   * destructure and which therefore requires a full reload) from a type-only or
   * value-only change (a variant option added, a CSS value tweaked), which can be
   * applied with granular HMR. See {@link exportSignature}.
   */
  exportsHash: string
  tsHash: string
  utilitiesHash: string
  /**
   * The warnings the file's last compile gave, said by a `buildStart` that finds it cached as a
   * cold one says them. Without them, a dev server started warm would say the whole tree's at its
   * first save (see `sayWarnings`).
   */
  warnings?: string[]
  /** What composing left out of the file's class lists, in a production build. */
  leftOut?: LeftOut
}

/** Composed declarations a later one in their list overrides, so production leaves them out. */
export interface LeftOut {
  declarations: number
  /** Minified. */
  bytes: number
}

export interface CacheEntries {
  [file: string]: CacheEntry
}

/**
 * Bump whenever the manifest schema changes so an on-disk manifest written by an
 * older plugin is discarded rather than misread.
 */
const MANIFEST_VERSION = 2

interface ManifestFile {
  version: number
  /**
   * The {@link Cache}'s fingerprint: the compiler binary's ({@link binaryFingerprint}), with the
   * rest that changes what every file compiles to. Where it differs, every file is compiled
   * again, though no source has changed.
   */
  binaryFingerprint: string
  entries: CacheEntries
}

/**
 * Load the cache entries, if they're good for `fingerprint`.
 *
 * Returns an empty set — forcing a full recompile — when the on-disk manifest is
 * missing, malformed, or written with a different {@link MANIFEST_VERSION} or fingerprint.
 */
function readManifest(cacheDir: string, fingerprint: string): CacheEntries {
  try {
    const raw = JSON.parse(
      readFileSync(resolve(cacheDir, "manifest.json"), "utf-8"),
    ) as Partial<ManifestFile>
    if (raw.version !== MANIFEST_VERSION) return {}
    if (raw.binaryFingerprint !== fingerprint) return {}
    return raw.entries ?? {}
  } catch {
    return {}
  }
}

function writeManifest(cacheDir: string, fingerprint: string, entries: CacheEntries): void {
  mkdirSync(cacheDir, { recursive: true })
  const manifest: ManifestFile = {
    version: MANIFEST_VERSION,
    binaryFingerprint: fingerprint,
    entries,
  }
  writeAtomic(resolve(cacheDir, "manifest.json"), JSON.stringify(manifest, null, 2))
}

/** The content hashes derived from a freshly compiled file's artifacts. */
interface ArtifactHashes {
  exportsHash: string
  tsHash: string
  utilitiesHash: string
}

/**
 * Hash of a `.d.ts`'s value export names, sorted for stability.
 *
 * A change to this hash means a binding was added or removed (e.g. a whole CCSS
 * class, or a static↔variant flip that adds/removes the `_def` object), which
 * requires a full reload; an unchanged hash means importers' bindings are intact
 * and granular HMR is safe.
 */
function exportSignature(dts: string): string {
  return sha1([...valueExportNames(dts)].sort().join(","))
}

/** Read a file's emitted artifacts back and derive its hashes. */
export function artifactHashes(p: ArtifactPaths): ArtifactHashes {
  const dts = readIfExists(p.dts) ?? ""
  return {
    exportsHash: exportSignature(dts),
    tsHash: sha1(readIfExists(p.ts) ?? ""),
    utilitiesHash: sha1(readIfExists(p.utilities) ?? ""),
  }
}

interface CompileResult {
  /** True when the set of *value* exports changed — requires a full page reload. */
  exportNamesChanged: boolean
  /** True when the TS module content changed. */
  tsChanged: boolean
  /** True when the CSS utility content changed. */
  cssChanged: boolean
}

/**
 * Diff freshly emitted artifacts against a previous cache entry, producing the
 * HMR-relevant change summary and the new cache entry. The caller stores the entry and syncs the
 * `.ccss.d.ts`.
 */
export function diffArtifacts(
  sourceHash: string,
  cached: CacheEntry | undefined,
  hashes: ArtifactHashes,
): { result: CompileResult; entry: CacheEntry } {
  return {
    result: {
      exportNamesChanged: cached?.exportsHash !== hashes.exportsHash,
      tsChanged: cached?.tsHash !== hashes.tsHash,
      cssChanged: cached?.utilitiesHash !== hashes.utilitiesHash,
    },
    entry: { sourceHash, ...hashes },
  }
}

/**
 * The project's cache: its entries, and the fingerprint they're good for. That's the compiler and
 * all that changes what every file compiles to: with any of it new, every file is compiled again.
 */
export class Cache {
  entries: CacheEntries = {}
  private settings = ""
  private references = ""
  private uses = ""

  /** `compiler` is the binary's fingerprint, with what the plugin's options have it do. */
  constructor(
    private readonly project: Project,
    private readonly compiler: string,
  ) {}

  private get fingerprint(): string {
    return this.compiler + this.settings + this.references + this.uses
  }

  /** Take in `ccss.json`'s `prefix` and `inline`, once the project's root is known. */
  configure(): void {
    this.settings = ""
    for (const key of ["prefix", "inline"] as const) {
      const value = this.project.readSetting(key)
      if (value !== undefined) this.settings += ` ${key}=${JSON.stringify(value)}`
    }
    this.references = ""
    this.uses = ""
  }

  /** Take in `text`, the sheet a generator wrote for the compiler to read. */
  noteReferences(text: string): void {
    this.references = ` tailwind=${sha1(text)}`
  }

  /** Take in `uses`, the pairs of classes the app puts together: every file's layers can depend on them. */
  noteUses(uses: string): void {
    this.uses = uses ? ` uses=${sha1(uses)}` : ""
  }

  read(): void {
    this.entries = readManifest(this.project.cacheDir, this.fingerprint)
  }

  write(): void {
    writeManifest(this.project.cacheDir, this.fingerprint, this.entries)
  }
}
