import { afterEach, describe, it, expect, vi } from "vitest";
import { createThemeRuntime, loadSheet, type ThemeLoaders, type ThemeTarget } from "./theme.js";

afterEach(() => vi.unstubAllGlobals());

/** In-memory ThemeTarget — no DOM needed; `attrs` is inspectable in assertions. */
function fakeTarget(initial: Record<string, string> = {}): ThemeTarget & {
  attrs: Record<string, string>;
} {
  const attrs: Record<string, string> = { ...initial };
  return {
    attrs,
    setAttribute(name, value) {
      attrs[name] = value;
    },
    getAttribute(name) {
      return name in attrs ? attrs[name]! : null;
    },
  };
}

/** A loader map of vitest mocks so call counts can be asserted. */
function spyLoaders() {
  const loaders = {
    palette: {
      "cobalt-dark": vi.fn(() => Promise.resolve()),
      "cobalt-light": vi.fn(() => Promise.resolve()),
    },
    typography: {
      regular: vi.fn(() => Promise.resolve()),
    },
  } satisfies ThemeLoaders;
  return loaders;
}

describe("createThemeRuntime — axes", () => {
  it("derives available variants from the loader map", () => {
    const theme = createThemeRuntime({ loaders: spyLoaders(), target: fakeTarget() });
    expect(theme.axes).toEqual({
      palette: ["cobalt-dark", "cobalt-light"],
      typography: ["regular"],
    });
  });
});

describe("createThemeRuntime — apply", () => {
  it("loads the chunk, sets the data attribute, and updates current()", async () => {
    const loaders = spyLoaders();
    const target = fakeTarget();
    const theme = createThemeRuntime({ loaders, target });

    await theme.apply("palette", "cobalt-dark");

    expect(loaders.palette["cobalt-dark"]).toHaveBeenCalledTimes(1);
    expect(target.attrs["data-theme-palette"]).toBe("cobalt-dark");
    expect(theme.current("palette")).toBe("cobalt-dark");
  });

  it("notifies subscribers; unsubscribe stops further notifications", async () => {
    const theme = createThemeRuntime({ loaders: spyLoaders(), target: fakeTarget() });
    const seen: Array<[string, string]> = [];
    const off = theme.subscribe((axis, variant) => seen.push([axis, variant]));

    await theme.apply("palette", "cobalt-dark");
    off();
    await theme.apply("typography", "regular");

    expect(seen).toEqual([["palette", "cobalt-dark"]]);
  });

  it("switching a variant overwrites the previous one on the same axis", async () => {
    const target = fakeTarget();
    const theme = createThemeRuntime({ loaders: spyLoaders(), target });

    await theme.apply("palette", "cobalt-dark");
    await theme.apply("palette", "cobalt-light");

    expect(target.attrs["data-theme-palette"]).toBe("cobalt-light");
    expect(theme.current("palette")).toBe("cobalt-light");
  });

  it("axes are independent — applying one does not disturb another", async () => {
    const target = fakeTarget();
    const theme = createThemeRuntime({ loaders: spyLoaders(), target });

    await theme.apply("palette", "cobalt-dark");
    await theme.apply("typography", "regular");

    expect(target.attrs["data-theme-palette"]).toBe("cobalt-dark");
    expect(target.attrs["data-theme-typography"]).toBe("regular");
  });
});

describe("createThemeRuntime — load memoization", () => {
  it("fetches a chunk at most once across repeated load/apply calls", async () => {
    const loaders = spyLoaders();
    const theme = createThemeRuntime({ loaders, target: fakeTarget() });

    await Promise.all([
      theme.load("palette", "cobalt-dark"),
      theme.load("palette", "cobalt-dark"),
      theme.apply("palette", "cobalt-dark"),
    ]);

    expect(loaders.palette["cobalt-dark"]).toHaveBeenCalledTimes(1);
  });

  it("evicts a failed load so a later call retries", async () => {
    const loader = vi
      .fn<() => Promise<unknown>>()
      .mockRejectedValueOnce(new Error("network blip"))
      .mockResolvedValueOnce(undefined);
    const theme = createThemeRuntime({
      loaders: { palette: { "cobalt-dark": loader } },
      target: fakeTarget(),
    });

    await expect(theme.apply("palette", "cobalt-dark")).rejects.toThrow("network blip");
    await theme.apply("palette", "cobalt-dark"); // retry succeeds
    expect(loader).toHaveBeenCalledTimes(2);
    expect(theme.current("palette")).toBe("cobalt-dark");
  });
});

describe("createThemeRuntime — errors", () => {
  it("rejects for an unknown axis", async () => {
    const theme = createThemeRuntime({ loaders: spyLoaders(), target: fakeTarget() });
    await expect(theme.apply("nope", "x")).rejects.toThrow('unknown axis "nope"');
  });

  it("rejects for an unknown variant and lists the available ones", async () => {
    const theme = createThemeRuntime({ loaders: spyLoaders(), target: fakeTarget() });
    await expect(theme.apply("palette", "midnight")).rejects.toThrow(
      'unknown variant "midnight" for axis "palette" (have: cobalt-dark, cobalt-light)',
    );
  });

  it("leaves the active theme unchanged when a load fails", async () => {
    const target = fakeTarget();
    const theme = createThemeRuntime({
      loaders: { palette: { "cobalt-dark": () => Promise.reject(new Error("boom")) } },
      target,
    });

    await expect(theme.apply("palette", "cobalt-dark")).rejects.toThrow("boom");
    expect(theme.current("palette")).toBeUndefined();
    expect(target.attrs["data-theme-palette"]).toBeUndefined();
  });
});

