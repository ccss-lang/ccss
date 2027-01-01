export type CCSSDef = {
  base?: string;
  variants?: Record<string, Record<string, string>>;
  compound?: ReadonlyArray<{ when: Record<string, string>; add: string }>;
  /**
   * One chain per property: each list is `[slot, classes, slot, classes, …]` and the
   * resolver adds the classes of the last entry whose slot is on. Slot 0 is the base,
   * then each option in `variants` order, then each `compound`.
   */
  chain?: ReadonlyArray<ReadonlyArray<number | string>>;
};

/** The resolver drops falsy values, so a class can be passed on a condition: `on && "selected"`. */
export type ClassValue = string | false | null | undefined;

/**
 * Utility type: infer the Props shape from a CCSSDef.
 * Not used by generated code (which emits explicit per-variant types),
 * but available for library consumers who construct defs manually.
 */
export type VariantPropsOf<T extends CCSSDef> =
  T["variants"] extends Record<string, Record<string, string>>
    ? { [K in keyof T["variants"]]?: keyof T["variants"][K] }
    : Record<never, never>;

/**
 * createResolver — binds a CCSS def to a typed resolver function.
 *
 * Resolver signature: (props?, ...extraClasses) => string
 *
 * Variant values:
 *   - boolean variants: true → "true", false → "false" (uses "false" slot if present, skipped otherwise)
 *   - undefined / null → variant is skipped
 *   - strings: looked up as-is, and skipped where the variant has no such option
 *
 * Extra classes: truthy strings are appended; false / null / undefined / "" are ignored.
 */
export function createResolver<Props>(
  def: CCSSDef,
): (props?: Props, ...extras: ClassValue[]) => string {
  return function resolve(props?: Props, ...extras: ClassValue[]): string {
    const classes: string[] = [];
    const p = (props ?? {}) as Record<string, unknown>;

    if (def.base) classes.push(def.base);

    if (def.variants) {
      for (const [key, group] of Object.entries(def.variants)) {
        const raw = p[key];
        if (raw == null) continue;
        const val = typeof raw === "boolean" ? String(raw) : raw;
        if (typeof val === "string" && val in group) {
          const cls = group[val];
          if (cls) classes.push(cls);
        }
      }
    }

    if (def.compound) {
      for (const c of def.compound) {
        const matches = Object.entries(c.when).every(([k, v]) => {
          const raw = p[k];
          const val = typeof raw === "boolean" ? String(raw) : raw;
          return val === v;
        });
        if (matches && c.add) classes.push(c.add);
      }
    }

    if (def.chain) {
      const val = (k: string) => {
        const raw = p[k];
        return typeof raw === "boolean" ? String(raw) : raw;
      };
      const on: boolean[] = [true];
      if (def.variants) for (const [k, g] of Object.entries(def.variants)) for (const o in g) on.push(val(k) === o);
      if (def.compound) for (const c of def.compound) on.push(Object.entries(c.when).every(([k, v]) => val(k) === v));
      for (const list of def.chain) {
        let w = "";
        for (let i = 0; i < list.length; i += 2) if (on[list[i] as number]) w = list[i + 1] as string;
        if (w) classes.push(w);
      }
    }

    for (const extra of extras) {
      if (extra) classes.push(extra);
    }

    return classes.join(" ");
  };
}
