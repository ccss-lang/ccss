import { defineConfig } from "vite"
import vue from "@vitejs/plugin-vue"
import { ccss } from "@ccss-lang/vite-plugin"

export default defineConfig({
  plugins: [
    vue(),
    ccss({
      themes: { palette: { default: "light", light: "light", dark: "dark", storageKey: "palette" } },
    }),
  ],
})
