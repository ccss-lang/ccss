import { describe, it, expect } from "vitest";
import { createResolver } from "./index.js";

const booleanDef = {
  base: "base-class",
  variants: {
    error: { false: "", true: "error-class shake-class" },
    size: { sm: "text-sm", md: "text-md", lg: "text-lg" },
  },
} as const;

const compoundDef = {
  base: "btn",
  variants: {
    variant: { primary: "bg-blue", secondary: "bg-gray" },
    pressed: { false: "", true: "scale-95" },
  },
  compound: [
    { when: { variant: "primary", pressed: "true" }, add: "shadow-lg" },
  ],
} as const;

const flatDef = { base: "flex items-center" } as const;

describe("createResolver — boolean variants", () => {
  const resolve = createResolver<{ error?: boolean; size?: "sm" | "md" | "lg" }>(booleanDef);

  it("true applies the true branch", () => {
    expect(resolve({ error: true })).toBe("base-class error-class shake-class");
  });

  it("false applies the false branch (empty string → no extra classes)", () => {
    expect(resolve({ error: false })).toBe("base-class");
  });

  it("omitting a variant skips it entirely", () => {
    expect(resolve({})).toBe("base-class");
  });

  it("undefined variant is ignored", () => {
    expect((resolve as any)({ error: undefined })).toBe("base-class");
  });

  it("string 'true' still works (backward compat)", () => {
    expect(resolve({ error: "true" as unknown as boolean })).toBe("base-class error-class shake-class");
  });

  it("string 'false' still works (backward compat)", () => {
    expect(resolve({ error: "false" as unknown as boolean })).toBe("base-class");
  });
});

describe("createResolver — string variants", () => {
  const resolve = createResolver<{ error?: boolean; size?: "sm" | "md" | "lg" }>(booleanDef);

  it("resolves a string variant", () => {
    expect(resolve({ size: "sm" })).toBe("base-class text-sm");
  });

  it("unknown string variant key is ignored", () => {
    expect(resolve({ size: "xl" as "sm" })).toBe("base-class");
  });

  it("combines boolean and string variants", () => {
    expect(resolve({ error: true, size: "lg" })).toBe("base-class error-class shake-class text-lg");
  });
});

describe("createResolver — no props (flat-style)", () => {
  const resolve = createResolver<Record<never, never>>(flatDef);

  it("returns base with no arguments", () => {
    expect(resolve()).toBe("flex items-center");
  });

  it("returns base when called with empty object", () => {
    expect(resolve({})).toBe("flex items-center");
  });
});

describe("createResolver — null props", () => {
  const resolve = createResolver<{ error?: boolean }>(booleanDef);

  it("handles null passed as props", () => {
    expect(resolve(null as any)).toBe("base-class");
  });
});

describe("createResolver — extra class arguments", () => {
  const resolve = createResolver<{ error?: boolean }>(booleanDef);

  it("appends a truthy extra class", () => {
    expect(resolve({}, "ring-2")).toBe("base-class ring-2");
  });

  it("appends multiple extra classes", () => {
    expect(resolve({ error: true }, "rounded", "p-4")).toBe(
      "base-class error-class shake-class rounded p-4",
    );
  });

  it("ignores false extra values", () => {
    expect(resolve({}, false, "visible")).toBe("base-class visible");
  });

  it("ignores null extra values", () => {
    expect(resolve({}, null, "active")).toBe("base-class active");
  });

  it("ignores undefined extra values", () => {
    expect(resolve({}, undefined, "active")).toBe("base-class active");
  });

  it("ignores empty string extra values", () => {
    expect(resolve({}, "", "active")).toBe("base-class active");
  });

  it("works with conditional extra (falsy branch)", () => {
    const isActive = false;
    expect(resolve({}, isActive && "ring-2")).toBe("base-class");
  });

  it("works with conditional extra (truthy branch)", () => {
    const isActive = true;
    expect(resolve({}, isActive && "ring-2")).toBe("base-class ring-2");
  });
});

