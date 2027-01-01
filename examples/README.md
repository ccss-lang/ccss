# Examples

Small apps styled with ccss, each with a class that has variants, one that follows a component's
state, and a light and dark palette:

- [`vite/`](vite): no framework, the repository README's quick start
- [`react/`](react)
- [`vue/`](vue)
- [`svelte/`](svelte)
- [`solid/`](solid)

ccss isn't on npm yet, so don't run `npm install` in one: this project hasn't published the names in
its `package.json`, and the registry would install whatever someone else has published under them. To
run one, pack the packages ([CONTRIBUTING.md](../CONTRIBUTING.md#packing)) and give
`tools/frameworks-check.mjs` the folder: it leaves each app installed in its `--out`, to run
`npx vite` in.
