---
title: Theme variables
description: Give a component its own design tokens in every theme with @inject.
---

A component often needs colors of its own: a toast's background, say, that no shared variable covers.
List them in `@inject`, and ccss makes a theme variable for each:

```ccss title="src/toast.ccss"
.toast {
  @inject { background; color; }
  padding: 1rem;
}
```

ccss names a variable after the class and the property, and sets the property to it:
`background: var(--toast-background)`. Say which axis each property belongs to in `ccss.json`:

```json title="ccss.json"
{
  "themeAxes": { "palette": ["background", "color"] }
}
```

The plugin then adds the variables to every block of that axis, for you to fill in:

```ccss title="src/theme.ccss"
@palette[light] {
  --surface: #ffffff;

  /* toast */
  --toast-background: unset;
  --toast-color: unset;
}
```

It does this when the dev server starts, when a build starts, and each time you save. It writes only into
blocks you've already written, and it leaves your values alone:

- A new variable is added as `unset`.
- One that's no longer needed is removed if it's still `unset`.
- One you gave a value stays, moved to the top of its block. After you rename an injected property, move the
  value to the new variable and delete the old line.
- Your comments stay with what they're on.

The terminal says what it kept and what it removed.

## The same value in every variant

A property that doesn't change between variants can be a constant:

```json title="ccss.json"
{
  "themeAxes": {
    "palette": { "properties": ["background", "color"], "constants": ["padding"] }
  }
}
```

Its variable is written once, in the axis's `@constants[palette] { }` block. Write the block, empty, for the
plugin to fill.

## In CI

[`ccss-check`](/docs/command-line/#check-a-project) fails when a theme file is out of date, and checks the
rest of the project too. To check only the theme files:

```sh
npx ccss --theme-sync --check --src-dir src --config ccss.json
```
