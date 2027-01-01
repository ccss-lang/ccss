# @ccss-lang/compiler

The compiler for [ccss](https://github.com/ccss-lang/ccss#readme): CSS with variants, composition
and themes, compiled to plain CSS and typed TypeScript. This package finds the native binary for your
machine and gives you the `ccss` command.

In a Vite app, install
[`@ccss-lang/vite-plugin`](https://www.npmjs.com/package/@ccss-lang/vite-plugin)
instead: it brings this package with it. Add this one yourself when you want the command and use
pnpm, which links only your own dependencies' commands:

```sh
pnpm add -D @ccss-lang/compiler
```

```sh
npx ccss --guide                    # how to write ccss, on one page
npx ccss src/button.ccss --format   # formats a file in place
npx ccss --lsp                      # the language server, for an editor
npx ccss --help                     # every mode and flag
```

There are binaries for Linux (x64 and arm64, glibc 2.17 or later) and macOS (x64 and arm64). There are
none for Windows, or for Linux with musl (Alpine).

ccss is experimental: the language and the output can change from one release to the next.
