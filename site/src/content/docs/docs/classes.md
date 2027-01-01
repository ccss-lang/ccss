---
title: Classes and variants
description: What a .ccss file exports, and how variants become typed options.
---

A top-level class is an export of its file, named in camelCase with `Styles` after it. `.button-group`
is `buttonGroupStyles`.

| The class has | Its export is | Use it as |
|---|---|---|
| no variants | a string of class names | `el.className = cardStyles` |
| variants | a function of the variants | `el.className = buttonStyles({ intent: "danger" })` |

By default class names are shared across the project, so declaring the same top-level class in two files is
an error. [`resolution`](/docs/ccss-json/#resolution) changes that.

:::caution
Always use the export, never the class's name in a string. Production renames every class, so
`class="card"` works in dev and matches nothing in a build.
:::

## Variants

`@variants` holds named variants. Each has options, and each option is a block of what it adds:

```ccss
.button {
  padding: 0.5rem 1rem;

  @variants {
    intent {
      primary { background: #2557d6; }
      danger { background: #c62828; }
    }
    size {
      sm { font-size: 0.875rem; }
      lg { font-size: 1.125rem; }
    }
    busy {
      true { opacity: 0.6; }
    }
  }
}
```

```ts
buttonStyles({ intent: "danger", size: "lg" })
buttonStyles({ intent: "primary", busy: isSaving })
buttonStyles()
```

- Every variant is optional. One you leave out applies none of its options.
- A variant whose options are `true` and `false`, or either alone, takes a boolean.
- An option can hold anything a class can: declarations, states, nested rules, `@media` and
  `@compose`.

## Combinations

`@compound` adds a block when every option it names is chosen:

```ccss
.tag {
  @variants {
    tone {
      quiet { color: #555555; }
      loud { color: #c62828; }
    }
    size {
      sm { font-size: 0.75rem; }
      lg { font-size: 1rem; }
    }
    @compound {
      tone[loud], size[lg] { font-weight: 700; }
    }
  }
}
```

## Adding other class names

Any number of class names can follow the variants. `false`, `null` and `undefined` are dropped:

```ts
buttonStyles({ intent: "danger" }, isWide && wideStyles, props.className)
```

The later ones win: see [A class passed to a component](/docs/order/#a-class-passed-to-a-component).

## Custom properties

A `var()` has to name a custom property that some `.ccss` file sets or declares. A misspelled one is an
error, in the build and in the editor:

```text
unknown custom property `--acent`: no .ccss file or reference sheet declares it; did you mean `--accent`?
If not, declare it with a value in `@constants { … }` or a theme, or, if a script sets it, with
`@property --acent;`
```

When a script sets the property, declare it with `@property`:

```ccss
@property --progress;

.bar {
  width: var(--progress);
}
```

```ts
el.style.setProperty("--progress", "40%")
```

A type and an initial value can follow the name, `@property --reach <length>: 0px;`, and register the
property with the browser as CSS's own `@property` block does. The block form works too.
