; Helix's colours for ccss. What CSS has too is captured as Helix's own CSS query captures it, so
; a .ccss file looks like a .css one. Of two patterns for a node, the later wins.

(comment) @comment

; Selectors
[
  (tag_name)
  (nesting_selector)
  (universal_selector)
] @tag

[
  (class_name)
  (id_name)
] @label

(pseudo_selector_key) @attribute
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
    (tag_name) @constant))
  (#match? @_name "^(nth-|lang$|dir$|state$|part$|highlight$|view-transition)"))

; Declarations
[
  (css_property_key)
  (inject_property)
] @variable.other.member

(plain_value) @constant

(css_variable_key) @variable
((plain_value) @variable
  (#match? @variable "^--"))

(string_value) @string
(escape_sequence) @constant.character.escape
(url_value) @string.special.url
(color_value) @string.special
(integer_value) @constant.numeric.integer
(float_value) @constant.numeric.float
(function_name) @function

[
  (unit)
  (important)
] @keyword

; @compose: the names in it are classes
(compose_token) @label
(compose_item "/" @label)

; @variants
(variant_name) @type.enum
(variant_option_name) @type.enum.variant

; @<axis>[<variant>]
(theme_axis) @keyword
(theme_variant) @type.enum.variant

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
  (keyframes_name)
  (keyframe_range_name)
  "from"
  "to"
] @keyword

[
  (media_query_condition)
  (at_rule_prelude)
] @string.special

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

(class_name "." @punctuation)
(id_name "#" @punctuation)
(layer_name "." @punctuation)
