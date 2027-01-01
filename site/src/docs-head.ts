// What a docs page's <head> has besides Starlight's own: the account on X, and the card a shared link
// shows, a whole address from `site` in astro.config.mjs.
import { defineRouteMiddleware } from "@astrojs/starlight/route-data"

export const onRequest = defineRouteMiddleware(({ locals, site }) => {
  locals.starlightRoute.head.push(
    { tag: "meta", attrs: { name: "twitter:site", content: "@ccsslang" } },
    { tag: "meta", attrs: { property: "og:image", content: new URL("/social-card.png", site).href } },
  )
})
