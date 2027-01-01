; Zed's colours for ccss. What CSS has too is captured as Zed's own CSS query captures it, so
; a .ccss file looks like a .css one. Of two patterns for a node, the later wins.
; Of two captures on one, the right one is used if the theme has it.

(comment) @comment

; Selectors
[
  (tag_name)
  (nesting_selector)
  (universal_selector)
] @tag

(class_name) @selector.class
(id_name) @selector.id
(pseudo_selector_key) @selector.pseudo
(attribute_name) @attribute
(attribute_value) @string
(attribute_flag) @keyword
(namespace_name) @namespace

[
  (combinator)
  (attribute_operator)
  (operator)
  "|"
] @operator

; The arguments of these aren't selectors: :nth-child(odd), :lang(en), ::part(tab)
((pseudo_selector
  (pseudo_selector_key) @_name
  (pseudo_arguments
    (tag_name) @constant.builtin))
  (#match? @_name "^(nth-|lang$|dir$|state$|part$|highlight$|view-transition)"))

; Declarations
[
  (css_property_key)
  (inject_property)
] @property

(plain_value) @constant.builtin

(css_variable_key) @variable
((plain_value) @variable
  (#match? @variable "^--"))

(string_value) @string
(escape_sequence) @string.escape
(url_value) @string
(color_value) @string.special
(unit) @type.unit
(important) @keyword
(function_name) @function

[
  (integer_value)
  (float_value)
] @number

; @compose: the names in it are classes
(compose_token) @selector.class
(compose_item "/" @selector.class)

; @variants
(variant_name) @type @enum
(variant_option_name) @constant @variant

; @<axis>[<variant>]
(theme_axis) @keyword
(theme_variant) @constant @variant

; At-rules
[
  "@variants"
  "@compound"
  "@compose"
  "@inject"
  "@constants"
  "@import"
  "@keyframes"
  "@media"
  "@supports"
  "@container"
  "@layer"
  "@property"
  (at_keyword)
  (keyframe_range_name)
  "from"
  "to"
] @keyword

[
  (keyframes_name)
  (media_query_condition)
  (at_rule_prelude)
] @constant.builtin

(property_type) @type
(layer_name) @namespace

; Punctuation
[
  ","
  ";"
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

(class_name "." @punctuation.delimiter)
(id_name "#" @punctuation.delimiter)
(layer_name "." @punctuation.delimiter)
