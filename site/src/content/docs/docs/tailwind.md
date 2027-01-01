---
title: Tailwind
description: Compose Tailwind 4's utilities and read its theme variables in ccss.
---

An app that has Tailwind 4 can use its utilities in `@compose` and its theme variables in `var()`. Point
`ccss.json` at the CSS file that imports Tailwind:

```json title="ccss.json"
{ "generators": { "tailwind": { "entry": "./app.css" } } }
```

```ccss title="src/card.ccss"
.card {
  @compose {
    p-4;
    rounded-lg;
    hover:shadow-md;
    dark:bg-brand/20;
  }

  border: 1px solid var(--color-gray-200);
}
```

ccss runs your app's own Tailwind, only on the names your `.ccss` files use. Without the key, it never loads
Tailwind.

## Good to know

- **The later utility wins**, as with any [composed class](/docs/composition/), not Tailwind's own order. So a
  breakpoint goes after what it changes: `{ p-2; sm:p-4; }`.
- **ccss classes win over utilities in your markup**, whichever stylesheet loads first.
- **ccss writes only what those utilities need:** their theme variables, `@property` rules and keyframes.
- **Tailwind's reset isn't included.** It comes with Tailwind's own stylesheet, if you load that.
- **`group` and `peer` stay in the markup**, because they mark a different element from the one being styled.
  Compose the utility that reads them: `group-hover:p-4`.

## If a name is taken

A class of your own with the same name as a utility you compose, such as `.flex-row`, is an error that
names both. To keep yours, give Tailwind's a prefix:

```css title="src/app.css"
@import "tailwindcss" prefix(tw);
```

Then compose `tw:flex-row`.

## Your own utilities

Your `@utility` and `@custom-variant` rules can be composed. A class the entry writes as a plain rule,
`.btn { … }`, can't: move it to a `.ccss` file, or make it an `@utility`.

## Using Tailwind's stylesheet as well

Tell Tailwind to skip `.ccss` files, so it doesn't write utilities for the names it finds in them. The path is
from the file you write it in:

```css title="src/app.css"
@source not "./**/*.ccss";
```
