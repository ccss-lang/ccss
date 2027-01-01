// ccss's options, for astro.config.mjs, which takes them from here, and for ccss-types and ccss-check,
// which read a Vite config. Astro reads none itself.
import { ccss } from "@ccss-lang/vite-plugin"

export default {
  plugins: [
    ccss({
      themes: {
        palette: { default: "light", light: "light", dark: "dark", storageKey: "ccss-palette" },
        colors: { default: "ink", storageKey: "ccss-colors" },
        tile: { default: "plain" },
      },
    }),
  ],
}
