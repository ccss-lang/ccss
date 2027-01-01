// What the plugin takes and what it exposes: the package's public types.

import type { Diagnostic } from "./diagnostics.js"

export interface CCSSOptions {
  /**
   * Path to the `ccss` compiler binary.
   *
   * Resolution order (first match wins):
   *   1. This option, a path or the name of a command on `PATH`
   *   2. `CCSS_BINARY` environment variable, likewise
   *   3. The binary installed with the `@ccss-lang/compiler` package for this platform
   *   4. Workspace-relative release build (`../../target/release/ccss`)
   *   5. Workspace-relative debug build (`../../target/debug/ccss`)
   *   6. A native `ccss` executable on `PATH` (not the `@ccss-lang/compiler` package's launcher)
   *
   * The binary must be this plugin's version (`ccss --version`, checked once at
   * startup). In the ccss repository, build it with `cargo build --release`: the release
   * build is ~3x faster and ~10x smaller than the debug build.
   */
  binary?: string

  /**
   * Directory where generated artifacts are cached.
   * All `.ts`, `.d.ts`, and `.utilities.css` outputs land here (in dev, in its `dev/`), keyed by
   * the source file's path relative to the Vite root; the declarations an app reads, in its
   * `types/`.
   *
   * Default: `<root>/node_modules/.cache/vite-plugin-ccss`
   *
   * It can be outside the project root: the plugin adds it to Vite's `server.fs.allow`, so the
   * dev server can serve the CSS in it.
   */
  cacheDir?: string

  /**
   * Source directory scanned for `.ccss` files during `buildStart`.
   * Default: `<root>/src`
   */
  srcDir?: string

  /**
   * Emit `[ccss]` debug lines to stdout.
   * Default: false
   */
  debug?: boolean

  /**
   * Use a long-lived `ccss --daemon` process in dev (global mode) so an edit
   * re-lowers only the changed file instead of re-parsing the whole tree — the win
   * grows with project size. Falls back to one-shot `--build` automatically if the
   * daemon fails, so toggling it only affects performance, not correctness; a daemon
   * that fails before its first answer isn't tried again.
   *
   * Default: true. Set `false` to build each save with a one-shot `--build`.
   */
  daemon?: boolean

  /**
   * The app's cascade layer, which ccss names first in every `@layer` statement it writes, in
   * dev and production: what an app puts in it (resets, a library's sheet, CSS not yet written
   * in ccss) sits under every ccss rule whichever sheet loads first. Unlayered CSS beats every
   * layer, ccss's included. Default `"base"`; `false` names none, for an app whose own `base`
   * means something else.
   */
  appLayer?: string | false

  /**
   * More folders whose `.ccss` files join the whole-tree compile beside {@link srcDir}: a
   * monorepo package, a component library in `node_modules`. A production build names classes
   * short only in the files it compiles together before the first module loads; a `.ccss` file
   * outside these folders is compiled alone, with long names, and named in a warning.
   */
  extraSrcDirs?: string[]

  /**
   * How each theme axis starts, by axis, so that the page's first frame has its theme: the CSS of
   * the variants named here goes in the page's main CSS, and a script in its `<head>` picks one
   * before anything is painted. An axis left out has no theme until `theme.apply` sets one.
   *
   * The plugin puts the script in Vite's HTML pages. An app that writes its own HTML puts
   * `themeScript`, of `virtual:ccss-themes`, there.
   */
  themes?: Record<string, ThemeStart>
}

/**
 * The variant an axis starts in: the one stored under `storageKey`, if there still is one of that
 * name, else `light` or `dark`, as the visitor's `prefers-color-scheme` has it, else `default`.
 */
export interface ThemeStart {
  default: string
  light?: string
  dark?: string
  /** The `localStorage` key `theme.apply` stores the choice under. Without one it isn't stored. */
  storageKey?: string
}

/**
 * The plugin's `api` field, for tools that run without Vite: the `ccss-types` and `ccss-check`
 * bins find the plugin in the project's `vite.config` and call it.
 */
export interface CCSSPluginApi {
  /**
   * Compile every `.ccss` file under `srcDir` and write every declaration
   * (`types/<rel>/<stem>.ccss.d.ts` + `types/ccss-themes.d.ts`) without running
   * Vite. Equivalent to what `vite build`'s `buildStart` does for types, so a
   * fresh checkout (empty cache) typechecks without a build or dev run first.
   * Rejects with the compiler's message when a file fails to compile.
   */
  generateTypes(root?: string): Promise<void>
  /**
   * Compile every `.ccss` file and return all that's wrong, where {@link generateTypes} stops at
   * the first file that fails, and the theme files theme sync would rewrite, which it leaves as
   * they are. Writes the declarations of the files that compile. For the `ccss-check` bin.
   *
   * `find` gives the file of an import that isn't a relative path, as the app's bundler does. Without
   * it, a class or a component imported by one is unknown, and its order isn't checked.
   */
  check(root?: string, find?: (source: string, from: string) => Promise<string | undefined>): Promise<Checked>
}

/** What {@link CCSSPluginApi.check} found. */
export interface Checked {
  /** How many `.ccss` files the project has. */
  files: number
  errors: Problem[]
  warnings: Problem[]
  /** Where the app puts two classes in an order the build can't keep; not looked for when there are errors. */
  misordered: Problem[]
  /** The theme files theme sync would rewrite; not looked for when there are errors. */
  outOfDate: string[]
}

/** An error or a warning, at its place if it has one: a {@link Diagnostic} that may have no file. */
export type Problem = Omit<Diagnostic, "file"> & { file?: string }
