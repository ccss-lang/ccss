---
title: States, nesting and at-rules
description: Pseudo-classes, attributes, nested selectors and media queries inside a class.
---

Inside a class, these work as they do in CSS nesting, with one difference in how a state is written.

## States

```ccss
.button {
  &:hover { opacity: 0.85; }
  &::before { content: ""; }
  [data-pressed] { transform: scale(0.98); }
}
```

A block whose selector starts with `:`, `::` or `[` is the class itself in that state, with or without
the `&`. This is where ccss differs from CSS, which reads a bare `[data-pressed]` or `:hover` as
something inside the button.

Where two states can both match, the one written later wins. One that names more states
(`&[data-a][data-b]`) wins over one that names fewer.

## Nested selectors

```ccss
.list {
  > li { padding: 4px; }
  a:focus-visible { outline: 2px solid; }
}
```

## Nested classes

A nested class is styled only inside the class around it:

```ccss
.card {
  .title { font-weight: 700; }
}
```

It's exported too, here as `titleStyles`. `.title` is still one class for the whole project, not one that
belongs to `.card`. If a file also declares `.title` at the top level, that file exports it.

## At-rules

`@media`, `@supports` and `@container` go inside a class, a variant's option or a nested selector:

```ccss
.sidebar {
  display: none;

  @media (min-width: 60rem) {
    display: block;
  }
}
```

## At the top of a file

| You write | It is |
|---|---|
| `body { margin: 0; }`, or any selector that isn't one class | written as is |
| `@media`, `@supports`, `@container`, `@keyframes` | written as is |
| `@constants { --radius: 6px; }` | custom properties that are always set |
| `@palette[dark] { … }` | a variant of a [theme](/docs/themes/) |
| `@property --x;` | declares a [custom property](/docs/classes/#custom-properties) |
| `@layer base { … }` | CSS that sits [under every ccss class](/docs/order/#layers) |

## Comments

`/* */` comments go anywhere. A `//` comment runs to the end of its line, and starts after a `;`, `{` or
`}`.

## Coming from Sass or Tailwind

ccss has none of these. The compiler stops or warns at each:

| Instead of | Write |
|---|---|
| `$gap`, `@gap` | `--gap: 4px;`, and read it with `var(--gap)` |
| `&--primary { … }` | a [variant](/docs/classes/#variants) |
| `&__title { … }` | a nested class, `.title { … }` |
| `@mixin big { … }`, `@utility big { … }` | a class, `.big { … }`, and `@compose { big; }` where you use it |
| `@include big;`, `@apply big;` | `@compose { big; }` |
| `@theme dark { … }` | `@theme[dark] { … }` |
