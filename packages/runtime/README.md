# @ccss-lang/runtime

The part of [ccss](https://github.com/ccss-lang/ccss#readme) that runs in the browser. The code ccss
generates imports it, so it's your app's own dependency:

```sh
npm install @ccss-lang/runtime
```

ccss is zero-runtime by default: a class without variants compiles to a string. Variants and theme
switching add a small runtime, only where you use them:

- `@ccss-lang/runtime` has `createResolver`, which turns a class's variants into its class
  names: `buttonStyles({ intent: "danger" })`.
- `@ccss-lang/runtime/theme` has `createThemeRuntime`, behind `virtual:ccss-themes`, which
  loads a theme's CSS and switches to it.

You don't call either yourself. To start using ccss, install the Vite plugin,
[`@ccss-lang/vite-plugin`](https://www.npmjs.com/package/@ccss-lang/vite-plugin).

ccss is experimental. Keep this package at the same version as the plugin.
