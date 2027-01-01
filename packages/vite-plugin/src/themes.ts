// The project's themes (the compiler's `themes.json`), and the `themes` option checked against them.

import type { ThemeStart } from "./options.js"

/** Shape of the compiler's `themes.json` (axis → variant → source-relative ref). */
export interface ThemeManifestJson {
  alwaysOn: string[]
  axes: Record<string, Record<string, string>>
}

/**
 * Parse a `themes.json` string into a {@link ThemeManifestJson}. An absent or malformed one is an
 * empty manifest: no themes, and no error.
 */
export function parseThemeManifest(raw: string | null): ThemeManifestJson {
  if (raw == null) return { alwaysOn: [], axes: {} }
  try {
    const parsed = JSON.parse(raw) as Partial<ThemeManifestJson>
    return {
      alwaysOn: Array.isArray(parsed.alwaysOn)
        ? parsed.alwaysOn.filter((s): s is string => typeof s === "string")
        : [],
      axes:
        parsed.axes && typeof parsed.axes === "object"
          ? (parsed.axes as Record<string, Record<string, string>>)
          : {},
    }
  } catch {
    return { alwaysOn: [], axes: {} }
  }
}

/** The variants `start` names: any of them can be a page's first. */
const startVariants = (start: ThemeStart): string[] =>
  [start.default, start.light, start.dark].filter((v) => v !== undefined)

/**
 * What's wrong with `start`, the `themes` option's entry for `axis`, as an error's text: a config
 * that isn't typechecked can hold anything.
 */
export function themeStartShape(axis: string, start: unknown): string | undefined {
  const entry = (variant: string) => `\`${axis}: { default: ${JSON.stringify(variant)} }\``
  if (typeof start === "string") return `the \`themes\` option takes an object for each axis: write ${entry(start)}`
  const keys = ["default", "light", "dark", "storageKey"]
  const is = typeof start === "object" && start !== null ? (start as Record<string, unknown>) : {}
  if (typeof is.default !== "string") {
    return `the \`themes\` option needs a \`default\` for \`${axis}\`, the variant it starts in: ${entry("<variant>")}`
  }
  const wrong = Object.keys(is).find((k) => !keys.includes(k) || (is[k] !== undefined && typeof is[k] !== "string"))
  if (wrong === undefined) return undefined
  return keys.includes(wrong)
    ? `the \`themes\` option's \`${wrong}\` for \`${axis}\` isn't a string`
    : `the \`themes\` option has no \`${wrong}\`, given for \`${axis}\`: an axis takes ${keys.map((k) => `\`${k}\``).join(", ")}`
}

/** What the `themes` option gives wrong or names that the project doesn't have, each as an error's text. */
export function themeStartErrors(themes: Record<string, ThemeStart>, manifest: ThemeManifestJson): string[] {
  const errors: string[] = []
  for (const [axis, start] of Object.entries(themes)) {
    const shape = themeStartShape(axis, start)
    if (shape) {
      errors.push(shape)
      continue
    }
    const variants = Object.keys(manifest.axes[axis] ?? {})
    if (variants.length === 0) {
      errors.push(`the \`themes\` option names the axis \`${axis}\`, and no .ccss file has an \`@${axis}[…]\` block`)
      continue
    }
    for (const variant of new Set(startVariants(start))) {
      if (variants.includes(variant)) continue
      errors.push(`the \`themes\` option names \`@${axis}[${variant}]\`, and \`${axis}\` has ${variants.join(", ")}`)
    }
  }
  return errors
}

/**
 * The refs whose CSS `virtual:ccss-themes` imports, so that it's in the page's main CSS: the
 * always-on sheets, those of the variants a page can start in, and those with classes of their
 * own, which the modules that use the classes import too. The rest load when a variant in them is
 * first applied.
 */
export function mainThemeRefs(
  manifest: ThemeManifestJson,
  themes: Record<string, ThemeStart>,
  hasClasses: (ref: string) => boolean,
): Set<string> {
  const refs = new Set(manifest.alwaysOn)
  for (const [axis, variants] of Object.entries(manifest.axes)) {
    const start = themes[axis] ? startVariants(themes[axis]) : []
    for (const [variant, ref] of Object.entries(variants)) {
      if (start.includes(variant) || hasClasses(ref)) refs.add(ref)
    }
  }
  return refs
}
