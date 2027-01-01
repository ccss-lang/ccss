#!/usr/bin/env bash
# The packed tarballs, as a stranger installs them: packs every ccss package (or takes packed
# ones), checks what each tarball holds and what its manifest says, then installs them into a
# copy of examples/vite (the app the README points at) outside the workspace, once with npm and
# once with pnpm, and builds it, serves it and typechecks it, with CCSS_BINARY unset and no
# `ccss` on PATH. Fails on the first miss.
#
# No install asks the registry for a ccss name: the app's overrides send `@ccss-lang/compiler`,
# `@ccss-lang/compiler-*`, `@ccss-lang/vite-plugin` and `@ccss-lang/codemirror` to the
# tarballs (a platform package this machine has no binary for, to a stub with the same os and
# cpu). Each install's registry is tools/registry-guard.mjs, which forwards to the real one and
# refuses a ccss name itself, so a lookup of one fails the install without leaving the machine;
# the check also fails if the guard logged one, or if the lockfile shows a ccss package from
# anywhere but these tarballs. The app also loads @ccss-lang/codemirror in Node and parses a
# rule with it.
#
# usage: tools/tarball-check.sh [--binary <ccss>] [--also <platform>] [--tarballs <dir>] [--keep]
#   --binary    the binary to pack for this machine's platform. Default: a release build made
#               here as the release workflow makes one (on Linux, linked against glibc 2.17's
#               symbol versions with cargo-zigbuild), its source paths remapped. For this check
#               only: release binaries are CI's.
#   --also      pack this platform's package too, from a release build made here (Linux, the
#               other architecture: zig cross-links it), to check it with --tarballs where it runs
#   --tarballs  check these tarballs instead of packing (the release workflow's, every platform's)
#   --keep      keep the scratch directory
set -euo pipefail

REPO=$(cd "$(dirname "$0")/.." && pwd)
BINARY=
ALSO=
TARBALLS=
KEEP=
while [ $# -gt 0 ]; do
  case "$1" in
    --binary) BINARY=$(cd "$(dirname "$2")" && pwd)/$(basename "$2"); shift 2 ;;
    --also) ALSO="$ALSO $2"; shift 2 ;;
    --tarballs) TARBALLS=$(cd "$2" && pwd); shift 2 ;;
    --keep) KEEP=1; shift ;;
    *) echo "tarball-check: unknown argument $1" >&2; exit 2 ;;
  esac
done

WORK=$(mktemp -d "${TMPDIR:-/tmp}/ccss-tarballs.XXXXXX")
# Its real path, as npm and pnpm name it: on macOS, TMPDIR ends in a slash and is reached through
# a link.
WORK=$(cd "$WORK" && pwd -P)
GUARD=
cleanup() {
  [ -z "$GUARD" ] || kill "$GUARD" 2>/dev/null || true
  [ -n "$KEEP" ] || rm -rf "$WORK"
}
trap cleanup EXIT
[ -z "$KEEP" ] || echo "scratch: $WORK"
fail() { echo "tarball-check: FAIL: $*" >&2; exit 1; }
step() { echo; echo "== $*"; }

VERSION=$(node -p "require('$REPO/packages/ccss/package.json').version")
HOST=$(node --input-type=module -e "import('$REPO/packages/ccss/index.js').then((m) => console.log(m.platform()))")
PLATFORMS="linux-x64-gnu linux-arm64-gnu darwin-x64 darwin-arm64"
case " $PLATFORMS " in *" $HOST "*) ;; *) fail "this machine ($HOST) isn't a platform ccss ships for" ;; esac
echo "machine: $(uname -sm), $HOST; node $(node --version), npm $(npm --version), pnpm $(pnpm --version); ccss $VERSION"

# ── pack ─────────────────────────────────────────────────────────────────────────
if [ -z "$TARBALLS" ]; then
  TARBALLS=$WORK/tarballs
  mkdir -p "$TARBALLS"
  if [ -z "$BINARY" ]; then
    step "release build, source paths remapped"
    BINARY=$("$REPO/tools/release-build.sh" "$HOST" "$REPO/target/pack")
  fi
  given=("$HOST=$BINARY")
  for p in $ALSO; do given+=("$p=$("$REPO/tools/release-build.sh" "$p" "$REPO/target/pack")"); done
  step "pack"
  "$REPO/tools/pack.sh" "$TARBALLS" "${given[@]}" | sed 's/^/  /'
