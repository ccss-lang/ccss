# A Vite app styled with ccss

The repository README's quick start, as an app. ccss isn't on npm yet, so don't run `npm install`
here: this project hasn't published the names in `package.json`, and the registry would install
whatever someone else has published under them.

To run it, build the packages and install them into a copy of this app with
`tools/tarball-check.sh --keep`, from the repository's root. It prints its scratch folder, whose
`app-npm` and `app-pnpm` are installed copies (with the check's additions) to run `npx vite` in.
