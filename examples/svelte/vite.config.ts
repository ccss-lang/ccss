import { defineConfig } from "vite"
import { svelte } from "@sveltejs/vite-plugin-svelte"
import { ccss } from "@ccss-lang/vite-plugin"

export default defineConfig({
  plugins: [
    svelte(),
    ccss({
      themes: { palette: { default: "light", light: "light", dark: "dark", storageKey: "palette" } },
    }),
  ],
})
