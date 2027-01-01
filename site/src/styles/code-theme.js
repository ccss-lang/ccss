// How code is colored, for the landing page's <Code> and, through ec.config.mjs, the docs' code
// blocks. What a class, a variant and an option are in a .ccss file has the color of what they become
// in TypeScript: `.button` and `buttonStyles`, `intent` and `intent:`, `danger` and `"danger"`.
import grammar from "../../../editors/vscode/syntaxes/ccss.tmLanguage.json" with { type: "json" }

/** @typedef {NonNullable<import("astro").ShikiConfig["langs"]>[number]} Language */

/** ccss as Shiki takes a language: the VS Code extension's grammar. */
export const ccssLanguage = /** @type {Language & object} */ (
  /** @type {unknown} */ ({ ...grammar, name: "ccss" })
)

/** The scopes each part of code has; of two that match a token, the more specific wins. */
const parts = {
  comment: ["comment", "punctuation.definition.comment"],
  punctuation: ["punctuation", "meta.brace", "keyword.operator"],
  keyword: ["keyword", "storage", "punctuation.definition.keyword"],
  // And the rest of a selector, a function, which a class with variants is, and a tag.
  class: [
    "entity.other.attribute-name.class",
    "entity.other.attribute-name.class punctuation.definition.entity",
    "entity.other.attribute-name.pseudo-class",
    "entity.other.attribute-name.pseudo-class punctuation.definition.entity",
    "entity.other.attribute-name.pseudo-element",
    "entity.other.attribute-name.pseudo-element punctuation.definition.entity",
    "entity.name.function",
    "entity.name.tag",
    "meta.import variable.other.readwrite.alias",
  ],
  // And a theme's axis, an object's key and a tag's attribute.
  variant: [
    "entity.name.type.variant",
    "keyword.control.at-rule.theme",
    "keyword.control.at-rule.theme punctuation.definition.keyword",
    "meta.object-literal.key",
    "entity.other.attribute-name",
  ],
  // And a theme's variant and a string.
  option: ["variable.other.enummember", "string", "punctuation.definition.string"],
  value: [
    "constant",
    "punctuation.definition.constant",
    "support.constant",
    "support.function",
    "keyword.other.unit",
    "variable.css",
    "variable.argument.css",
  ],
  text: ["support.type.property-name", "variable.other.object", "variable.other.property"],
}

/**
 * A theme as Shiki takes one.
 * @param {string} name
 * @param {"light" | "dark"} type
 * @param {Record<keyof typeof parts | "background", string>} colors
 */
export const codeTheme = (name, type, colors) => ({
  name,
  type,
  colors: { "editor.foreground": colors.text, "editor.background": colors.background },
  tokenColors: Object.entries(parts).map(([part, scope]) => ({
    scope,
    settings: { foreground: colors[/** @type {keyof typeof parts} */ (part)] },
  })),
})
