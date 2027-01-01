; What the language server's outline has, in the outline Zed makes itself.

(class_definition
  (class_name) @name) @item

(id_definition
  (id_name) @name) @item

(css_rule
  (selector) @name
  ("," @name
    (selector) @name)*) @item

(nested_rule
  (selector) @name
  ("," @name
    (selector) @name)*) @item

(variant_option_definition
  (variant_name) @name) @item

(variant_option
  (variant_option_name) @name) @item

(compound_option
  (compound_variant_key) @name
  ("," @name
    (compound_variant_key) @name)*) @item

(theme_statement
  (theme_axis) @name
  "[" @name
  (theme_variant) @name
  "]" @name) @item

(constants_statement
  "@constants" @name
  "[" @name
  (theme_axis) @name
  "]" @name) @item

(tokens_statement
  "@constants" @name) @item

(property
  (property_key
    (css_variable_key) @name)) @item

(media_statement
  [
    "@media"
    "@supports"
    "@container"
  ] @context
  (media_query_condition) @name) @item

(layer_statement
  "@layer" @context
  (layer_name) @name) @item

(keyframes_statement
  "@keyframes" @context
  [
    (keyframes_name)
    (string_value)
  ] @name) @item
