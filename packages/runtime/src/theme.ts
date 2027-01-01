/**
 * Framework- and bundler-agnostic theme runtime.
 *
 * This is the middle layer of the theming stack:
 *
 *   compiler                   → themes.json + themes.d.ts  (data + types; no loading, no DOM)
 *   @ccss-lang/runtime         → createThemeRuntime         (this file: apply/current/subscribe + DOM)
 *   bundler plugin             → load() thunks              (the layer that knows how a chunk loads)
 *   the app                    → its framework's state      (kept current by subscribe)
 *
 * The runtime owns *state and DOM* — it sets `data-theme-<axis>="<variant>"` on a
 * target element and tracks what's active. It does NOT know how a variant's CSS
 * chunk is fetched: callers (the bundler plugin) supply that as {@link ThemeLoader}
 * thunks, so the same runtime works with Vite dynamic imports, `<link>` injection,
 * server fetches, etc.
 */

/** Ensures a variant's (or the base layer's) CSS chunk is present. Supplied by
 *  the bundler plugin; the return value is awaited and otherwise ignored. */
export type ThemeLoader = () => Promise<unknown>;

/** axis → variant → loader. Mirrors the `axes` block of the compiler's themes.json. */
export type ThemeLoaders = Readonly<Record<string, Readonly<Record<string, ThemeLoader>>>>;

/** Notified after a variant is applied. */
export type ThemeListener = (axis: string, variant: string) => void;

/** The minimal DOM surface the runtime mutates. `document.documentElement`
 *  satisfies it; abstracting it keeps the core testable without a DOM and inert
 *  under SSR. `setAttribute`/`getAttribute` (not `dataset`) are used so axes with
 *  hyphens map to the exact `data-theme-<axis>` attribute the CSS selector uses. */
export interface ThemeTarget {
  setAttribute(name: string, value: string): void;
  getAttribute(name: string): string | null;
}

export interface ThemeRuntimeOptions {
  /** axis → variant → loader, straight from the generated manifest binding. */
  loaders: ThemeLoaders;
  /** Always-on base-layer loaders (the `@constants` chunks). Loaded once on init;
   *  await {@link ThemeRuntime.ready} to know when they have landed. */
  alwaysOn?: readonly ThemeLoader[];
  /** Element whose `data-theme-<axis>` attributes are set. Defaults to
   *  `document.documentElement` when a DOM exists, `null` otherwise. When `null`
   *  the runtime still tracks state and notifies listeners but performs no DOM
   *  writes — so the identical code path runs on the server. */
  target?: ThemeTarget | null;
  /** axis → the localStorage key {@link ThemeRuntime.apply} keeps the visitor's choice under, which
   *  the plugin's first-paint script reads. An axis without one isn't stored, and nothing is where
   *  the target is `null`. */
  storageKeys?: Readonly<Record<string, string>>;
}

export interface ThemeRuntime {
  /** axis → its available variants, derived from the loader map. */
  readonly axes: Readonly<Record<string, readonly string[]>>;
  /** Resolves once the always-on base layer has finished loading. */
  readonly ready: Promise<void>;
  /** Ensure a variant's CSS chunk is loaded. Memoized: a given chunk is fetched
   *  at most once; a failed load is evicted so a later call can retry. */
  load(axis: string, variant: string): Promise<void>;
  /** Load the chunk, then set `data-theme-<axis>="<variant>"`, store the choice
   *  ({@link ThemeRuntimeOptions.storageKeys}) and notify listeners. State is mutated
   *  only after the load resolves, so a failed load leaves the active theme and the
   *  stored choice unchanged. */
  apply(axis: string, variant: string): Promise<void>;
  /** The variant currently active for `axis` (seeded from any attribute already
   *  present on the target — the SSR/FOUC handoff), or `undefined`. */
  current(axis: string): string | undefined;
  /** Subscribe to applied changes; returns an unsubscribe function. */
  subscribe(listener: ThemeListener): () => void;
}

/**
 * A {@link ThemeRuntime} whose axis/variant arguments are checked against the
 * compiler-generated `ThemeAxes` type. Pass that type as the generic argument of
 * {@link createThemeRuntime} to get compile-time validation of every `(axis,
 * variant)` pair — a stale variant name then fails to typecheck.
 *
 *   import type { ThemeAxes } from "virtual:ccss-themes"; // or the emitted themes.d.ts
 *   const theme = createThemeRuntime<ThemeAxes>({ loaders });
 *   theme.apply("palette", "cobalt-dark"); // ✓   theme.apply("palette", "nope"); // ✗
 */
