import { defineConfig } from "vite"
import { ccss } from "@ccss-lang/vite-plugin"

export default defineConfig({
  plugins: [
    ccss({
      themes: { palette: { default: "light", light: "light", dark: "dark", storageKey: "palette" } },
    }),
  ],
})
