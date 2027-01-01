import { defineConfig } from "vite"
import react from "@vitejs/plugin-react"
import { ccss } from "@ccss-lang/vite-plugin"

export default defineConfig({
  plugins: [
    react(),
    ccss({
      themes: { palette: { default: "light", light: "light", dark: "dark", storageKey: "palette" } },
    }),
  ],
})
