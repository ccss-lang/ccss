// Ambient module fallback for .ccss imports.
//
// Choose one:
//   • Exact per-file types (recommended). The plugin writes each `<stem>.ccss.d.ts`
//     into a mirror of your source tree in its cache (default
//     `node_modules/.cache/vite-plugin-ccss/types`). Enable in tsconfig:
//         "allowArbitraryExtensions": true,
//         "rootDirs": ["src", "node_modules/.cache/vite-plugin-ccss/types"]
//     `rootDirs` overlays the mirror onto your source tree so `import './x.ccss'`
//     resolves to the declaration there. (Adjust both paths if you set a custom
//     `srcDir`/`cacheDir`.) With this set, the ambient fallback below is not used.
//     The mirror is filled by `vite build`/`vite dev` — or, without either, by the
//     `ccss-types` bin (run it as a `pretypecheck` script so a fresh checkout
//     typechecks). The typed `virtual:ccss-themes` declaration lives in the same
//     mirror: `/// <reference path="./node_modules/.cache/vite-plugin-ccss/types/ccss-themes.d.ts" />`.
//   • Any-typed fallback. Add
//     `/// <reference types="@ccss-lang/vite-plugin/client" />` to a `vite-env.d.ts`;
//     all .ccss named imports resolve as `any` so TS does not error.

declare module "*.ccss" {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const _: any;
  export = _;
}
