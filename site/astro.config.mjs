// The ccss site: a landing page in plain Astro (src/pages), styled in ccss, and the docs in
// Starlight, served under /docs (src/content/docs/docs).
import { defineConfig } from "astro/config"
import starlight from "@astrojs/starlight"
import vite from "./vite.config.mjs"

export default defineConfig({
  site: "https://ccss-lang.org",
  integrations: [
    starlight({
      title: "ccss",
      favicon: "/favicon.svg",
      routeMiddleware: "./src/docs-head.ts",
      customCss: [
        "@fontsource-variable/instrument-sans/index.css",
        "@fontsource-variable/instrument-sans/wght-italic.css",
        "@fontsource-variable/martian-mono/standard.css",
        "./src/styles/docs.css",
      ],
      sidebar: [
        { label: "Start", items: ["docs", "docs/quick-start", "docs/frameworks"] },
        {
          label: "Guide",
          items: [
            "docs/classes",
            "docs/composition",
            "docs/selectors",
            "docs/order",
            "docs/themes",
            "docs/theme-variables",
            "docs/tailwind",
            "docs/editors",
          ],
        },
        {
          label: "Reference",
          items: [
            "docs/plugin-options",
            "docs/ccss-json",
            "docs/command-line",
            "docs/limits",
            "docs/numbers",
          ],
        },
      ],
    }),
  ],
  vite,
})
