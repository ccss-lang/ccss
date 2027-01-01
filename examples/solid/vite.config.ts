import { defineConfig } from "vite"
import solid from "@solidjs/vite-plugin"
import { ccss } from "@ccss-lang/vite-plugin"

export default defineConfig({
  plugins: [
    solid(),
    ccss({
      themes: { palette: { default: "light", light: "light", dark: "dark", storageKey: "palette" } },
    }),
  ],
})