export interface TypedThemeRuntime<Axes extends Record<string, string>> extends ThemeRuntime {
  readonly axes: { readonly [A in keyof Axes]: readonly Axes[A][] };
  load<A extends keyof Axes & string>(axis: A, variant: Axes[A]): Promise<void>;
  apply<A extends keyof Axes & string>(axis: A, variant: Axes[A]): Promise<void>;
  current<A extends keyof Axes & string>(axis: A): Axes[A] | undefined;
  subscribe(listener: ThemeListener): () => void;
}

/** The `data-theme-<axis>` attribute name for an axis. */
const attr = (axis: string): string => `data-theme-${axis}`;

function defaultTarget(): ThemeTarget | null {
  return typeof document !== "undefined" ? document.documentElement : null;
}

/**
 * Load the stylesheet at `url` with a `<link>`: the loader of a variant whose CSS isn't in the
 * page's main CSS. Resolves at once where the page has loaded it, as it has a stored variant's
 * (the first-paint script links it), and on a server, which has no page.
 */
export function loadSheet(url: string): Promise<void> {
  if (typeof document === "undefined") return Promise.resolve();
  const { href } = new URL(url, document.baseURI);
  const links = document.querySelectorAll<HTMLLinkElement>('link[rel="stylesheet"]');
  if (Array.from(links).some((link) => link.href === href && link.sheet)) return Promise.resolve();
  return new Promise((resolve, reject) => {
    const link = document.createElement("link");
    link.rel = "stylesheet";
    link.crossOrigin = "";
    // Vite's `html.cspNonce`, where the page has one.
    const meta = document.querySelector<HTMLMetaElement>("meta[property=csp-nonce]");
    if (meta) link.nonce = meta.nonce || meta.getAttribute("nonce") || "";
    link.onload = () => resolve();
    link.onerror = () => {
      link.remove();
      reject(new Error(`ccss theme: ${url} didn't load`));
    };
    link.href = url;
    document.head.append(link);
  });
}

/**
 * Create a theme runtime from a loader map.
 *
 * Pass the generated `ThemeAxes` type as the generic argument to type-check
 * axis/variant pairs; omit it for untyped (plain-string) usage.
 */
export function createThemeRuntime<Axes extends Record<string, string> = Record<string, string>>(
  options: ThemeRuntimeOptions,
): TypedThemeRuntime<Axes> {
  const { loaders } = options;
  const target = options.target === undefined ? defaultTarget() : options.target;

  const axes: Record<string, readonly string[]> = {};
  for (const axis of Object.keys(loaders)) {
    axes[axis] = Object.keys(loaders[axis]!);
  }

  const loads = new Map<string, Promise<void>>(); // memoized chunk loads, keyed "axis/variant"
  const active = new Map<string, string>();
  const listeners = new Set<ThemeListener>();

  // Adopt any data-theme-* attributes already on the target (server-rendered or
  // set by a blocking head script) so first paint and client state agree.
  if (target) {
    for (const axis of Object.keys(axes)) {
      const existing = target.getAttribute(attr(axis));
      if (existing != null) active.set(axis, existing);
    }
  }

  function resolveLoader(axis: string, variant: string): ThemeLoader {
    const group = loaders[axis];
    if (!group) throw new Error(`ccss theme: unknown axis "${axis}"`);
    const loader = group[variant];
    if (!loader) {
      const known = axes[axis]!.join(", ") || "(none)";
      throw new Error(`ccss theme: unknown variant "${variant}" for axis "${axis}" (have: ${known})`);
    }
    return loader;
  }

  function load(axis: string, variant: string): Promise<void> {
    const key = `${axis}/${variant}`;
    let pending = loads.get(key);
    if (!pending) {
      // Run inside a microtask so an unknown axis/variant surfaces as a rejected
      // promise rather than throwing synchronously from a call that returns one.
      pending = Promise.resolve()
        .then(() => resolveLoader(axis, variant)())
        .then(() => undefined);
      // Evict on failure so a transient error (e.g. a network blip) can be retried.
      pending.catch(() => {
        if (loads.get(key) === pending) loads.delete(key);
      });
      loads.set(key, pending);
    }
    return pending;
  }

  async function apply(axis: string, variant: string): Promise<void> {
    await load(axis, variant);
    active.set(axis, variant);
    target?.setAttribute(attr(axis), variant);
    const key = options.storageKeys?.[axis];
    if (target && key !== undefined) {
      try {
        localStorage.setItem(key, variant);
      } catch {
        // Storage is off or full: the choice lasts as long as the page.
      }
    }
    for (const listener of listeners) listener(axis, variant);
  }

  const ready = Promise.all((options.alwaysOn ?? []).map((loader) => loader())).then(() => undefined);

  const runtime: ThemeRuntime = {
    axes,
    ready,
    load,
    apply,
    current: (axis) => active.get(axis),
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };

  // The implementation is string-typed; the generic is a compile-time overlay
  // that narrows the public signatures. Runtime behaviour is identical.
  return runtime as TypedThemeRuntime<Axes>;
}
