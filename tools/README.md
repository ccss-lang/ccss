# tools

## For a release

| | |
|---|---|
| `release-build.sh` | Builds the compiler's binary for one platform, as it ships. |
| `pack.sh` | Packs every package, with a platform package for each binary given to it. |
| `prepack.mjs` | A package's last step before it's packed: its LICENSE, and the skill for one that ships it. |
| `tarball-check.sh` | Installs the packed packages in a fresh app, with npm and with pnpm, and builds it. |
| `registry-guard.mjs` | The registry those installs use: it refuses any request for a ccss package. |
| `frameworks-check.mjs` | Installs them in the apps in `examples/`, one for each framework, and drives each in Chrome. |
| `vscode-check.mjs` | Runs the VS Code extension's tests in VS Code. |

## The contract

The scripts behind the six lines in [CONTRIBUTING.md](../CONTRIBUTING.md#the-contract). Lines 3 to 6
are measured on an application whose source isn't public. Each script takes the folder of any other
project of `.ccss` files, and says in its header what it needs.

| | |
|---|---|
| `s2-check.py`, with `s2-port.py` | Lines 1 and 2, on a port of Spectrum 2. |
| `cascade-check.py`, `size-check.py`, with `spectrum-port.py` and `bootstrap-port.py` | Line 3, on the application and on ports of Spectrum CSS and Bootstrap. |
| `build-check.py` | Line 4. |
| `hmr-check.mjs` | Line 5. |
| `memory-check.py` | Line 6. |

## Measurements

Each was written to settle one question, which its header gives. None has to pass.

| | |
|---|---|
| `s2-libs.py` | StyleX and Panda on Spectrum 2's styles. |
| `tailwind-port.mjs`, `tailwind-size.py`, `tailwind-draw.py` | A Tailwind project ported to ccss: what each ships, and whether they draw the same. |
| `variant-check.py` | What variants cost in bytes and time. |
| `guard-misses.py`, `state-cases.py`, `state-cycles.py`, `state-pairs.py`, `state-ranks.py` | How states are ordered within a component. |
