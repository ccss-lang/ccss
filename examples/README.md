# Examples

Small apps styled with ccss, each with a class that has variants, one that follows a component's
state, and a light and dark palette:

- [`vite/`](vite): no framework, the repository README's quick start
- [`react/`](react)
- [`vue/`](vue)
- [`svelte/`](svelte)
- [`solid/`](solid)

To run one, `npm install` in its folder, then `npx vite`.

To run them on packages built from this repository instead, pack those
([CONTRIBUTING.md](../CONTRIBUTING.md#packing)) and give `tools/frameworks-check.mjs` the folder: it
leaves each app installed in its `--out`, to run `npx vite` in.
