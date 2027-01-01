; CCSS syntax highlighting — modelled on the tree-sitter-css/scss queries so
; colours match what people expect from CSS, with CCSS extensions (@compose,
; @inject, @variants, themes) layered on top.

(comment) @comment @spell

; ── Selectors ────────────────────────────────────────────────────────────────
; Element, class, and id selectors are all "selector"-coloured (like a root
; selector); the nesting marker `&` and `*` are special characters.
(tag_name) @tag
(class_name) @tag
(id_name) @tag
(nesting_selector) @character.special
(universal_selector) @character.special
(combinator) @operator

; Pseudo-classes / pseudo-elements (:hover, ::before), and the ones whose
; arguments aren't selectors (:nth-child(odd), :lang(en), ::part(tab))
(pseudo_selector_key) @attribute
((pseudo_selector
  (pseudo_selector_key) @_name
  (pseudo_arguments (tag_name) @constant))
 (#match? @_name "^(nth-|lang$|dir$|state$|part$|highlight$|view-transition)"))

; Attribute selectors ([data-active], [type="text"])
(attribute_name) @attribute
(attribute_operator) @operator
(attribute_value) @string
(attribute_flag) @keyword.modifier
(namespace_name) @module

; ── Properties ───────────────────────────────────────────────────────────────
; Normal keys (color, border-radius) and @inject items colour like properties;
; custom properties (--foo) colour like variables.
(css_property_key) @property
(inject_property) @property
(css_variable_key) @variable.member
((plain_value) @variable.member
 (#match? @variable.member "^--"))

; ── Values ───────────────────────────────────────────────────────────────────
(string_value) @string
(escape_sequence) @string.escape
(url_value) @string.special.url
(color_value) @constant
(integer_value) @number
(float_value) @number.float
(unit) @type
(important) @keyword.modifier
(function_name) @function
(operator) @operator

; ── @compose / @inject ───────────────────────────────────────────────────────
; Composed tokens are class names being mixed in — colour them like selectors.
(compose_token) @tag
(compose_item "/" @tag)

; ── @variants ────────────────────────────────────────────────────────────────
(variant_name) @label
(variant_option_name) @constant

; ── Themes: @<axis>[<variant>] ───────────────────────────────────────────────
(theme_axis) @keyword
(theme_variant) @constant

; ── Keyframes ────────────────────────────────────────────────────────────────
(keyframes_name) @type
(keyframe_selector) @keyword
(keyframe_range_name) @keyword

; ── Media queries, and what follows another at-rule's name ───────────────────
(media_query_condition) @string.special
(at_rule_prelude) @string.special
(property_type) @type

; ── @import path ─────────────────────────────────────────────────────────────
(import_path) @string.special.path

; ── At-rule keywords ─────────────────────────────────────────────────────────
[
  "@variants"
  "@compound"
  "@compose"
  "@inject"
  "@keyframes"
  "@media"
  "@supports"
  "@container"
  "@layer"
  "@property"
  "@constants"
] @keyword
(at_keyword) @keyword

"@import" @keyword.import

; ── Punctuation ──────────────────────────────────────────────────────────────
[
  ";"
  ","
  ":"
  "::"
] @punctuation.delimiter

[
  "{"
  "}"
  "("
  ")"
  "["
  "]"
] @punctuation.bracket
