/* Highlighting tags for the CCSS tree. The CSS half is @lezer/css 1.3.8's
   highlight.js (MIT, Marijn Haverbeke); the CCSS half mirrors
   tree-sitter-ccss/queries/highlights.scm so both editors colour a file the
   same way. */

import {styleTags, tags as t} from "@lezer/highlight"

export const ccssHighlighting = styleTags({
  // ── CSS (unchanged from @lezer/css) ──────────────────────────────────────
  "AtKeyword import charset namespace keyframes media supports font-feature-values": t.definitionKeyword,
  "from to selector scope MatchFlag": t.keyword,
  NamespaceName: t.namespace,
  KeyframeName: t.labelName,
  KeyframeRangeName: t.operatorKeyword,
  TagName: t.tagName,
  ClassName: t.className,
  PseudoClassName: t.constant(t.className),
  IdName: t.labelName,
  "FeatureName PropertyName": t.propertyName,
  AttributeName: t.attributeName,
  NumberLiteral: t.number,
  KeywordQuery: t.keyword,
  UnaryQueryOp: t.operatorKeyword,
  "CallTag ValueName FontName": t.atom,
  VariableName: t.variableName,
  Callee: t.operatorKeyword,
  Unit: t.unit,
  "UniversalSelector NestingSelector": t.definitionOperator,
  "MatchOp CompareOp": t.compareOperator,
  "ChildOp SiblingOp, LogicOp": t.logicOperator,
  BinOp: t.arithmeticOperator,
  Important: t.modifier,
  Comment: t.blockComment,
  ColorLiteral: t.color,
  "ParenthesizedContent StringLiteral": t.string,
  ":": t.punctuation,
  "PseudoOp": t.derefOperator,
  "; , |": t.separator,
  "( )": t.paren,
  "[ ]": t.squareBracket,
  "{ }": t.brace,

  // ── CCSS ─────────────────────────────────────────────────────────────────
  LineComment: t.lineComment,
  // At-rule keywords (highlights.scm: @keyword), and `import`, the module keyword
  // (highlights.scm: @keyword.import).
  "variants compound compose inject constants property layer": t.definitionKeyword,
  import: t.moduleKeyword,
  // `@<axis>` in a theme statement and `[axis]` in @constants[axis] (theme_axis: @keyword)
  ThemeAxis: t.keyword,
  // @property --x <length> (property_type: @type), and a layer's name
  PropertyType: t.typeName,
  LayerName: t.keyword,
  // Composed tokens are class names being mixed in (compose_token: @tag)
  ComposeToken: t.tagName,
  // @inject items name CSS properties (inject_property: @property)
  InjectProperty: t.propertyName,
  // @variants axis and option names (variant_name: @label, variant_option_name: @constant)
  VariantName: t.labelName,
  "VariantOptionName ThemeVariant": t.constant(t.name),
  // @import path (import_path: @string.special.path)
  ImportPath: t.special(t.string)
})