describe("createResolver — compound variants", () => {
  const resolve = createResolver<{
    variant?: "primary" | "secondary";
    pressed?: boolean;
  }>(compoundDef);

  it("fires compound when all conditions match (string values)", () => {
    expect(resolve({ variant: "primary", pressed: "true" as unknown as boolean })).toBe(
      "btn bg-blue scale-95 shadow-lg",
    );
  });

  it("fires compound when all conditions match (boolean true)", () => {
    expect(resolve({ variant: "primary", pressed: true })).toBe(
      "btn bg-blue scale-95 shadow-lg",
    );
  });

  it("does not fire compound when pressed is false", () => {
    expect(resolve({ variant: "primary", pressed: false })).toBe("btn bg-blue");
  });

  it("does not fire compound when variant does not match", () => {
    expect(resolve({ variant: "secondary", pressed: true })).toBe(
      "btn bg-gray scale-95",
    );
  });

  it("does not append empty add string to result", () => {
    const resolveEmpty = createResolver<{ variant?: "primary" | "secondary" }>({
      base: "btn",
      variants: { variant: { primary: "bg-blue", secondary: "bg-gray" } },
      compound: [{ when: { variant: "primary" }, add: "" }],
    });
    expect(resolveEmpty({ variant: "primary" })).toBe("btn bg-blue");
  });
});

describe("createResolver — empty / no-base defs", () => {
  it("empty def returns empty string", () => {
    expect(createResolver<Record<never, never>>({})({})).toBe("");
  });

  it("variant-only def has no leading space", () => {
    const resolve = createResolver<{ size?: "sm" | "lg" }>({
      variants: { size: { sm: "text-sm", lg: "text-lg" } },
    });
    expect(resolve({ size: "sm" })).toBe("text-sm");
  });

  it("unknown variant option produces no output, no crash", () => {
    const resolve = createResolver<{ size?: "sm" | "lg" }>({
      variants: { size: { sm: "text-sm", lg: "text-lg" } },
    });
    expect(resolve({ size: "xl" as "sm" })).toBe("");
  });
});

describe("createResolver — multiple compound rules", () => {
  const multiDef = {
    base: "box",
    variants: {
      color: { red: "bg-red", blue: "bg-blue" },
      size: { sm: "text-sm", lg: "text-lg" },
    },
    compound: [
      { when: { color: "red" }, add: "border-red" },
      { when: { size: "sm" }, add: "p-2" },
      { when: { color: "blue", size: "lg" }, add: "shadow" },
    ],
  } as const;
  const resolve = createResolver<{ color?: "red" | "blue"; size?: "sm" | "lg" }>(multiDef);

  it("both single-condition rules fire when both conditions match", () => {
    expect(resolve({ color: "red", size: "sm" })).toBe("box bg-red text-sm border-red p-2");
  });

  it("only the matching single-condition rule fires", () => {
    expect(resolve({ color: "blue", size: "sm" })).toBe("box bg-blue text-sm p-2");
  });

  it("multi-condition compound fires only when all conditions match", () => {
    expect(resolve({ color: "blue", size: "lg" })).toBe("box bg-blue text-lg shadow");
  });

  it("multi-condition compound does not fire on partial match", () => {
    expect(resolve({ color: "red", size: "lg" })).toBe("box bg-red text-lg border-red");
  });
});

describe("createResolver — extra prop keys are ignored", () => {
  it("unknown keys in props do not affect output", () => {
    const resolve = createResolver<{ error?: boolean }>(booleanDef);
    expect(resolve({ error: true, unknown: "value" } as any)).toBe("base-class error-class shake-class");
  });
});

describe("createResolver — chains", () => {
  // slots: 0 base, 1 tone.quiet, 2 tone.loud, 3 size.1 (integer-like keys iterate first),
  // 4 size.S, 5 the compound tone=loud size=S
  const chainDef = {
    base: "b",
    variants: {
      tone: { quiet: "q", loud: "" },
      size: { S: "", 1: "one" },
    },
    compound: [{ when: { tone: "loud", size: "S" }, add: "x" }],
    chain: [
      [0, "grey", 1, "navy", 5, ""],
      [2, "red", 4, "pad"],
    ],
  } as const;
  const resolve = createResolver<{ tone?: "quiet" | "loud"; size?: "S" | "1" }>(chainDef);

  it("adds the last entry whose slot is on", () => {
    expect(resolve()).toBe("b grey");
    expect(resolve({ tone: "quiet" })).toBe("b q navy");
  });

  it("an empty entry adds nothing when its slot is on", () => {
    expect(resolve({ tone: "loud", size: "S" })).toBe("b x pad");
  });

  it("a chain none of whose slots is on adds nothing", () => {
    expect(resolve({ size: "1" })).toBe("b one grey");
  });
});
