---
title: Composition
description: Build a class from other classes with @compose.
---

`@compose` gives a class another class's styles:

```ccss
.surface {
  background: white;
  border-radius: 8px;
  padding: 1rem;
}

.card {
  @compose { surface; }
  padding: 2rem;
}
```

`cardStyles` puts both classes on the element. It can compose any class in the project, from any file,
with no import. List several with a `;` after each: `@compose { surface; bordered; }`.

## The later one wins

What a composed class writes applies where the `@compose` is, as if you had written it there. That goes for
its states, nested classes and media queries too:

- What the class writes before the `@compose` loses to it.
- What it writes after the `@compose` wins over it. So `.card` above has `2rem` of padding.
- Of two composed classes, the one listed later wins.

This is settled at compile time. The order in which stylesheets load, or class names appear on the
element, doesn't change it.

The other class's variants aren't part of it: you get that class as it looks with no option chosen.

## In a state, a variant or a media query

```ccss
.raised {
  box-shadow: 0 4px 12px rgb(0 0 0 / 0.2);
}

.tile {
  padding: 1rem;

  &:hover {
    @compose { raised; }
  }

  @media (min-width: 40rem) {
    @compose { raised; }
  }
}
```

In a state such as `:hover`, a nested class or a media query, `@compose` takes only a class of plain
declarations. One with states, variants, nested rules or media queries is an error there.

In a variant's option, `@compose` works as it does in the class. What the option composes wins over what the
class writes and composes before its `@variants`.

## Classes from other libraries

`@compose` also takes the classes of a stylesheet you didn't write in ccss. Name the sheet under
[`references`](/docs/ccss-json/) in `ccss.json`. For Tailwind's utilities, see
[Tailwind](/docs/tailwind/).

The cases `@compose` doesn't handle yet are listed in [Limits](/docs/limits/).
