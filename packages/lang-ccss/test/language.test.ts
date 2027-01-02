import { describe, it, expect } from "vitest";
import { EditorState } from "@codemirror/state";
import { ensureSyntaxTree, foldable, getIndentation, syntaxTree } from "@codemirror/language";
import { ccss, ccssLanguage } from "../src/index";

const doc = `.button {
  @variants {
    style {
      primary {
        color: purple;
      }
    }
  }
  @compose {
    material-base;
  }
}
`;

/** A state whose whole document is parsed. A new state parses for 20 ms at most, which a slow machine
 * can exceed; the update makes the state take up the tree that `ensureSyntaxTree` finished. */
function state(text = doc) {
  const created = EditorState.create({ doc: text, extensions: [ccss()] });
  expect(ensureSyntaxTree(created, text.length, 5000)).not.toBeNull();
  return created.update({}).state;
}

describe("ccss() language support", () => {
  it("installs the CCSS language", () => {
    const s = state();
    expect(s.facet(EditorState.languageData).length).toBeGreaterThan(0);
    expect(syntaxTree(s).type.name).toBe("StyleSheet");
    expect(ccssLanguage.isActiveAt(s, 0)).toBe(true);
  });

  it("folds @variants, axis, option and @compose blocks", () => {
    const s = state();
    const lineEnd = (n: number) => s.doc.line(n).to;
    // `foldable` returns the range to hide for the line a block opens on.
    for (const line of [1, 2, 3, 4, 9]) {
      const range = foldable(s, s.doc.line(line).from, lineEnd(line));
      expect(range, `line ${line} should fold`).not.toBeNull();
    }
    // A plain declaration line has nothing to fold.
    expect(foldable(s, s.doc.line(5).from, lineEnd(5))).toBeNull();
  });

  it("indents inside nested CCSS blocks", () => {
    // Cursor at the start of an empty line inside `primary { … }`.
    const text = ".b {\n  @variants {\n    style {\n      primary {\n\n      }\n    }\n  }\n}\n";
    const s = state(text);
    const pos = text.indexOf("\n\n") + 1;
    expect(getIndentation(s, pos)).toBe(8);
  });

  it("exposes // and /* */ as comment tokens", () => {
    const s = state();
    const data = s.languageDataAt<{ line?: string; block?: { open: string } }>("commentTokens", 0)[0];
    expect(data?.line).toBe("//");
    expect(data?.block?.open).toBe("/*");
  });
});
