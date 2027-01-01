// The `configureServer` hook: `.ccss` files added or removed while the dev server is running.
// A change to one is a hot update.

import { existsSync, unlinkSync } from "node:fs"
import type { ViteDevServer } from "vite"
import type { Parts } from "./parts.js"

export function watch({ project, messages, cache, tailwind, order }: Parts, server: ViteDevServer): void {
  project.server = server
  server.watcher.add("**/*.ccss")
  if (tailwind.sheets) server.watcher.add(tailwind.sheets.generator.entry)
  order.listen(server)
  const isOurs = (file: string) => file.endsWith(".ccss") && !file.startsWith(project.cacheDir)

  server.watcher.on("add", (file) => {
    order.noteMoved(file)
    if (!isOurs(file)) return
    messages.log(`watcher add: ${file}`)
    // Invalidate any stale module entry so load() triggers fresh compile.
    const mod = server.moduleGraph.getModuleById(file)
    if (mod) server.moduleGraph.invalidateModule(mod)
  })

  server.watcher.on("unlink", (file) => {
    order.noteMoved(file)
    if (!isOurs(file)) return
    messages.log(`watcher unlink: ${file}`)
    const dest = project.paths(file).dtsDest
    if (existsSync(dest)) {
      try {
        unlinkSync(dest)
      } catch {
        /* best-effort */
      }
    }
    delete cache.entries[file]
    cache.write()
  })
}