describe("createThemeRuntime — SSR handoff", () => {
  it("seeds current() from a data attribute already present on the target", () => {
    const target = fakeTarget({ "data-theme-palette": "cobalt-light" });
    const theme = createThemeRuntime({ loaders: spyLoaders(), target });
    expect(theme.current("palette")).toBe("cobalt-light");
    expect(theme.current("typography")).toBeUndefined();
  });

  it("tracks state and notifies with target=null (no DOM), without throwing", async () => {
    const theme = createThemeRuntime({ loaders: spyLoaders(), target: null });
    const seen: Array<[string, string]> = [];
    theme.subscribe((a, v) => seen.push([a, v]));

    await theme.apply("palette", "cobalt-dark");

    expect(theme.current("palette")).toBe("cobalt-dark");
    expect(seen).toEqual([["palette", "cobalt-dark"]]);
  });
});

describe("createThemeRuntime — always-on base layer", () => {
  it("loads every alwaysOn chunk exactly once and resolves ready", async () => {
    const a = vi.fn(() => Promise.resolve());
    const b = vi.fn(() => Promise.resolve());
    const theme = createThemeRuntime({
      loaders: spyLoaders(),
      alwaysOn: [a, b],
      target: fakeTarget(),
    });

    await theme.ready;
    expect(a).toHaveBeenCalledTimes(1);
    expect(b).toHaveBeenCalledTimes(1);
  });

  it("ready resolves immediately when there is no base layer", async () => {
    const theme = createThemeRuntime({ loaders: spyLoaders(), target: fakeTarget() });
    await expect(theme.ready).resolves.toBeUndefined();
  });
});

describe("createThemeRuntime — hyphenated axes", () => {
  it("sets the exact data-theme-<axis> attribute (no dataset camelCasing)", async () => {
    const target = fakeTarget();
    const theme = createThemeRuntime({
      loaders: { "color-scheme": { dark: () => Promise.resolve() } },
      target,
    });

    await theme.apply("color-scheme", "dark");
    expect(target.attrs["data-theme-color-scheme"]).toBe("dark");
  });
});

describe("createThemeRuntime — the stored choice", () => {
  const storageKeys = { palette: "app-palette" };

  /** `localStorage` as an object of what's set in it. */
  function fakeStorage(): Record<string, string> {
    const stored: Record<string, string> = {};
    vi.stubGlobal("localStorage", { setItem: (key: string, value: string) => void (stored[key] = value) });
    return stored;
  }

  it("apply stores the variant under the axis's key, once it's applied", async () => {
    const stored = fakeStorage();
    const loaders = {
      ...spyLoaders(),
      broken: { x: () => Promise.reject(new Error("offline")) },
    };
    const theme = createThemeRuntime({
      loaders,
      target: fakeTarget({ "data-theme-palette": "cobalt-light" }),
      storageKeys: { ...storageKeys, broken: "app-broken" },
    });
    expect(stored).toEqual({}); // adopting a variant isn't choosing it

    await theme.apply("palette", "cobalt-dark");
    await theme.apply("typography", "regular"); // an axis without a key
    await expect(theme.apply("broken", "x")).rejects.toThrow("offline");
    expect(stored).toEqual({ "app-palette": "cobalt-dark" });
  });

  it("applies the variant where storage is off, and stores nothing on a server", async () => {
    vi.stubGlobal("localStorage", {
      setItem() {
        throw new Error("SecurityError");
      },
    });
    const theme = createThemeRuntime({ loaders: spyLoaders(), target: fakeTarget(), storageKeys });
    await theme.apply("palette", "cobalt-dark");
    expect(theme.current("palette")).toBe("cobalt-dark");

    const stored = fakeStorage();
    await createThemeRuntime({ loaders: spyLoaders(), target: null, storageKeys }).apply("palette", "cobalt-dark");
    expect(stored).toEqual({});
  });
});

describe("loadSheet", () => {
  interface Link {
    href: string;
    sheet: object | null;
    nonce?: string;
    onload?: () => void;
    onerror?: () => void;
    remove(): void;
  }

  /** A document of `links`, with `nonce` in Vite's meta tag. */
  function fakeDocument(links: Link[], nonce?: string): void {
    vi.stubGlobal("document", {
      baseURI: "https://app.test/page/",
      querySelectorAll: () => links,
      querySelector: () => (nonce === undefined ? null : { nonce }),
      createElement: () => ({ sheet: null, remove() { links.splice(links.indexOf(this as unknown as Link), 1); } }),
      head: { append: (link: Link) => links.push(link) },
    });
  }

  it("links the sheet with the page's nonce, and resolves when it's loaded", async () => {
    const links: Link[] = [];
    fakeDocument(links, "abc");
    let loaded = false;
    const load = loadSheet("/assets/dark.css").then(() => (loaded = true));
    expect(links).toMatchObject([{ href: "/assets/dark.css", rel: "stylesheet", nonce: "abc" }]);
    await Promise.resolve();
    expect(loaded).toBe(false);
    links[0]!.onload!();
    await load;
  });

  it("adds no link for a sheet the page has loaded, or on a server", async () => {
    const links: Link[] = [{ href: "https://app.test/assets/dark.css", sheet: {}, remove() {} }];
    fakeDocument(links);
    await loadSheet("/assets/dark.css");
    expect(links).toHaveLength(1);

    vi.unstubAllGlobals();
    await loadSheet("/assets/dark.css");
  });

  it("rejects when the sheet doesn't load, and takes its link out", async () => {
    const links: Link[] = [];
    fakeDocument(links);
    const load = loadSheet("/assets/dark.css");
    links[0]!.onerror!();
    await expect(load).rejects.toThrow("/assets/dark.css didn't load");
    expect(links).toEqual([]);
  });
});
