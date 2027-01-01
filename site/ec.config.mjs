// The docs' code blocks: ccss's own grammar, and the black and white theme's code colors as values
// (src/styles/theme/colors-ink.ccss), one code theme for dark and one for light.
import { defineEcConfig, ExpressiveCodeTheme } from "@astrojs/starlight/expressive-code"
import { ccssLanguage, codeTheme } from "./src/styles/code-theme.js"

const dark = codeTheme("ccss-dark", "dark", {
  background: "#181818",
  text: "#f2f2f2",
  comment: "#a0a0a0",
  punctuation: "#a0a0a0",
  keyword: "#ff8f6b",
  class: "#f5c451",
  variant: "#5fd0b5",
  option: "#a9d672",
  value: "#8cc6d8",
})

const light = codeTheme("ccss-light", "light", {
  background: "#ffffff",
  text: "#0d0d0d",
  comment: "#5a5a5a",
  punctuation: "#5a5a5a",
  keyword: "#b23a0e",
  class: "#855b00",
  variant: "#0b6e62",
  option: "#4b6a00",
  value: "#2a6378",
})

/** By a theme's type: for dark, then for light. */
const either = (dark, light) => ({ theme }) => (theme.type === "dark" ? dark : light)

export default defineEcConfig({
  themes: [new ExpressiveCodeTheme(dark), new ExpressiveCodeTheme(light)],
  shiki: { langs: [ccssLanguage] },
  styleOverrides: {
    borderColor: either("#303030", "#d2d2d2"),
    borderRadius: "8px",
    frames: {
      editorTabBarBackground: either("#060606", "#eaeaea"),
      editorActiveTabBackground: either("#181818", "#ffffff"),
      editorActiveTabForeground: either("#f2f2f2", "#0d0d0d"),
      editorActiveTabIndicatorTopColor: either("#f2f2f2", "#0d0d0d"),
      terminalBackground: either("#181818", "#ffffff"),
      terminalTitlebarBackground: either("#060606", "#eaeaea"),
      terminalTitlebarForeground: either("#f2f2f2", "#0d0d0d"),
      shadowColor: "transparent",
    },
  },
})
