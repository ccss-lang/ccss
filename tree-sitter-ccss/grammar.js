/**
 * @file CCSS grammar for tree-sitter
 * @author Tragedy Labs <libraries@tragedylabs.org>
 * @license MIT
 */

/// <reference types="tree-sitter-cli/dsl" />
// @ts-check

// It reads the files the compiler accepts, but for a quote or a bracket left open (tests/corpus.rs
// checks the repository's own, and others given to it), and some the compiler refuses: a statement
// in the wrong block, say. Saying so, with what to write instead, is the language server's job.

// A character of a name past ASCII, and an escaped one (`.sm\:p-2`).
const NON_ASCII = /[^\x00-\xA0]/;
const ESCAPE = /\\([0-9a-fA-F]{1,6}\s?|[^0-9a-fA-F\r\n])/;
const NAME_CHAR = choice(/[a-zA-Z0-9_-]/, NON_ASCII, ESCAPE);
const NAME = seq(
  choice("--", seq(optional("-"), choice(/[a-zA-Z_]/, NON_ASCII, ESCAPE))),
  repeat(NAME_CHAR),
);

module.exports = grammar({
  name: "ccss",

  // The compiler takes a `//` comment only after a `;`, `{` or `}`. One written elsewhere is still
  // read as a comment, for the compiler to report, but in brackets, strings and `url(…)` it's text
  // (`_slashes`, and the tokens there that have a higher precedence than `comment`).
  extras: ($) => [/\s/, $.comment],

  word: ($) => $.identifier,

  // A name in a block begins a declaration (`color: red;`) or a nested rule (`svg { … }`, and
  // `a:hover { … }`, which reads as a declaration up to its `{`), so both are read until one fails.
  conflicts: ($) => [[$._simple_selector, $.property_key]],

  rules: {
    // ── Top level ──────────────────────────────────────────────────────────────

    source_file: ($) => repeat($._definition),

    _definition: ($) =>
      choice(
        $.class_definition,
        $.id_definition,
        $.css_rule,
        $.import_statement,
        $.tokens_statement,
        $.constants_statement,
        $.theme_statement,
        $._at_rule,
      ),

    // @import 'path'; — another .ccss file this one uses. Its `;` is optional.
    import_statement: ($) => seq("@import", $.import_path, optional(";")),

    import_path: ($) => $.string_value,

    // A component. (One named for an id is an error to the compiler, which says so.)
    class_definition: ($) => prec(1, seq($.class_name, $.block)),
    id_definition: ($) => prec(1, seq($.id_name, $.block)),

    // Any other top-level rule: `html { … }`, `.a > .b { … }`.
    css_rule: ($) => seq($._selector_list, $.block),

    // @constants { … } — tokens every theme has.
    tokens_statement: ($) => seq("@constants", alias($._declarations, $.block)),

    // @constants[<axis>] { … } — an axis's tokens that no variant changes.
    constants_statement: ($) =>
      seq(
        "@constants",
        "[",
        alias($.identifier, $.theme_axis),
        "]",
        alias($._declarations, $.block),
      ),

    // @<axis>[<variant>] { … } — a theme variant's tokens. The axis is an at-rule's name, so it's
    // read with its `@`.
    theme_statement: ($) =>
      seq(
        alias($.at_keyword, $.theme_axis),
        "[",
        alias($.identifier, $.theme_variant),
        "]",
        alias($._declarations, $.block),
      ),

    // A theme's block has declarations only. Reading rules in it too would make rules of the lines
    // after one that's half typed.
    _declarations: ($) => seq("{", repeat($.property), lastProperty($), "}"),

    // ── Blocks ─────────────────────────────────────────────────────────────────

    // One block for every other place that has declarations or rules. What may be where is the
    // compiler's to say.
    block: ($) =>
      seq(
        "{",
        repeat(
          choice(
            $.property,
            $.nested_rule,
            $.variants_definition,
            $.compose_statement,
            $.inject_statement,
            $._at_rule,
          ),
        ),
        lastProperty($),
        "}",
      ),

    nested_rule: ($) => seq($._selector_list, $.block),

    // ── Selectors ──────────────────────────────────────────────────────────────

    _selector_list: ($) => sep1(",", $.selector),

    // Simple selectors and combinators. `.a.b` and `.a .b` read the same: nothing that uses the tree
    // tells a compound selector from a descendant.
    selector: ($) => prec.right(repeat1($._selector_part)),

    _selector_part: ($) => choice($._simple_selector, $.combinator, "|"),

    _simple_selector: ($) =>
      choice(
        $.class_name,
        $.id_name,
        alias($.identifier, $.tag_name),
        $.nesting_selector,
        $.universal_selector,
        $.pseudo_selector,
        $.attribute_selector,
      ),

    class_name: ($) => seq(".", $.identifier),

    id_name: ($) => seq("#", $.identifier),

    nesting_selector: (_) => "&",
    universal_selector: (_) => "*",
    combinator: (_) => choice(">", "+", "~", "||"),

    // :hover, ::before, :not(.a, :hover), :nth-child(2n + 1 of .a), ::part(tab)
    // The name is straight after the colon, which tells `margin: 0` from a selector at once, and so
    // keeps the declarations after a half-typed one out of it.
    pseudo_selector: ($) =>
      seq(choice(":", "::"), $.pseudo_selector_key, optional($.pseudo_arguments)),

    pseudo_selector_key: (_) => token.immediate(NAME),

    pseudo_arguments: ($) =>
      seq(
        token.immediate("("),
        repeat(choice($._selector_part, $._number, $.string_value, ",")),
        ")",
      ),

    // [data-open], [type="text" i], [data-edge=top], [xlink|href]
    attribute_selector: ($) =>
      seq(
        "[",
        optional(seq(optional(choice(alias($.identifier, $.namespace_name), "*")), "|")),
        alias($.identifier, $.attribute_name),
        optional(
          seq(
            $.attribute_operator,
            $.attribute_value,
            optional(alias($.identifier, $.attribute_flag)),
          ),
        ),
        "]",
      ),

    attribute_operator: (_) => choice("=", "~=", "|=", "^=", "$=", "*="),

    attribute_value: ($) =>
      choice($.string_value, token(prec(2, /([^\s"'\]\\]|\\[^\r\n])([^\s\]\\]|\\[^\r\n])*/))),

    // ── At-rules ───────────────────────────────────────────────────────────────

    _at_rule: ($) =>
      choice(
        $.media_statement,
        $.layer_statement,
        $.keyframes_statement,
        $.property_statement,
        $.at_rule,
      ),

    // Around rules, or in a component around its declarations.
    media_statement: ($) =>
      seq(choice("@media", "@supports", "@container"), $.media_query_condition, $.block),

    // Everything to the opening brace, less the space before it.
    media_query_condition: (_) => /[^\s{};]+(\s+[^\s{};]+)*/,

    // @layer base { … } — CSS for the app's layer.
    layer_statement: ($) => seq("@layer", $.layer_name, $.block),

    layer_name: ($) => sep1(".", $.identifier),

    keyframes_statement: ($) =>
      seq(
        "@keyframes",
        choice(alias($.identifier, $.keyframes_name), $.string_value),
        $.keyframes_block,
      ),

    keyframes_block: ($) => seq("{", repeat($.keyframe_block_item), "}"),

    keyframe_block_item: ($) => seq($.keyframe_selector, $.block),

    // from, to, 9.52%, entry 0%
    keyframe_selector: ($) =>
      sep1(
        ",",
        choice("from", "to", seq(optional(alias($.identifier, $.keyframe_range_name)), $._number)),
      ),

    // @property --x { syntax: "<length>"; … }, and its statement: @property --x <length>: 0px;
    property_statement: ($) =>
      seq(
        alias(/@[pP][rR][oO][pP][eE][rR][tT][yY]/, "@property"),
        sep1(",", $.css_variable_key),
        choice(
          $.block,
          seq(optional($.property_type), optional(seq(":", repeat($._custom_value))), ";"),
        ),
      ),

    // <length>, <color>#, type(<length> | auto)
    property_type: (_) => token(choice(/<[a-zA-Z-]+>[+#]?/, /[tT][yY][pP][eE]\([^(){};]*\)/)),

    // Any other: @font-face { … }, @page :first { … }, @scope (.a) to (.b) { … }. A `[` after the
    // name makes it a theme variant.
    at_rule: ($) =>
      seq($.at_keyword, optional($.at_rule_prelude), choice($.block, ";")),

    at_keyword: (_) => /@[a-zA-Z-][a-zA-Z0-9_-]*/,

    at_rule_prelude: (_) => /[^\s{};\[][^\s{};]*(\s+[^\s{};]+)*/,

    // ── @variants ──────────────────────────────────────────────────────────────

    variants_definition: ($) => seq("@variants", $.variant_block),

    variant_block: ($) =>
      seq("{", repeat(choice($.variant_option_definition, $.compound_definition)), "}"),

    variant_option_definition: ($) =>
      seq(
        alias($.identifier, $.variant_name),
        "{",
        repeat(choice($.variant_option, $.compound_definition)),
        "}",
      ),

    variant_option: ($) => seq(alias($.identifier, $.variant_option_name), $.block),

    compound_definition: ($) => seq("@compound", "{", repeat($.compound_option), "}"),

    compound_option: ($) => seq(sep1(",", $.compound_variant_key), $.block),

    compound_variant_key: ($) =>
      seq(
        alias($.identifier, $.variant_name),
        "[",
        alias($.identifier, $.variant_option_name),
        "]",
      ),

    // ── @compose ───────────────────────────────────────────────────────────────

    // In this list and @inject's, the last item may leave out its `;`.
    compose_statement: ($) =>
      seq(
        "@compose",
        "{",
        repeat($.compose_item),
        optional(alias($._last_compose_item, $.compose_item)),
        "}",
      ),

    compose_item: ($) => seq($._compose_item, ";"),

    _last_compose_item: ($) => $._compose_item,

    // With the `/` an opacity is about to be typed after: `bg-brand/`.
    _compose_item: ($) => seq($.compose_token, optional(token.immediate("/"))),

    // Anything but a space, a brace or a `;`, up to a `/*`: hover:bg-red-500, w-[12px], w-1/2
    compose_token: (_) => /([^\s;{}\/]|\/+[^\s;{}\/*])+/,

    // ── @inject ────────────────────────────────────────────────────────────────

    // @inject { color; background; } — property names, set from the theme.
    inject_statement: ($) =>
      seq(
        "@inject",
        "{",
        repeat($.inject_item),
        optional(alias($._last_inject_item, $.inject_item)),
        "}",
      ),

    inject_item: ($) => seq($.inject_property, ";"),

    _last_inject_item: ($) => seq($.inject_property),

    inject_property: ($) => $.identifier,

    // ── Declarations ───────────────────────────────────────────────────────────

    property: ($) => seq($._declaration, ";"),

    // A custom property's value may be empty, and may hold a block.
    _declaration: ($) =>
      choice(
        seq(
          alias($._custom_property_key, $.property_key),
          ":",
          repeat($._custom_value),
          optional($.important),
        ),
        seq($.property_key, ":", repeat1(choice($._value, ",")), optional($.important)),
      ),

    property_key: ($) => alias($.identifier, $.css_property_key),

    _custom_property_key: ($) => $.css_variable_key,

    // `--` alone is a name being typed.
    css_variable_key: (_) => token(prec(1, seq("--", repeat(NAME_CHAR)))),

    important: (_) =>
      token(seq("!", /\s*/, /[iI][mM][pP][oO][rR][tT][aA][nN][tT]/)),

    // ── Values ─────────────────────────────────────────────────────────────────

    // A value is a run of these, separated by spaces, commas or nothing.
    _value: ($) =>
      choice(
        alias($.identifier, $.plain_value),
        alias($._url_name, $.plain_value),
        alias($._if_name, $.plain_value),
        alias($._hash, $.plain_value),
        $.color_value,
        $._number,
        $.string_value,
        $.grid_value,
        $.parenthesized_value,
        $.call_expression,
        $.operator,
        $._symbol,
      ),

    _custom_value: ($) => choice($._value, ",", $.braced_value),

    // In brackets `//` is text (`[a//b]`).
    _bracketed: ($) => choice($._value, ",", $.braced_value, $._slashes),

    parenthesized_value: ($) => seq("(", repeat($._bracketed), ")"),

    grid_value: ($) => seq("[", repeat($._bracketed), "]"),

    braced_value: ($) => seq("{", repeat($._bracketed), "}"),

    call_expression: ($) =>
      choice(
        seq(alias($.identifier, $.function_name), $.arguments),
        seq(alias($._url_name, $.function_name), alias($._url_arguments, $.arguments)),
        seq(alias($._if_name, $.function_name), alias($._if_arguments, $.arguments)),
      ),

    arguments: ($) => seq(token.immediate("("), repeat($._bracketed), ")"),

    // if(media(print): black; else: white). No other function has a `;` in it, so one after a `(`
    // that's still open ends the declaration, and the lines after it are read as they are.
    _if_arguments: ($) =>
      seq(token.immediate("("), repeat(choice($._bracketed, ";")), ")"),

    // These two come before `identifier`, which matches them too: the first wins.
    _if_name: (_) => /[iI][fF]/,
    _url_name: (_) => /[uU][rR][lL]/,

    // url(//host/a.png), a URL without quotes: one token, whatever is in it.
    _url_arguments: ($) =>
      seq(
        token.immediate("("),
        optional(choice($.url_value, seq($.string_value, repeat($._bracketed)))),
        ")",
      ),

    url_value: (_) => token(prec(2, /([^\s"'()\\]|\\[^\r\n])+/)),

    operator: (_) => choice("+", "-", "*", "/", "<", ">", "=", "<=", ">="),

    _slashes: (_) => token(prec(2, "//")),

    // Any other character, as in `progid:DXImageTransform.Microsoft.gradient(…)` and `U+4??`.
    _symbol: (_) => token(prec(-1, /[^\s;{}()\[\]"',!]/)),

    color_value: (_) => /#[0-9a-fA-F]{3,8}/,

    // Any other `#name`, `#facade-x` too: the longer of the two wins.
    _hash: (_) => token(seq("#", repeat1(NAME_CHAR))),

    string_value: ($) =>
      choice(
        seq("'", repeat(choice(alias($._single_quoted, $.string_content), $.escape_sequence)), "'"),
        seq('"', repeat(choice(alias($._double_quoted, $.string_content), $.escape_sequence)), '"'),
      ),

    // Above `comment`, and straight after the quote: "// x" is text, its spaces too.
    _single_quoted: (_) => token.immediate(prec(2, /[^\\'\r\n]+/)),
    _double_quoted: (_) => token.immediate(prec(2, /[^\\"\r\n]+/)),

    // \2014, \", and a line's break escaped
    escape_sequence: (_) =>
      token.immediate(seq("\\", choice(/[0-9a-fA-F]{1,6}\s?/, /[^0-9a-fA-F\r\n]/, /\r?\n/))),

    _number: ($) => choice($.integer_value, $.float_value),

    integer_value: ($) => seq(/[+-]?\d+/, optional($.unit)),

    float_value: ($) =>
      seq(/[+-]?(\d*\.\d+([eE][+-]?\d+)?|\d+[eE][+-]?\d+)/, optional($.unit)),

    unit: (_) => token.immediate(/[a-zA-Z%]+/),

    // ── Names and comments ─────────────────────────────────────────────────────

    // A name, a custom property's in a value too (`var(--x)`).
    identifier: (_) => token(NAME),

    comment: (_) =>
      token(
        prec(
          1,
          choice(seq("//", /[^\r\n]*/), seq("/*", /[^*]*\*+([^/*][^*]*\*+)*/, "/")),
        ),
      ),
  },
});

// ── Helpers ──────────────────────────────────────────────────────────────────

// A block's last declaration, which may leave out its `;`, as in CSS: a `property` too.
function lastProperty($) {
  return optional(alias($._declaration, $.property));
}

function sep1(separator, rule) {
  return seq(rule, repeat(seq(separator, rule)));
}
