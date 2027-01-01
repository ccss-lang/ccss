import type { APIRoute } from "astro"

// Starlight makes the sitemap, for the address `site` gives in astro.config.mjs.
export const GET: APIRoute = ({ site }) =>
  new Response(`User-agent: *\nAllow: /\n\nSitemap: ${new URL("/sitemap-index.xml", site)}\n`)
