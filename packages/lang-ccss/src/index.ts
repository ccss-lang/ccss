import { parser } from "./parser.js";
import {
  LRLanguage,
  LanguageSupport,
  indentNodeProp,
  continuedIndent,
  foldNodeProp,
  foldInside,
} from "@codemirror/language";
import { defineCSSCompletionSource } from "@codemirror/lang-css";
import type { CompletionSource } from "@codemirror/autocomplete";

/**
 * A language provider based on the Lezer CCSS parser.
 *
 * Structure follows `@codemirror/lang-css`'s `cssLanguage`; only the parser,
 * the folded node set and the comment tokens differ.
 */
export const ccssLanguage = LRLanguage.define({
  name: "ccss",
  parser: parser.configure({
    props: [
      indentNodeProp.add({
        Declaration: continuedIndent(),
      }),
      foldNodeProp.add({
        "Block KeyframeList VariantsBlock VariantOptionList CompoundBlock ComposeBlock InjectBlock":
          foldInside,
      }),
    ],
  }),
  languageData: {
    commentTokens: { block: { open: "/*", close: "*/" }, line: "//" },
    indentOnInput: /^\s*\}$/,
    wordChars: "-",
  },
});

/**
 * CSS property, variable and value keyword completion, reused from
 * `@codemirror/lang-css`. The CCSS tree keeps the CSS node names it inspects.
 */
export const ccssCompletionSource: CompletionSource = defineCSSCompletionSource(
  (node) => node.name == "VariableName",
);

/** Language support for CCSS. */
export function ccss(): LanguageSupport {
  return new LanguageSupport(
    ccssLanguage,
    ccssLanguage.data.of({ autocomplete: ccssCompletionSource }),
  );
}
