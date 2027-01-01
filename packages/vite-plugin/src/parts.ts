// The plugin's parts, one of each for each `ccss()`: what a hook works with.

import type { ResolvedConfig } from "vite"
import { binaryFingerprint } from "./binary.js"
import { Cache } from "./cache.js"
import { ClassOrder } from "./class-order.js"
import { Compiler } from "./compiler.js"
import { Messages } from "./messages.js"
import type { CCSSOptions } from "./options.js"
import { ProjectThemes } from "./project-themes.js"
import { Project } from "./project.js"
import { TailwindSheets } from "./tailwind-sheets.js"
import { ThemeSync } from "./theme-sync.js"

export interface Parts {
  project: Project
  messages: Messages
  compiler: Compiler
  cache: Cache
  sync: ThemeSync
  themes: ProjectThemes
  tailwind: TailwindSheets
  order: ClassOrder
}

export function createParts(options: CCSSOptions): Parts {
  const project = new Project(options)
  const messages = new Messages(project)
  const compiler = new Compiler(options, project, messages)
  // An app layer changes what every file compiles to, as another compiler does.
  const layer = options.appLayer === undefined ? "" : ` appLayer=${options.appLayer}`
  const cache = new Cache(project, binaryFingerprint(compiler.binary) + layer)
  const sync = new ThemeSync(project, compiler, messages)
  return {
    project,
    messages,
    compiler,
    cache,
    sync,
    themes: new ProjectThemes(options.themes ?? {}, project, sync),
    tailwind: new TailwindSheets(options.appLayer, project, cache, messages),
    order: new ClassOrder(project, compiler, cache, messages),
  }
}

/** Take the config Vite resolved: the `configResolved` hook. */
export function configureParts({ project, cache, tailwind, order }: Parts, config: ResolvedConfig): void {
  project.configure(config)
  cache.configure()
  tailwind.configure()
  order.configure()
}
