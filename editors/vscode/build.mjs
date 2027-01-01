// Bundles the extension, its language client included, into the one file VS Code loads. With
// `--package`, as vsce runs it, that file is minified, and the licences go beside it: the
// repository's, and those of the packages in the bundle.
import { copyFileSync, readFileSync, readdirSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { build } from "esbuild"

const packaged = process.argv.includes("--package")

const { metafile } = await build({
  entryPoints: ["src/extension.ts"],
  outfile: "dist/extension.js",
  bundle: true,
  metafile: true,
  minify: packaged,
  platform: "node",
  // CommonJS: it's what every VS Code since the `engines` one loads. @ccss-lang/compiler is a module,
  // and reads its own URL.
  format: "cjs",
  target: "node20",
  define: { "import.meta.url": "moduleUrl" },
  banner: { js: 'const moduleUrl = require("node:url").pathToFileURL(__filename).href;' },
  external: ["vscode"],
})

if (packaged) {
  copyFileSync("../../LICENSE", "LICENSE")
  const packages = new Set(Object.keys(metafile.inputs).flatMap((file) => file.match(/^.*node_modules\/(?:@[^/]+\/)?[^/]+/) ?? []))
  const licences = [...packages].map((dir) => {
    const { name, version } = JSON.parse(readFileSync(join(dir, "package.json"), "utf8"))
    const file = readdirSync(dir).find((file) => /^licen[cs]e/i.test(file))
    if (!file) throw new Error(`${name} ${version} has no licence file`)
    return `${name} ${version}\n\n${readFileSync(join(dir, file), "utf8").trim()}\n`
  })
  writeFileSync("dist/LICENSES.txt", licences.sort().join(`\n${"-".repeat(80)}\n\n`))
}