fi
tgz() { # the tarball of package $1
  local f
  f=$TARBALLS/$(echo "$1" | sed 's/^@//; s#/#-#')-$VERSION.tgz
  [ -f "$f" ] || return 1
  echo "$f"
}
for name in @ccss-lang/runtime @ccss-lang/codemirror @ccss-lang/vite-plugin @ccss-lang/compiler \
    "@ccss-lang/compiler-$HOST"; do
  tgz "$name" >/dev/null || fail "no tarball for $name in $TARBALLS"
done

# ── what each tarball holds ──────────────────────────────────────────────────────
step "tarballs"
for f in "$TARBALLS"/*.tgz; do
  echo "$(basename "$f"): $(wc -c < "$f" | tr -d ' ') bytes"
  tar tvzf "$f" | sed 's/^/    /'
done
if ! node --input-type=module - "$TARBALLS" "$VERSION" <<'EOF'
// Each packed manifest, as the packer left it: nothing from the workspace, every path it names in
// the tarball, the JS packages pointing into dist/, and the exact version between ccss packages.
import { execFileSync } from "node:child_process"
import { readdirSync } from "node:fs"
import { join } from "node:path"
const [dir, version] = process.argv.slice(2)
const misses = []
const miss = (what) => misses.push(what)
const platforms = ["linux-x64-gnu", "linux-arm64-gnu", "darwin-x64", "darwin-arm64"]
for (const f of readdirSync(dir).filter((f) => f.endsWith(".tgz"))) {
  const tar = join(dir, f)
  const files = execFileSync("tar", ["tzf", tar], { encoding: "utf-8" }).split("\n").filter(Boolean)
  const m = JSON.parse(execFileSync("tar", ["-xzOf", tar, "package/package.json"], { encoding: "utf-8" }))
  const at = `${m.name} (${f})`
  for (const file of files) {
    if (/^package\/(src|test|tests|tools|docs|notes)\//.test(file) || /\.(map|test\.[jt]s)$/.test(file)) miss(`${at} ships ${file}`)
  }
  if (!files.includes("package/LICENSE")) miss(`${at} has no LICENSE`)
  for (const field of ["dependencies", "optionalDependencies", "peerDependencies", "devDependencies"]) {
    for (const [dep, spec] of Object.entries(m[field] ?? {})) if (spec.startsWith("workspace:")) miss(`${at} ${field}.${dep} is ${spec}`)
  }
  // every file the manifest names is in the tarball
  const named = []
  const walk = (v) => (typeof v === "string" ? named.push(v) : v && typeof v === "object" && Object.values(v).forEach(walk))
  walk(m.main), walk(m.types), walk(m.exports), walk(m.bin)
  for (const p of named) if (!files.includes(`package/${p.replace(/^\.\//, "")}`)) miss(`${at} names ${p}, which it doesn't hold`)
  if (["@ccss-lang/runtime", "@ccss-lang/codemirror"].includes(m.name)) {
    for (const p of named) if (!p.startsWith("./dist/")) miss(`${at} points at ${p}, outside dist/`)
  }
  if (m.name === "@ccss-lang/vite-plugin") {
    for (const p of named) if (!p.startsWith("./dist/") && p !== "./client.d.ts") miss(`${at} points at ${p}, outside dist/`)
    const ccss = m.dependencies?.["@ccss-lang/compiler"]
    if (ccss !== version) miss(`${at} depends on @ccss-lang/compiler ${ccss}, not ${version}`)
    if (m.peerDependencies?.["@ccss-lang/runtime"] !== version) miss(`${at} peers @ccss-lang/runtime ${m.peerDependencies?.["@ccss-lang/runtime"]}, not ${version}`)
  }
  if (m.name === "@ccss-lang/compiler") {
    const want = Object.fromEntries(platforms.map((p) => [`@ccss-lang/compiler-${p}`, version]))
    if (JSON.stringify(m.optionalDependencies) !== JSON.stringify(want)) miss(`${at} optionalDependencies are ${JSON.stringify(m.optionalDependencies)}`)
  }
  if (platforms.some((p) => m.name === `@ccss-lang/compiler-${p}`)) {
    const line = execFileSync("tar", ["tvzf", tar, "package/bin/ccss"], { encoding: "utf-8" })
    if (!/^-rwx/.test(line)) miss(`${at} bin/ccss isn't executable: ${line.trim()}`)
  }
}
if (misses.length) {
  console.error(misses.map((x) => `  ${x}`).join("\n"))
  process.exit(1)
}
console.log("manifests: no workspace specs, every named file held, dist/ only, exact versions between packages")
EOF
then
  fail "a packed manifest (above)"
fi

# The README quotes the example: each code block after an `<!-- examples/vite/<file> -->` line
# must be in that file as written, so the quick start can't drift from the app checked below.
if ! node - "$REPO" <<'EOF'
const fs = require("fs")
const path = require("path")
const [repo] = process.argv.slice(2)
const readme = fs.readFileSync(path.join(repo, "README.md"), "utf-8")
let n = 0
const misses = []
for (const m of readme.matchAll(/^<!-- (examples\/vite\/[^ ]+) -->\n```[a-z]*\n([\s\S]*?)```$/gm)) {
  n++
  if (!fs.readFileSync(path.join(repo, m[1]), "utf-8").includes(m[2])) misses.push(`  ${m[1]}:\n${m[2]}`)
}
if (misses.length || n === 0) console.error(n ? misses.join("\n") : "  no marked excerpt in README.md"), process.exit(1)
console.log(`README: ${n} excerpts of examples/vite, each as the file has it`)
EOF
then
  fail "the README quotes examples/vite as it isn't (above)"
fi

step "this machine's binary"
mkdir -p "$WORK/platform"
tar -xz -C "$WORK/platform" -f "$(tgz "@ccss-lang/compiler-$HOST")"
BIN=$WORK/platform/package/bin/ccss
"$BIN" --version | grep -qx "ccss $VERSION" || fail "$BIN --version says $("$BIN" --version), not ccss $VERSION"
if grep -a -q -E '/home/|/Users/' "$BIN"; then
  fail "the binary holds a home directory's path: $(grep -a -o -E '/(home|Users)/[^/ ]+/' "$BIN" | sort -u | head -3 | tr '\n' ' ')"
fi
echo "ccss --version: ccss $VERSION; no /home/ or /Users/ path in it"
if [ "${HOST%%-*}" = linux ]; then
  NEEDS=$(objdump -T "$BIN" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1)
  STATED=GLIBC_$(node --input-type=module -e "import('$REPO/packages/ccss/index.js').then((m) => console.log(m.GLIBC_FLOOR))")
  [ "$(printf '%s\n%s\n' "$NEEDS" "$STATED" | sort -V | tail -1)" = "$STATED" ] ||
    fail "the binary references $NEEDS, above the floor packages/ccss/index.js states ($STATED)"
  echo "glibc: the highest version the binary references is $NEEDS, within the stated floor $STATED"
fi

# ── a fresh app ──────────────────────────────────────────────────────────────────
# The registry the installs use (taken before PATH changes): the guard, in front of the real one.
UPSTREAM=$(npm config get registry)
node "$REPO/tools/registry-guard.mjs" "$UPSTREAM" "$WORK/registry.log" "$WORK/registry.port" &
GUARD=$!
for _ in $(seq 100); do [ -s "$WORK/registry.port" ] && break; sleep 0.1; done
[ -s "$WORK/registry.port" ] || fail "tools/registry-guard.mjs didn't start"
REGISTRY=http://127.0.0.1:$(cat "$WORK/registry.port")/
unset npm_config_registry NPM_CONFIG_REGISTRY
# PATH without any directory holding a `ccss`, and no CCSS_BINARY: only the install can supply it.
CLEAN_PATH=
IFS=: read -r -a dirs <<< "$PATH"
for d in "${dirs[@]}"; do [ -n "$d" ] && [ ! -e "$d/ccss" ] && CLEAN_PATH=${CLEAN_PATH:+$CLEAN_PATH:}$d; done
export PATH=$CLEAN_PATH
unset CCSS_BINARY
! command -v ccss >/dev/null || fail "ccss is still on PATH"

# Stubs for the platform packages this machine has no binary for (when not every platform's
# tarball is here): the same name, version, os and cpu, so an install skips them as it would the
# real ones, without asking the registry.
for p in $PLATFORMS; do
  tgz "@ccss-lang/compiler-$p" >/dev/null && continue
  mkdir -p "$WORK/stubs/$p/package"
  node -e "
    const [os, cpu] = '$p'.split('-')
    require('fs').writeFileSync('$WORK/stubs/$p/package/package.json', JSON.stringify({ name: '@ccss-lang/compiler-$p', version: '$VERSION', os: [os], cpu: [cpu] }))"
  tar czf "$WORK/stubs/ccss-lang-compiler-$p-$VERSION.tgz" -C "$WORK/stubs/$p" package
done
spec() { # where the app takes package $1 from
  local f
  f=$(tgz "$1") || f=$WORK/stubs/$(echo "$1" | sed 's/^@//; s#/#-#')-$VERSION.tgz
  echo "file:$f"
}

make_app() { # $1: npm or pnpm: a copy of examples/vite in $WORK/app-$1, and the check's own parts
  local app=$WORK/app-$1
  mkdir -p "$app"
  (cd "$REPO/examples/vite" && tar cf - --exclude=node_modules --exclude=dist .) | (cd "$app" && tar xf -)
  # The check's own module, beside the example's: an import through an `@/` alias (its types
  # from the mirror as the alias's second `paths` target), and the types held to the files' own
  # (an @ts-expect-error fails the typecheck when its line typechecks). main.ts imports it, so
  # the build and the dev server take it too.
  cat > "$app/src/check.ts" <<'TS'
import { theme } from "virtual:ccss-themes"
import { buttonStyles } from "./button.ccss"
import { cardStyles } from "@/card.ccss"

export const checked: string[] = [cardStyles]
// @ts-expect-error: "loud" isn't one of the button's intents
buttonStyles({ intent: "loud" })
// @ts-expect-error: "sepia" isn't one of the palette's variants
void theme.apply("palette", "sepia")
TS
  printf '\nimport "./check"\n' >> "$app/src/main.ts"
  cat > "$app/vite.check.config.ts" <<'TS'
import { fileURLToPath } from "node:url"
import { mergeConfig } from "vite"
import config from "./vite.config"

export default mergeConfig(config, {
  resolve: { alias: [{ find: /^@\//, replacement: fileURLToPath(new URL("./src/", import.meta.url)) }] },
})
TS
  cat > "$app/lang.mjs" <<'JS'
// @ccss-lang/codemirror as an editor loads it: its language, and a rule with a variant parsed by it.
import { ccss, ccssLanguage } from "@ccss-lang/codemirror"
const source = ".button {\n  padding: 4px;\n  @variants {\n    intent {\n      danger { color: red; }\n    }\n  }\n}\n"
const tree = ccssLanguage.parser.parse(source)
const nodes = []
tree.iterate({ enter: (n) => void nodes.push(n.type.isError ? "⚠" : n.name) })
if (nodes.includes("⚠")) throw new Error(`a parse error in ${tree}`)
if (!nodes.includes("VariantsBlock")) throw new Error(`no VariantsBlock in ${tree}`)
ccss()
console.log(`  @ccss-lang/codemirror: parsed a rule with @variants (${nodes.length} nodes, no error); ccss() made its LanguageSupport`)
JS
  cat > "$app/serve.mjs" <<'JS'
// The dev server, over HTTP: the page, its modules, and each module they import that ccss
// serves (a .ccss module, the themes module), at the URL Vite rewrote it to. A 200 means Vite
// resolved every import in it. The button's module must import the runtime; the themes module
// must import the runtime's theme entry and load the palettes' CSS (one chunk per .ccss file).
import { createServer } from "vite"
const server = await createServer({ configFile: "vite.check.config.ts", logLevel: "error", server: { port: 0 } })
await server.listen()
const base = server.resolvedUrls.local[0]
const get = async (url) => {
  const res = await fetch(new URL(url, base))
  const body = await res.text()
  if (!res.ok) throw new Error(`${url}: ${res.status} ${body.slice(0, 400)}`)
  console.log(`  GET ${url}: ${res.status}, ${body.length} bytes`)
  return body
}
const imports = (body) => [...body.matchAll(/(?:\bfrom|\bimport\(?)\s*["']([^"']+)["']/g)].map((m) => m[1])
try {
  await get("/")
  const check = imports(await get("/src/check.ts"))
  if (!check.some((u) => /^\/src\/card\.ccss/.test(u))) throw new Error(`check.ts's @/card.ccss isn't /src/card.ccss: ${check.join(" ")}`)
  const entry = imports(await get("/src/main.ts")).concat(check)
  const ours = [...new Set(entry.filter((u) => /\.ccss|ccss-themes/.test(u)))]
  for (const name of ["button.ccss", "card.ccss", "ccss-themes"]) {
    if (!ours.some((u) => u.includes(name))) throw new Error(`main.ts and check.ts import no ${name}: ${entry.join(" ")}`)
  }
  for (const url of ours) {
    const body = await get(url)
    if (url.includes("button.ccss") && !/@ccss-lang[/_]runtime/.test(body)) throw new Error(`${url} doesn't import the runtime: ${body.slice(0, 400)}`)
    if (url.includes("ccss-themes")) {
      const runtime = imports(body).filter((u) => /@ccss-lang[/_]runtime/.test(u))
      const chunks = [...new Set(imports(body).filter((u) => u.includes("?inline")))]
      if (runtime.length !== 1 || chunks.length === 0) throw new Error(`${url} imports ${imports(body).join(" ")}`)
      for (const u of [...runtime, ...chunks]) await get(u)
    }
  }
} finally {
  await server.close()
}
JS
  local specs="{" sep=""
  for n in @ccss-lang/runtime @ccss-lang/codemirror @ccss-lang/vite-plugin @ccss-lang/compiler $(for p in $PLATFORMS; do echo "@ccss-lang/compiler-$p"; done); do
    specs+="$sep\"$n\": \"$(spec "$n")\""
    sep=", "
  done
  REGISTRY=$REGISTRY node - "$1" "$app" "$specs}" <<'EOF'
// The example's manifest with every ccss package taken from a tarball here (npm's overrides in
// package.json, pnpm's in pnpm-workspace.yaml), lang-ccss added, and a script that builds with
// the check's config; its tsconfig with the alias's paths; and an .npmrc naming the guard as
// the registry, and as the registry of the @ccss-lang scope and of @ccss.
const fs = require("fs")
const [pm, app, json] = process.argv.slice(2)
const specs = JSON.parse(json)
const pkg = JSON.parse(fs.readFileSync(`${app}/package.json`, "utf-8"))
for (const field of ["dependencies", "devDependencies"]) {
  for (const name of Object.keys(pkg[field] ?? {})) if (specs[name]) pkg[field][name] = specs[name]
}
pkg.dependencies["@ccss-lang/codemirror"] = specs["@ccss-lang/codemirror"]
pkg.dependencies["@codemirror/language"] = "^6.0.0"
pkg.scripts["check:build"] = "vite build --config vite.check.config.ts"
if (pm === "npm") pkg.overrides = specs
fs.writeFileSync(`${app}/package.json`, JSON.stringify(pkg, null, 2) + "\n")
const ts = JSON.parse(fs.readFileSync(`${app}/tsconfig.json`, "utf-8"))
ts.compilerOptions.paths = { "@/*": ["./src/*", "./node_modules/.cache/vite-plugin-ccss/types/*"] }
fs.writeFileSync(`${app}/tsconfig.json`, JSON.stringify(ts, null, 2) + "\n")
fs.writeFileSync(`${app}/.npmrc`, `registry=${process.env.REGISTRY}\n@ccss-lang:registry=${process.env.REGISTRY}\n@ccss:registry=${process.env.REGISTRY}\n`)
if (pm === "pnpm") {
  const lines = Object.entries(specs).map(([n, v]) => `  "${n}": "${v}"\n`)
  fs.writeFileSync(`${app}/pnpm-workspace.yaml`, `overrides:\n${lines.join("")}`)
}
EOF
}

check_app() { # $1: npm or pnpm
  local pm=$1 app=$WORK/app-$1
  make_app "$pm"
  cd "$app"
  step "$pm: install"
  : > "$WORK/registry.log"
  if [ "$pm" = npm ]; then
    # --no-audit: npm's audit is a POST naming every package installed, which the guard refuses.
    npm install --no-audit --no-fund --registry "$REGISTRY" > install.log 2>&1 || { tail -30 install.log; fail "npm install"; }
  else
    pnpm install --reporter=append-only --registry "$REGISTRY" > install.log 2>&1 || { tail -30 install.log; fail "pnpm install"; }
  fi
  # Every request the install made of the registry went through the guard: none for a ccss name.
  if grep '^REFUSED' "$WORK/registry.log"; then fail "$pm asked the registry for a ccss name (above)"; fi
  echo "  $(grep -c . "$WORK/registry.log") registry requests, through the guard: none for a ccss name"
  # Every ccss name in the lockfile came from a tarball here.
  if ! node - "$pm" "$TARBALLS" "$WORK/stubs" <<'EOF'
const fs = require("fs")
const path = require("path")
const [pm, ...dirs] = process.argv.slice(2)
const lock = fs.readFileSync(pm === "npm" ? "package-lock.json" : "pnpm-lock.yaml", "utf-8")
const here = (spec) => spec?.startsWith("file:") && dirs.some((d) => path.resolve(spec.slice(5)).startsWith(d + path.sep))
let seen = 0
if (pm === "npm") {
  for (const [key, entry] of Object.entries(JSON.parse(lock).packages)) {
    if (!/(^|\/)node_modules\/@ccss-lang\/(?:compiler(?:-[a-z0-9-]+)?|runtime|vite-plugin|codemirror)$/.test(key)) continue
    seen++
    if (!here(entry.resolved)) console.error(`  ${key} resolved from ${entry.resolved}`), process.exit(1)
  }
} else {
  // `  '<name>@<spec>':` then its `resolution: {…}` (a tarball's: `tarball: file:<path>`)
  for (const m of lock.matchAll(/^  '?(@ccss-lang\/(?:compiler(?:-[a-z0-9-]+)?|runtime|vite-plugin|codemirror)@.+?)'?:\n    resolution: \{([^}]*)\}/gm)) {
    seen++
    if (!here(m[2].match(/tarball: (file:[^,}\s]+)/)?.[1])) console.error(`  ${m[1]} resolved by {${m[2]}}`), process.exit(1)
  }
}
if (seen < 8) console.error(`  ${seen} ccss packages in the lockfile, not the 8 the app asks for`), process.exit(1)
console.log(`  lockfile: ${seen} ccss packages, each from a tarball here`)
EOF
  then
    fail "$pm took a ccss package from elsewhere than these tarballs"
  fi
  [ -x "node_modules/@ccss-lang/compiler-$HOST/bin/ccss" ] || [ -n "$(find node_modules/.pnpm -path "*@ccss-lang/compiler-$HOST/bin/ccss" 2>/dev/null)" ] ||
    fail "$pm didn't install @ccss-lang/compiler-$HOST's binary"

  step "$pm: @ccss-lang/codemirror in Node"
  node lang.mjs || fail "@ccss-lang/codemirror didn't load or parse"

  step "$pm: build"
  "$pm" run check:build > build.log 2>&1 || { tail -30 build.log; fail "$pm run check:build"; }
  grep -q '#c62828' dist/assets/*.css || fail "the built CSS hasn't the button's danger color: $(cat dist/assets/*.css | head -c 400)"
  for v in light dark; do
    grep -q -E "data-theme-palette=.?$v" dist/assets/*.css || fail "the built CSS hasn't the $v palette: $(ls dist/assets)"
  done
  echo "  dist: $(ls dist/assets | tr '\n' ' ')"

  step "$pm: serve"
  node serve.mjs || fail "the dev server"

  step "$pm: typecheck"
  "$pm" run typecheck > typecheck.log 2>&1 || { cat typecheck.log; fail "$pm run typecheck"; }
  echo "  ccss-types && tsc --noEmit: clean (each @ts-expect-error held: a wrong variant, a wrong palette)"
  # By its name, as the package manager links it: pnpm links the plugin's commands, not the compiler's.
  if [ "$pm" = npm ]; then npx --no-install ccss-check > check.log 2>&1; else pnpm exec ccss-check > check.log 2>&1; fi ||
    { cat check.log; fail "$pm: ccss-check"; }
  grep -q 'tsc (tsconfig.json): no errors' check.log || { cat check.log; fail "$pm: ccss-check didn't check the types"; }
  echo "  ccss-check: clean"
  cd "$WORK"
}

check_app npm

step "npm: without this machine's platform package"
cd "$WORK/app-npm"
npx --no-install ccss --version | grep -qx "ccss $VERSION" || fail "the ccss launcher doesn't run the binary"
mv "node_modules/@ccss-lang/compiler-$HOST" "$WORK/aside"
want="no ccss binary for this machine ($HOST): its package, @ccss-lang/compiler-$HOST, isn't installed"
# Through npm run, so node_modules/.bin (the ccss launcher) is on PATH, as in any npm script.
if npm run check:build > nobinary.log 2>&1; then fail "the build passed without a binary"; fi
grep -qF "$want" nobinary.log || { tail -20 nobinary.log; fail "the build's error isn't the platform's"; }
if npx --no-install ccss --version > nolauncher.log 2>&1; then fail "the launcher ran without a binary"; fi
grep -qF "ccss: $want" nolauncher.log || { cat nolauncher.log; fail "the launcher's error isn't the platform's"; }
mv "$WORK/aside" "node_modules/@ccss-lang/compiler-$HOST"
echo "  vite build and the ccss launcher each say: $want"
cd "$WORK"

check_app pnpm

echo
echo "tarball-check: PASS"
