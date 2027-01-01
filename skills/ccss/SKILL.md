---
name: ccss
description: Write styles in a project that uses ccss, where `.ccss` files compile to CSS and typed TypeScript exports (`@ccss-lang/vite-plugin`). Use when creating or changing a `.ccss` file, or code that imports one.
---

# Writing ccss

A `.ccss` file is CSS with variants, composition and themes added. Each class is a TypeScript
export of its file. The compiler's errors give the place, so write, check and correct. This page
holds what the errors and the files around you don't say.

## A component

```css
@property --toast-width;

.toast {
  @compose { card; }
  width: var(--toast-width);
  padding: 12px;

  &:hover { opacity: 0.9; }
  .toast-title { font-weight: 700; }

  @variants {
    tone {
      info { color: var(--accent); }
      error { color: #c62828; }
    }
    dismissible {
      true { padding-right: 2rem; }
    }
  }
}
```

```ts
import { toastStyles, toastTitleStyles } from "./toast.ccss"

el.className = toastStyles({ tone: "error", dismissible: true })
title.className = toastTitleStyles
el.style.setProperty("--toast-width", "20rem")
```

- `.toast` is exported as `toastStyles`: a function of its variants, or a string for a class with
  none. More class names go after the variants: `toastStyles({ tone }, extra)`.
- A variant whose options are `true` and `false` takes a boolean. A variant left out of the call
  applies none of its options.
- A nested class is exported too. It's styled only inside the class it's nested in.
- `@compose` gives a class what another class writes, from any file: its declarations, states and
  nested classes, but not its variants. It counts as if written there, so of two equally specific
  the later wins, and a composed `:hover` still wins over a plain declaration after it. It takes a
  class, not one of a class's variant options: for another look of a component, add a variant to
  it. In a state, a nested class or an at-rule it takes only a class of plain declarations: one
  with states, variants, nested rules or at-rules is an error.
- Every `var()` names a property that a `.ccss` file sets or declares. `@property --name;`
  declares one that script sets.

## What no error catches

- **A class name written as a string.** Production renames every class, so `class="toast"` or
  `classList.add("toast-title")` works in dev and matches nothing in a build. A class name in
  code comes from an import.
- **CSS in no layer.** Every ccss rule is in a cascade layer, so a reset or a library's stylesheet
  loaded from a plain `.css` file overrides ccss's classes, whatever its specificity. Write a
  reset in a `.ccss` file, or wrap the `.css` in `@layer base { … }`.

## Check

```sh
npx ccss-check                     # compiles every .ccss file, then typechecks its uses
npx vite build                     # the production build
npx ccss src/toast.ccss --format   # formats the file in place
```

With pnpm, `npx ccss` works only in a project that lists `@ccss-lang/compiler` itself. In one that
doesn't, it asks npm for an unrelated package named `ccss`, so leave it out.
