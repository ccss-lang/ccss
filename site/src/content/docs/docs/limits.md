---
title: Limits
description: What ccss doesn't do yet, and what differs from CSS.
---

## Not supported

- Vite before 8, and bundlers other than Vite
- Windows, and Linux with musl, such as Alpine
- `@scope` in a `.ccss` file

## `@compose`

- **In a state, a nested class or a media query, it takes plain declarations only.** A class with states,
  variants, nested rules or media queries is an error there.
- **It doesn't order two `!important`s.** Where a class and one it composes both set a property with
  `!important`, the class written later in the file wins, wherever the `@compose` is. Between two files, it's
  the one whose CSS loads last. ccss [warns](/docs/order/#important) of it.
- **Composing a class from a reference sheet doesn't add the others in its selector.** For
  `.btn.btn-lg { … }`, composing `btn-lg` doesn't add `btn`: compose both, or put it on the element.

## A class passed to a component

It [wins over the component's own](/docs/order/#a-class-passed-to-a-component) where the Vite plugin can
follow it from one to the other. It can't follow:

- a class name stored in state, a context or a store, or given by `cloneElement`. State that picks a variant,
  sets a data attribute or chooses between classes is fine
- props split by Solid's `splitProps`
- a component that isn't imported by name, such as Nuxt's auto-imports
- any class with `"resolution": "scoped"`

Two `!important`s aren't put in order either, which is a [warning](/docs/order/#important).

## Differences from CSS

- **No rule for an id.** `#main { … }` is an error. Use a class, or put the rule in `@layer base`.
- **A `//` comment starts after a `;`, `{` or `}`.** Elsewhere it's an error, so a comment on a declaration
  goes after its `;`.
- **A URL in a value goes in quotes or `url(…)`**, because of `//`. A data URL goes in both:
  `url("data:image/png;base64,…")`.
- **A `;` goes between declarations.** Leaving one out is an error at the next line, even after a custom
  property, where CSS would read on.
- **A bare `:hover` or `[attribute]` is a state of the class**, where CSS nesting would look inside it. See
  [States](/docs/selectors/#states).

## In the editor

- A Tailwind class with a value of its own, such as `w-[13px]`, isn't completed, and is marked unknown until
  you save with the dev server running.
- The types of `virtual:ccss-themes` exist only after the dev server, a build or `ccss-types` has run.
