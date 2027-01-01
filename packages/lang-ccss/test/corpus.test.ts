import { describe, it, expect } from "vitest";
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { delimiter, join, relative, resolve } from "node:path";
import { ccssLanguage } from "../src/index";

const pkgRoot = resolve(__dirname, "..");
const repoRoot = resolve(pkgRoot, "../..");

/** Every `.ccss` file under `dir`, recursively. */
function walk(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (name === "node_modules") continue;
    if (statSync(p).isDirectory()) walk(p, out);
    else if (name.endsWith(".ccss")) out.push(p);
  }
  return out;
}

/** Error nodes in the parse of `src`, with a little context around each. */
function parseErrors(src: string): string[] {
  const tree = ccssLanguage.parser.parse(src);
  const errors: string[] = [];
  tree.iterate({
    enter(n) {
      if (!n.type.isError) return;
      const line = src.slice(0, n.from).split("\n").length;
      const ctx = src.slice(Math.max(0, n.from - 30), n.to + 20).replace(/\n/g, "⏎");
      errors.push(`line ${line}: …${ctx}…`);
    },
  });
  return errors;
}

/**
 * Corpus sources: the repository's own files, and those in the directories
 * `CCSS_CORPUS` names (as `PATH` names its own), an app's say.
 * tree-sitter-ccss's corpus test reads the same.
 */
const sources: { label: string; files: string[] }[] = [];

sources.push({ label: "fixtures", files: walk(join(pkgRoot, "test/fixtures")) });

for (const f of ["compiler/src/example.ccss", "tree-sitter-ccss/example.ccss"]) {
  const p = join(repoRoot, f);
  if (existsSync(p)) sources.push({ label: f, files: [p] });
}

// A block's last declaration and a list's last item without their `;`: the cases the compiler's
// and ccss-theme's tests read too.
const lastSemicolon = "compiler/tests/fixtures/last-semicolon";
sources.push({ label: lastSemicolon, files: walk(join(repoRoot, lastSemicolon)) });

for (const dir of (process.env.CCSS_CORPUS ?? "").split(delimiter).filter(Boolean)) {
  sources.push({ label: dir, files: walk(dir) });
}

describe("CCSS Lezer parser", () => {
  for (const { label, files } of sources) {
    describe(label, () => {
      for (const file of files) {
        it(relative(repoRoot, file), () => {
          const errors = parseErrors(readFileSync(file, "utf8"));
          expect(errors, errors.join("\n")).toEqual([]);
        });
      }
    });
  }

  it("reads a `//` in brackets, a string or a composed name as text", () => {
    const src = readFileSync(join(pkgRoot, "test/fixtures/edges.ccss"), "utf8");
    const comments: string[] = [];
    ccssLanguage.parser.parse(src).iterate({
      enter: (n) => void (n.name.endsWith("Comment") && comments.push(src.slice(n.from, n.to))),
    });
    expect(comments.slice(-3)).toEqual([
      "// a comment", "/* a comment */", "/* one straight after */",
    ]);
  });

  it("names the CCSS nodes the highlighter styles", () => {
    const seen = new Set<string>();
    for (const file of ["constructs.ccss", "edges.ccss"]) {
      const src = readFileSync(join(pkgRoot, "test/fixtures", file), "utf8");
      ccssLanguage.parser.parse(src).iterate({ enter: (n) => void seen.add(n.name) });
    }
    for (const name of [
      "ImportStatement", "ImportPath", "TokensStatement", "ThemeStatement",
      "ThemeAxis", "ThemeVariant", "VariantsStatement", "VariantBlock",
      "VariantName", "VariantOption", "VariantOptionName", "CompoundStatement",
      "CompoundOption", "CompoundVariantKey", "ComposeStatement", "ComposeItem",
      "ComposeToken", "InjectStatement", "InjectItem", "InjectProperty",
      "PropertyStatement", "PropertyType", "LayerStatement", "LayerName",
      "LineComment", "KeyframesStatement", "MediaStatement", "RuleSet", "Declaration",
    ]) {
      expect(seen.has(name), `missing node ${name}`).toBe(true);
    }
  });
});
