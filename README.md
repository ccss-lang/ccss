# ccss

[![CI](https://github.com/ccss-lang/ccss/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ccss-lang/ccss/actions/workflows/ci.yml?query=branch%3Amain)

ccss is CSS in which the order of the cascade is written in the source and checked by the compiler.
A class is built from other classes, and it draws what it would draw had their declarations been
written in it, at the place that names them:

```css
.surface {
  padding: 1rem;
  background: white;
}

.card {
  padding: 0.5rem;
  @compose { surface; } // wins over the padding above
  background: whitesmoke; // wins over surface's background
}
```

`.card` has `1rem` of padding and a `whitesmoke` background, whichever file `.surface` is in and
whichever stylesheet the browser loads first. A class passed to a component is ordered the same
way: it counts after the component's own, as if written after it.

The cascade is the part of CSS that is hardest to keep right as a project grows: which of two
declarations wins depends on their specificity and then on the order of the rules, across files
and the stylesheets they're bundled into. Most ways of writing CSS in modules work around it:
names are scoped so that rules don't meet, every rule is kept at one specificity, or class lists
are merged as the app runs. ccss keeps the cascade as CSS defines it, the more specific
declaration first and then the later one, and makes "later" a fact of the source. The compiler
works the order out over the whole project and writes the CSS in it, so nothing is merged as the
app runs. It also reports an order that can't be kept: a class whose blocks order two states both
ways is an error, the build names two classes that the app puts together in both orders, and the
dev server warns of two classes on one element that nothing orders. [Order](#order) has the rules,
and [Limits](#limits) the cases that aren't ordered.

ccss compiles `.ccss` files, CSS with composition, variants and themes, into plain CSS and a typed
TypeScript module per file. A Vite plugin compiles them as you import them: a class becomes an
export, a string of class names, or, when the class has variants, a function of them whose
arguments TypeScript checks. A production build splits the classes into atomic ones that
components share, and merges those always used together: there, `.card` above is two classes, one
for its background and one for the padding, which `.surface` has too.

ccss is experimental. This is version 0.1.0, and the language, the output and the plugin's options
can change from one release to the next.

## Platforms

The compiler is a native binary that installs with the plugin, for:

- Linux on x64 and arm64, with glibc 2.17 or later
- macOS on x64 and arm64

Each release's packages are installed in a fresh app on all four, which is then built, served and
typechecked. The Linux binaries are also run on glibc 2.17.

Not Windows, and not Linux with musl (Alpine): there the plugin stops with an error that names the
platforms above. The plugin needs Node 20.19+ or 22.12+, and Vite 8 or later.

## Quick start

The app in [`examples/vite`](examples/vite) is this quick start in full. `tools/tarball-check.sh`
installs it from the packed packages, then builds it, serves it and typechecks it.

**1. Install** the plugin and the runtime, beside Vite and TypeScript:

```sh
npm install @ccss-lang/runtime
npm install --save-dev vite @ccss-lang/vite-plugin typescript
```

**2. Add the plugin** to `vite.config.ts`:

```ts
import { defineConfig } from "vite"
import { ccss } from "@ccss-lang/vite-plugin"

export default defineConfig({
  plugins: [ccss()],
})
```

It compiles every `.ccss` file under `src/`.

**3. Write a class** in `src/button.ccss`:

<!-- examples/vite/src/button.ccss -->
```css
// A class with variants: its module exports a function of the variants, typed.
.button {
  padding: 0.5rem 1rem;
  margin-right: 0.5rem;
  border: none;
  border-radius: 6px;
  font: inherit;
  cursor: pointer;

  &:hover {
    opacity: 0.85;
  }

  @variants {
    intent {
      primary {
        background: var(--accent);
        color: var(--surface);
      }
      danger {
        background: #c62828;
        color: #ffffff;
      }
    }
  }
}
```

**4. Import it.** Each class is an export named after it, `.button` as `buttonStyles`:

<!-- examples/vite/src/main.ts -->
```ts
import { buttonStyles } from "./button.ccss"
import { cardStyles } from "./card.ccss"
```

`.button` has variants, so `buttonStyles` is a function of them that returns the class names to
put on an element:

<!-- examples/vite/src/main.ts -->
```ts
danger.className = buttonStyles({ intent: "danger" })
```

`buttonStyles({ intent: "loud" })` doesn't typecheck: `intent` is `"primary" | "danger"`. A class
without variants, such as `.card` in `src/card.ccss`, is a string: `app.className = cardStyles`.

**5. Typecheck.** The plugin writes each file's types into
`node_modules/.cache/vite-plugin-ccss/types`, mirroring `src/`. Two lines in `tsconfig.json` let
TypeScript find them:

<!-- examples/vite/tsconfig.json -->
```json
    "allowArbitraryExtensions": true,
    "rootDirs": ["src", "node_modules/.cache/vite-plugin-ccss/types"]
```

A build or the dev server fills that folder. On a fresh checkout, `ccss-types` fills it without
either, so run it before `tsc`:

<!-- examples/vite/package.json -->
```json
    "typecheck": "ccss-types && tsc --noEmit"
```

`ccss-check` does all of it in one command, for CI, a commit hook or a coding agent. It compiles
every `.ccss` file and lists what's wrong in all of them (while any doesn't parse, only those),
finds two classes that the app puts together in both orders, says which theme files are out of date,
and runs the project's own `tsc`, or `vue-tsc` or `svelte-check` where it has `.vue` or `.svelte`
files, over `tsconfig.json` and every config that refers to. It changes none of your files, and
exits 1 if anything but a warning is found.

With a path alias such as `@/` for `src/`, give the alias the mirror as a second target:
`"paths": { "@/*": ["./src/*", "./node_modules/.cache/vite-plugin-ccss/types/*"] }`.

**6. Run it.** `npx vite` starts the dev server with HMR for style changes.

**7. Build it.** `npx vite build` builds for production.

The compiler's own command, `ccss`, comes with the plugin in the `@ccss-lang/compiler` package. npm
makes it `npx ccss`; pnpm links only your own dependencies' commands, so with pnpm add it first:
`pnpm add -D @ccss-lang/compiler`.

## Themes

A theme is a set of custom properties chosen at runtime. An axis (`palette` here) has variants,
each a block of the properties it sets:

<!-- examples/vite/src/theme.ccss -->
```css
@palette[light] {
  --surface: #ffffff;
  --text: #1d1d1f;
  --accent: #2557d6;
}

@palette[dark] {
  --surface: #1d1d1f;
  --text: #f5f5f7;
  --accent: #7aa2ff;
}
```

Each block sets its properties on `:root[data-theme-palette="<variant>"]`, so classes use them with
`var(--text)`. The plugin serves a module, `virtual:ccss-themes`, that loads a variant's CSS and
sets the attribute:

<!-- examples/vite/src/main.ts -->
```ts
import { theme } from "virtual:ccss-themes"
```

<!-- examples/vite/src/main.ts -->
```ts
  await theme.apply("palette", next)
```

`theme.current("palette")` is the variant in use, and `theme.subscribe(listener)` hears each
change. Each `.ccss` file's theme blocks are one CSS file, loaded when one of its variants is first
applied: put each variant in a file of its own to load only the one in use. `@constants`, and a
file that has classes too, are in the page's main CSS.

The module's types are written beside the `.ccss` types, and a reference to them in
`src/vite-env.d.ts` brings them in. Then `theme.apply("palette", "sepia")` doesn't typecheck:

<!-- examples/vite/src/vite-env.d.ts -->
```ts
/// <reference path="../node_modules/.cache/vite-plugin-ccss/types/ccss-themes.d.ts" />
```

### The first frame

`theme.apply` can only run once the page's JavaScript has loaded, so a page that waits for it paints
its first frames without a theme. Name the variants a page can start in, in the plugin's `themes`
option:

<!-- examples/vite/vite.config.ts -->
```ts
    ccss({
      themes: { palette: { default: "light", light: "light", dark: "dark", storageKey: "palette" } },
    }),
```

Their CSS goes in the page's main CSS, and a script in the `<head>` sets `data-theme-palette` before
anything is painted, to the first of these the project has:

1. the variant stored in `localStorage` under `storageKey`, where `theme.apply` stores each choice
2. `light` or `dark`, as the visitor's `prefers-color-scheme` has it
3. `default`

Only `default` is required. Without a `storageKey` the choice isn't stored. To follow the visitor's
preference again, remove the key: the next load does. A page whose stored variant isn't one of those
named waits for that variant's CSS file before it paints.

The plugin puts the script in Vite's HTML pages, and `html.cspNonce` gives it the nonce a strict
Content-Security-Policy asks for. A framework that writes its own HTML doesn't use those pages. There,
import `virtual:ccss-themes` in the client's entry, which brings the CSS, and put its `themeScript`,
the script as a string, at the start of the `<head>`. In React:

```tsx
import { themeScript } from "virtual:ccss-themes"

<script nonce={nonce} dangerouslySetInnerHTML={{ __html: themeScript }} />
```

Where React renders the `<html>` too, give it `suppressHydrationWarning`: the script sets an attribute on
it before React starts.

A variant that's loaded later has the nonce of the page's `<meta property="csp-nonce" nonce="…">`,
as the CSS that Vite loads does.

### A class's own theme variables: `@inject`

`@inject` names properties a class takes from the theme. For each one ccss mints a variable named
after the class and the property, and sets the property to it:

```css
.card {
  @inject { background; }
}
```

compiles to `.card { background: var(--card-background); }`. Which axis a property belongs to is
set under `themeAxes` in the project's [`ccss.json`](#ccssjson):

```json
{ "themeAxes": { "palette": ["background", "color"] } }
```

With a `ccss.json`, the plugin writes the minted variables into every block of their axis, under
the class's name, as `unset`, and your own properties stay at the top. It does this as the dev
server or a build starts, and at each save:

```css
@palette[light] {
  --surface: #ffffff;

  /* card */
  --card-background: unset;
}
```

You fill in the values. The plugin keeps a value you've written, adds new variables as `unset`, and
removes those no `@inject` mints any more that are still `unset`. One you gave a value stays, at the
top of its block with your own properties: after renaming an injected property, move its value to
the new variable and delete the old line. The terminal says what it kept and what it removed. Your
comments stay with what they're on. It writes into your theme files, so they change on disk
as you work, but only into blocks you've written: it adds no block of its own.
For CI, `ccss-check` exits 1 when they're out of date, and so does
`npx ccss --theme-sync --check --src-dir src --config ccss.json`, which checks nothing else.

A property the same in every variant can be a constant instead:
`{ "themeAxes": { "palette": { "properties": ["background"], "constants": ["padding"] } } }`. Its
variable is written
once, into the axis's `@constants[palette] { }` block (write the block, empty, for it to fill),
which sets it on `:root` whatever the variant.

#### Writing the variables out

With `"inline": "injected"` in `ccss.json`, a production build writes out a minted variable whose value
the theme doesn't change. Where each variant has `--card-background: var(--accent)`, or `@constants` does,
`.card` is given `background: var(--accent)`, as a class that says so itself is, and `--card-background` is
in none of the CSS. Dev keeps every variable, and your theme files aren't changed.

A variable stays wherever its value could draw something else: where a variant sets it to another value
or not at all, where its name is written anywhere else in the project, where its value reads a variable
that's set on anything but `:root`, and where its value depends on where it's written (`url()`, `attr()`).

ccss sees the `.ccss` files and the reference sheets. Leave the setting out where a script, or a theme
from outside the project, sets or reads a minted variable. An axis is taken to have one of its
variants on.

## The language

A `.ccss` file is CSS, with `//` comments as well as `/* */` (a `//` comment starts after a `;`,
`{` or `}`: see [Limits](#limits)), and the additions below. With the default
[resolution](#ccssjson), every `.ccss` file under `src/` is one project, and a class name means one
class across all of them.

### Classes and their exports

A top-level class is an export of its file, named in camelCase with `Styles` after it:
`.button-group` is `buttonGroupStyles`.

| The class has | Its export | Use it as |
|---|---|---|
| no variants | a string of class names | `el.className = cardStyles` |
| variants | a function of the variants | `el.className = buttonStyles({ intent: "danger" })` |

The function takes the variants as an optional object, each optional, and any number of extra
class names after it (`string`, `false`, `null` or `undefined`; the falsy are dropped). A variant
whose options are `true` and `false` takes a boolean. Two files declaring the same class is an
error.

### Declarations

As in CSS, including `!important`, custom properties (`--gap: 4px;`) and the `;`: one goes
between two declarations, and a block's last may leave it out. `color: red` with no `;`, then
`background: blue` on the next line, is an error at `background`:
``a `;` is missing before `background`: declarations are separated by `;` ``. So is
`--fg: #f0f0f0` with no `;`, then `--red: #ff5555;` on the next line, though CSS would read it:
a custom property's value may hold a `:`, so `--fg`'s value would run on through `--red`'s and
`--red` would never be set.

A custom property's value is read only through `var()`. One in quotes (`"--brand"`,
`"var(--brand)"`) is text, and one bare where the property takes no name (`color: --brand`, or in
`calc()`) is a name: each is a warning that names the `var(--brand)` meant. A property that does
take a `--` name, such as `anchor-name: --tip`, isn't warned about.

What a browser would drop, or no element would match, is a warning too, with what to write
instead: a Sass or Less variable in a value (`$gap`, `@gap`); text joined to the class's name
(`&--primary`, `&__title`), which makes a class ccss exports nothing for; a top-level at-rule
CSS doesn't have (`@theme dark { … }` for `@theme[dark] { … }`, `@mixin`, `@utility`); and one of
ccss's own blocks (`@compose { … }`) inside a top-level `@layer` or `@media`, which is written out as
it stands.

A `var()` names a custom property that a `.ccss` file sets or declares, or that a
[reference sheet](#ccssjson) declares. Any other is an error at its name, in every build and in the
editor, with a fallback or without:
``unknown custom property `--acent`: no .ccss file or reference sheet declares it; did you mean `--accent`?``,
and how to declare it if not.
To declare a property that script sets, or that a class reads as an optional input, write
`@property --panel-width;` (or `@property --panel-width {}`). With no type and no initial value it
registers nothing, so the dev build writes it and production leaves it out; so does `@property
--panel-width type(*);` (or `{ syntax: "*"; inherits: true; }`), which registers what an
unregistered property already is: any value, inherited, no initial value. Any other is written as
is. The one-line form takes a type and an initial value, each optional, and is written as its
block, which browsers read: `@property --reach <length>: 0px;` is `@property --reach { syntax:
"<length>"; inherits: true; initial-value: 0px; }`, and `@property --tint: red;` the same with
`syntax: "*"`. A block that leaves out `syntax` or `inherits` is written with the draft's default
for it (`"*"`, `true`), which browsers need. In either form, an initial value holding `var()` or
`attr()` (or `inherit()`, `ident()`, `random-item()`) is an error, since those are valid only in a
property's value; so is a rule browsers drop and production can't write: a type with no initial
value or with `env()` in it (valid in the 2026 draft, but browsers read the 2024 Level 1), an
initial value that isn't of its type, a syntax that isn't one. A length relative to the element's
font or container (`1em`) with a type is valid in the draft and written as is, though Chrome 155
drops the rule.

### States

A block whose selector starts with `:`, `::` or `[` (an `&` before it is optional) applies to the
class in that state:

```css
.button {
  &:hover { opacity: 0.85; }
  [data-pressed] { transform: scale(0.98); }
  &::before { content: ""; }
}
```

Where two state blocks of a class set one property and both can match, the one written later wins,
as in CSS at equal specificity; a block naming more states (`&[data-a][data-b]`) wins over one
naming fewer, as specificity gives it. A class has one order of its states, its variant options
included: two blocks that order two states both ways and set one property differently are an
error. The states of a class it [composes](#composition-compose) count where the `@compose` is; where
they'd order two states against the class's own blocks, its own hold.

### Variants: `@variants` and `@compound`

`@variants` holds named variants, each a list of options, each option a block of what it adds:

```css
.button {
  @variants {
    intent {
      primary { background: var(--accent); }
      danger { background: #c62828; }
    }
    size {
      sm { font-size: 0.875rem; }
      lg { font-size: 1.125rem; }
    }
    @compound {
      intent[danger], size[lg] { font-weight: 700; }
    }
  }
}
```

An option's block holds what a class's does: declarations, state blocks, nested rules, `@media`,
`@compose` and `@inject`. `@compound` adds a block when every option it names is chosen. A variant
left out of the call applies none of its options.

### Composition: `@compose`

```css
.badge { padding: 2px 6px; }

.button {
  @compose { badge; }
}
```

`buttonStyles` then puts `badge`'s classes on the element with `button`'s. Any class in the
project can be composed, from any file. What the composed class writes, its state blocks, nested rules
and at-rule blocks included, applies where the `@compose` is written, as if written there: what
`button` writes before it loses to it, what it writes after it beats it, and of two composed classes
that set one property, the one listed later wins. The same holds in a variant option. The composed
class's own `@variants` stay with it. Inside a state block, `@compose` copies the composed class's
declarations into the state, at the same place.

`@compose` takes the classes of the project's reference sheets too (`references` in
[`ccss.json`](#ccssjson)), such as a library's, each by its name without CSS's escapes:

```css
.toolbar {
  @compose { p-2; w-1/2; hover:underline; }
  gap: 4px;
}
```

The rules that name the class are written with `toolbar`'s, as if it were a class of the project, and
everything above holds for it. It isn't exported, and the sheet still isn't written: a custom
property its rules read (`var(--spacing)`) has to be set on the page. In `"scoped"` resolution it needs
no `@import`. A project class of the same name is an error once the outside one is composed. Tailwind's
utilities, which are in no sheet, come from [its generator](#tailwind).

### Nested rules

A nested class means what it means in CSS: `.card { .title { … } }` styles a `.title` inside a
`.card`. `.title` is the project's one `.title` class: the file that declares it at the top level
exports `titleStyles`. If no file does, the one file that styles it nested exports it, and styling
it nested in two such files is an error. In `"scoped"` resolution, a file that styles it nested
exports it unless a file it `@import`s declares it.

Any other selector nests as in CSS too, joined to the class as a descendant unless it starts with a
combinator:

```css
.list {
  > li { padding: 4px; }
  a:focus-visible { outline: 2px solid; }
}
```

### At-rules

Inside a class, a variant option, a `@compound` or a nested selector: `@media`, `@supports` and
`@container`, around declarations, state blocks, nested rules and further at-rules. In a nested
selector one means what CSS nesting makes it: `> li { @media (min-width: 40rem) { padding: 8px; } }`
in `.list` is `@media (min-width: 40rem) { .list > li { padding: 8px; } }`. In a class or a variant
option, an at-rule block can also hold `@compose`: the composed class's declarations apply under the
at-rule, where the `@compose` is written.

At the top level of a file:

| You write | What it is |
|---|---|
| a rule with any other selector, such as `body { margin: 0; }` | written as is, in one of ccss's layers |
| `@media`, `@supports`, `@container`, `@keyframes` | written as is |
| `@property --x { … }`, `@property --x <type>: <value>;` | declares `--x` for `var()`; written as a block, or, when it registers nothing, in dev only |
| `@layer base { … }` | CSS for the app's layer (see [Cascade layers](#cascade-layers)) |
| `@constants { --radius: 6px; }` | custom properties on `:root`, always set |
| `@<axis>[<variant>] { … }` | a theme variant (see [Themes](#themes)) |
| `@constants[<axis>] { … }` | an axis's invariant properties on `:root` (see [Themes](#themes)) |
| `@import "./other.ccss";` | with `"resolution": "scoped"` in `ccss.json`, makes another file's classes composable |

### Order

A class reads as CSS reads a stylesheet: of two of its declarations that both apply, the more
specific wins, and of two equally specific, the one written later. Its declarations, state blocks,
nested rules and at-rule blocks count in the order written; `@variants` where it's written (an
option is a class of its own, as specific as the class); and what a composed class writes where the
`@compose` is (see [Composition](#composition-compose)). So
`.box { @media (min-width: 40rem) { padding: 8px; } padding: 4px; }` draws 4px at every width:
for the `@media` block to apply, write it after `padding: 4px`.

### A class passed in

Two classes on one element count in the order they're listed: where both set a property, the later
one wins, as if it were written after the other. So a class that a component is given wins over the
component's own:

```tsx
const Button = ({ className }) => <button className={buttonStyles({ intent: "danger" }, className)} />

<Button className={tightStyles} /> // .tight { padding: 0; } wins over .button's padding
```

The more specific still wins first: `.button`'s `&:hover` applies over what `.tight` declares for
every state, and a `&:hover` in `.tight` wins over it.

The browser is given the order in the CSS; nothing is worked out as the app runs. The Vite plugin
reads the app's `.jsx`, `.tsx`, `.js`, `.ts`, `.svelte`, `.vue` and `.astro` files, in `srcDir` and
`extraSrcDirs`, for the classes put together on one element, and follows a class from component to
component through the props it's passed in. In Vue, a class given to a component goes on its root
element, after the root's own, and is read as such.

Two places that put the same two classes in opposite orders can't both be kept, where the order
shows: the build says which it didn't keep, and `ccss-check` fails. Some classes are put together
where the plugin can't see it (see [Limits](#limits)). For those, the dev server looks at the class
lists of the page that's open, and warns of two classes that set one property with nothing to order
them.

Write a class's rules in it. `.button:hover { … }` at a file's top comes after every class, so it
would win over a `&:hover` in a class that `.button` is given, or in one that composes it; the same
goes for `.button` in a top-level `@media`. The build warns of both.

### Cascade layers

ccss writes every rule into a cascade layer and opens each stylesheet with the order of its layers,
the app's layer, `base`, first. So what you put in `@layer base { … }`, in a `.ccss` or a `.css`
file, sits under every ccss rule. CSS in no layer at all sits over every ccss rule, whatever its
specificity: a reset or a library's stylesheet loaded unlayered overrides ccss's classes. Put such
CSS in `@layer base`, or write it in ccss. The plugin's `appLayer` option renames `base`, or with
`false` leaves it out. Any other `@layer` in a `.ccss` file is an error, because ccss owns the
order.

## The Vite plugin

`ccss(options)` takes:

| Option | Default | |
|---|---|---|
| `srcDir` | `<root>/src` | Where the plugin looks for `.ccss` files. |
| `extraSrcDirs` | none | More folders compiled with `srcDir`, such as a package of shared components. |
| `appLayer` | `"base"` | The app's cascade layer; `false` for none. |
| `daemon` | `true` | In dev, keep one compiler process running between saves, so a save re-reads only the files that changed. |
| `cacheDir` | `<root>/node_modules/.cache/vite-plugin-ccss` | Where generated files go. |
| `binary` | the installed one | The compiler to run. |
| `themes` | none | The variant each theme axis starts in, so that the page's first frame has it ([The first frame](#the-first-frame)). |
| `debug` | `false` | Log what the plugin does. |

In dev, class names read like the source (`button--intent-danger`). A production build gives
classes short names after `ccss.json`'s `prefix`, merges classes that always appear together, and
writes one stylesheet for the project.

The plugin runs the compiler named by `binary`, else by the `CCSS_BINARY` environment variable,
else the one installed for your platform (or, in this repository, its own build), else a `ccss`
executable on `PATH`. It must be the plugin's own version.

### `ccss.json`

What the plugin, the build and the [language server](#editors) read is in the project's `ccss.json`, in
`srcDir` or beside `vite.config.ts` (the plugin reads `srcDir`'s first; the language server reads
the nearest above each file). Every key is optional, and any other key is an error:

| Key | Default | |
|---|---|---|
| `generators` | none | The programs that write reference sheets, by name. There's one, `tailwind`, whose `entry` is the app's Tailwind CSS file ([Tailwind](#tailwind)). |
| `inline` | `"none"` | `"injected"`: production writes out the values of the variables `@inject` mints, where the theme doesn't change them ([Writing the variables out](#writing-the-variables-out)). |
| `prefix` | two characters hashed from the package's name | Starts every class name in production, so two separately built stylesheets on one page don't collide. `""` for none, where no other stylesheet's classes are on the page. |
| `references` | none | Reference sheets: CSS files whose custom properties count as declared (set, or named by `@property`) and whose classes `@compose` takes ([Composition](#composition-compose)), read and never written out. Each is a path from `ccss.json`'s folder (`"./outside.css"`), a file of a package in `node_modules` (`"some-ui/dist/vars.css"`), or `{ "sheet", "package", "versions" }`. With the last, when the package installed isn't one of the versions (`"0.13"` is any 0.13.x), the build and the editor say so once. |
| `resolution` | `"global"` | `"global"`: one namespace for the whole project. `"scoped"`: a file composes only its own classes and those of the files it `@import`s, and two files may each have a class of the same name ([Scoped files](#scoped-files)). |
| `themeAxes` | none | Which theme axis each property an `@inject` names belongs to ([Themes](#a-classs-own-theme-variables-inject)). |

```json
{
  "resolution": "scoped",
  "themeAxes": { "palette": ["background", "color"] },
  "references": ["./outside.css", { "sheet": "./kobalte.css", "package": "@kobalte/core", "versions": ["0.13"] }]
}
```

### Scoped files

With `"resolution": "scoped"`, a file's classes are its own: `.title` in two files is two classes. In
dev each is written with its file's tag after it, as in `title_tfK9MB`: six characters hashed from your
package's name and the file's path in it. So take a class from its export. `.title` written in a test
or in another stylesheet doesn't match it, in dev or in production.

In a selector, `.title` is the file's own class, or else that of the last file it `@import`s that has
one. A class none of them has, such as a `.dark` your page sets, is written as it is.

Two kinds of name are still the whole page's: `@keyframes`, as in CSS, and `@inject`'s variables,
which are named after the class without its tag. Two files' `.title` that both inject `color` read one
`--title-color`.

### Tailwind

An app that has Tailwind 4 can compose its utilities and read its tokens. Name the generator in
`ccss.json`, with the CSS file that has `@import "tailwindcss"` and your `@theme`:

```json
{ "generators": { "tailwind": { "entry": "./app.css" } } }
```

```css
.card {
  @compose { p-4; rounded-lg; hover:shadow-md; dark:bg-brand/20; }
  border: 1px solid var(--color-gray-200);
}
```

The plugin runs the app's own Tailwind (from `@tailwindcss/vite`, `@tailwindcss/postcss`,
`@tailwindcss/cli` or `@tailwindcss/node`), on the names your `.ccss` files compose and nothing else.
Without the key, ccss never loads Tailwind.

- A composed utility is ccss's from there on: its declarations are optimized with your own, and
  [order](#composition-compose) settles them, the later in `@compose` winning, not Tailwind's own order.
  So a breakpoint goes after what it changes: `{ p-2; sm:p-4; }`. A production build says how much was
  left out because something later overrides it.
- The page gets what those utilities and your `var()`s need: the theme's variables, Tailwind's
  `@property` rules and its keyframes, and none that nothing uses. They're in the app's layer, under
  everything ccss writes, so your own `:root` can set a token again. Where a production build puts
  Tailwind's own stylesheet in the same file, a variable that sets isn't written twice.
- The page doesn't get Tailwind's reset (Preflight), or the utilities in your markup. Those come from
  Tailwind's own stylesheet, if the app loads it. Every ccss rule wins over that stylesheet's,
  whichever loads first, so a utility in the markup doesn't change what a ccss class on the element
  sets.
- A class of your own named as a utility you compose (`.flex-row`) is an error that names both. An app
  with many can keep them, and give Tailwind's a prefix: `@import "tailwindcss" prefix(tw)`, then
  `@compose { tw:flex-row; }`.
- What Tailwind makes can be composed, your `@utility`s and `@custom-variant`s included. A class the
  entry writes as a plain rule (`.btn { … }`) can't: move it to a `.ccss` file, or make it an
  `@utility`.
- `group` and `peer` are marks on another element, not utilities: put them in the markup, and compose
  `group-hover:p-4`.
- If the app loads Tailwind's own stylesheet, add `@source not "./**/*.ccss";` to the entry (a path from
  the entry), so that Tailwind doesn't also write a name it finds in a `.ccss` file's strings and
  comments.
- `var(--color-…)` is checked as any other: a token the theme doesn't have is an error.
- [In the editor](#editors), `@compose` completes Tailwind's utilities and variants, your `@utility`s and
  `@custom-variant`s included. A utility that's new to the project has a note until the file is saved,
  when the dev server makes it.

What's generated is in `node_modules/.cache/vite-plugin-ccss/generated/`. On a fresh checkout, a build, the
dev server or `ccss-types` writes the sheets, and the last two the names the editor completes; until
then, the editor says what's missing.

## Editors

- **Language server**: `npx ccss --lsp` gives completion, hover, go-to-definition, find references,
  rename (custom properties and theme variants), an outline, color swatches, formatting, the errors and
  warnings the build reports, an error for a `var()` no `.ccss` file or reference
  sheet declares, and a quick fix for each "did you mean". A library's classes and tokens are
  completed with their rules and values once its stylesheet is one of the
  [`references`](#ccssjson), and [Tailwind's](#tailwind) once it's a generator. Setup is in
  [`editors/`](editors/).
- **VS Code**: the [CCSS extension](https://marketplace.visualstudio.com/items?itemName=ccss.ccss),
  with highlighting and the language server. Its source is in [`editors/vscode/`](editors/vscode/).
- **Helix** and **Zed**: the same, from [`editors/helix/`](editors/helix/) and
  [`editors/zed/`](editors/zed/).
- **CodeMirror 6**: `@ccss-lang/codemirror`, the language with highlighting, folding and
  completion.
- **Tree-sitter**: the grammar in [`tree-sitter-ccss/`](tree-sitter-ccss/).
- **Formatter**: `npx ccss <file.ccss> --format` rewrites a file in place, and an editor formats
  through the language server.
- **Coding agents**: `npx skills add ccss-lang/ccss` installs the skill in
  [`skills/ccss/`](skills/ccss/SKILL.md), and `npx ccss --guide` prints it.

## Limits

- **A `//` comment starts after a `;`, `{` or `}`.** A `//` comment runs to the end of its line,
  and it can start only after a `;`, `{` or `}` (on that line or a later one) or at the top of a
  file. Anywhere else, in a declaration, a selector or an at-rule's condition, it's an error at the
  `//`. So a declaration's comment goes after its `;`, and a URL in a value goes in `url(…)` or in
  quotes (`--docs: https://example.com/x;` is an error). In parentheses, brackets and quotes a `//`
  is text, not a comment. `/* */` comments go anywhere, a value included, as in CSS. When a `//`
  comment follows a block's last declaration, even on a line of its own, that declaration needs
  its `;`.
- **A data URL in a rule goes in quotes.** In a rule's declaration, an unquoted `url(…)` that
  holds a `;`, as a data URL does (`url(data:image/png;base64,…)`), doesn't compile: the value
  ends at the `;`. Quote it: `url("data:image/png;base64,…")`.
- **Unlayered CSS wins.** CSS outside any cascade layer beats every ccss rule, whatever its
  specificity. Put resets and third-party stylesheets in `@layer base` (see
  [Cascade layers](#cascade-layers)).
- **A nested class is a descendant.** `.card { .title { … } }` styles `.title` elements inside a
  `.card`; it doesn't make a new class private to `.card`. A class name is one class across the
  project.
- **In a block, `@compose` takes declarations alone.** In a state block, a nested class or an at-rule
  block it copies the composed class's own declarations. A class with variants, state blocks, nested
  rules or at-rule blocks is an error there.
- **`@compose` doesn't order two `!important`s.** Where a class and one it composes, or two it
  composes, both set a property with `!important`, the class written later in the file wins,
  wherever the `@compose` is written; between two files, the one whose sheet loads last. One
  `!important` beats declarations without it, as in CSS. The build warns where two meet. Don't use
  `!important` to make one class win over another: write the winner later. It's for styles ccss
  doesn't control, such as inline styles set by a script.
- **A reference sheet's class comes alone.** Another class its rules name stays as written:
  `.btn.btn-lg { … }`, for a composed `btn-lg`, needs `btn` itself on the element, composed or not. A
  class with a rule under an at-rule other than `@media`, `@supports` and `@container`, such as
  `@starting-style`, is an error, and so is one with states, at-rules or nested rules in the `@compose`
  of a state block, a nested class or an at-rule block, which copies declarations alone.
- **Some classes can't be followed to the element they're put on.** A class name stored in state, in
  a context or in a store (state that picks a variant, sets a data attribute or chooses between
  classes is fine), one given by `cloneElement`, props split by a function that isn't named for them
  (Solid's `splitProps`), and a component that nothing imports by name (Nuxt's auto-imports, a
  component looked up as the app runs) aren't read for [the order of a class passed
  in](#a-class-passed-in), and neither is anything in `"scoped"` resolution or without the Vite
  plugin. The two classes are then in the order they'd have had, which can differ between dev and
  production. The dev server's warning needs a `.ccss` import that runs in the page, so an Astro
  page with no script of its own gets none.
- **No rule named for an id.** `#main { … }` is an error that says what to write: `.main`, or, to
  style the element whose id is `main`, `#main { … }` inside `@layer base { … }`.
- **No `@scope`.** A `.ccss` file with `@scope` doesn't compile
  (`` `@scope` isn't supported yet ``).
- **In the editor, a new class with a value of your own is unknown until it's saved.** Tailwind lists its
  names, but not what brackets can hold: `w-[13px]` and `data-[state=open]:p-4` aren't completed, and
  each is an error until the dev server has made it, at the save.
- **Theme types by reference.** The types of `virtual:ccss-themes` come from a generated file in
  `node_modules/.cache`, brought in by a `/// <reference path>`, so they exist only after a build,
  the dev server or `ccss-types` has run.

## Contributing

Building, testing and the layout of this repository are in [CONTRIBUTING.md](CONTRIBUTING.md).

## License

MIT: see [LICENSE](LICENSE).

<br>

<p align="center">
  <a href="https://tragedylabs.com">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset=".github/logo/tragedy-labs-on-dark.svg">
      <img src=".github/logo/tragedy-labs-on-light.svg" alt="Tragedy Labs" height="56">
    </picture>
  </a>
  <br>
  Made by <a href="https://tragedylabs.com">Tragedy Labs</a>
</p>
