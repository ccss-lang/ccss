# Changelog

## Unreleased

- `ccss-check` fails where the app puts two classes together in both orders, since only one can be
  kept. It follows the app's imports with its Vite config, so the plugins in it have their `config`
  hooks run.
- Two classes put together in both orders are reported only where the order shows: not where they set
  a property to the same value, or where specificity settles it. The message has the column, and says
  what to do.
- `"inline": "injected"` in `ccss.json`: production writes the value in place of a variable that
  `@inject` mints, where every variant of the theme sets it to the same one.
- A warning for a class's rule written outside it (`.button:hover { … }` at a file's top) that wins
  over a class written to win over its own.
- A warning for two classes that meet and set a property with `!important`, which ccss doesn't put in
  order.

## 0.1.0 (2027-01-01)

The first release. ccss is experimental: the language, the output and the plugin's options can change
from one release to the next, and each change will be listed here.
