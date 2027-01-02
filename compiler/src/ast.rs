/// A top-level `@import 'path';` declaration.
///
/// The path is captured verbatim without surrounding quotes. Resolution
/// (absolute vs relative, file existence) is the responsibility of the
/// driver; the parser is path-agnostic.
#[derive(Debug, Clone)]
pub struct ImportStatement<'a> {
    pub path: &'a str,
    pub span: Span,
}

/// A top-level `@keyframes` block, emitted to the utilities CSS as its body has it.
/// No TS output is generated.
#[derive(Debug, Clone)]
pub struct KeyframesBlock<'a> {
    pub name: &'a str,
    /// Its body, braces included, as written less ccss's `//` comments ([`crate::opaque_text`]).
    pub body: std::borrow::Cow<'a, str>,
}

/// A top-level `@media`, `@supports` or `@container` block, emitted to the utilities
/// CSS as its body has it. No TS output is generated.
#[derive(Debug, Clone)]
pub struct MediaBlock<'a> {
    pub keyword: &'a str,   // "@media", "@supports" or "@container"
    pub condition: &'a str, // e.g. "(min-width: 768px)"
    /// Its body, braces included, as written less ccss's `//` comments ([`crate::opaque_text`]).
    pub body: std::borrow::Cow<'a, str>,
    pub span: Span,
}

/// A top-level `@constants` block. Emits `:root { ... }`
/// unconditionally — for global design tokens that are not theme-specific.
#[derive(Debug, Clone)]
pub struct TokensBlock<'a> {
    pub properties: Vec<Property<'a>>,
}

/// A top-level `@constants[<axis>]` block. Emits a plain
/// `:root { ... }` like [`TokensBlock`] — the `axis` is *not* a selector, only a
/// routing label so theme-sync knows which axis's invariant `@inject` variables
/// (those routed to `constants` in `ccss.json`) are written here, once, instead
/// of duplicated into every per-variant `@<axis>[<variant>]` block.
#[derive(Debug, Clone)]
pub struct ConstantsBlock<'a> {
    pub axis: &'a str,
    pub properties: Vec<Property<'a>>,
    /// Byte span of the whole block in the source — used by theme-sync to splice
    /// a regenerated block back into the file.
    pub span: Span,
}

/// A top-level `@<axis>[<variant>]` block. Emits
/// `:root[data-theme-<axis>="<variant>"] { ... }` containing CSS variable
/// definitions. Each axis is an independent attribute so variants can be
/// mixed and matched on the same element. Not component-scoped; not atomized.
#[derive(Debug, Clone)]
pub struct ThemeBlock<'a> {
    pub axis: &'a str,
    pub variant: &'a str,
    pub properties: Vec<Property<'a>>,
    /// Byte span of the whole `@<axis>[<variant>] { … }` block in the source —
    /// used by theme-sync to splice a regenerated block back into the file.
    pub span: Span,
}

/// An at-rule block (`@media`, `@supports`, `@container`) written in a component or a variant
/// option. Its rules keep the selector of the block it's written in, and come
/// after that block's other rules of the same specificity. A block nested in
/// another is flattened into a sibling whose `at` lists both preludes.
#[derive(Debug, Clone)]
pub struct MediaQuery<'a> {
    /// The at-rules around the block, outermost first, each as written with its
    /// keyword: `["@media (forced-colors: active)"]`.
    pub at: Vec<&'a str>,
    pub properties: Vec<Property<'a>>,
    /// State blocks inside the at-rule (`&[data-hovered] { … }`).
    pub pseudo_blocks: Vec<PseudoSelectorBlock<'a>>,
    /// Other selectors inside the at-rule (`&:not([data-x]) { … }`, `.a & { … }`),
    /// resolved against the enclosing block's selector when lowered.
    pub nested_css_rules: Vec<NestedCssRule<'a>>,
    /// `@compose` blocks inside the at-rule: the composed classes' declarations are copied in
    /// where each is written (see [`crate::lower::inline_contextual_composes`]).
    pub compose_blocks: Vec<ComposeBlock<'a>>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

/// An `@compose { token; token; }` block. Each token is the name of a class, whose own classes go
/// in the class list of the scope the block is in, and whose declarations count where the block is
/// written ([`crate::order`]).
#[derive(Debug, Clone)]
pub struct ComposeBlock<'a> {
    pub tokens: Vec<&'a str>,
    /// Where each of `tokens` is written, in the same order: an error about a token is said
    /// there.
    pub token_spans: Vec<Span>,
    pub span: Span,
}

/// An `@inject { prop; prop; }` block. Each entry names a CSS property the
/// enclosing scope subscribes to the theme for. Lowering mints a scoped CSS
/// variable (`--<component>-<prop>[…]`) per entry and emits `prop: var(--…)`.
/// No value is written here — values live in the per-variant `@<axis>[…]` blocks.
#[derive(Debug, Clone)]
pub struct InjectBlock<'a> {
    pub properties: Vec<&'a str>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum AstNode<'a> {
    Property(Property<'a>),
    PseudoSelectorBlock(PseudoSelectorBlock<'a>),
    VariantsBlock(VariantsBlock<'a>),
    NestedRecord(NestedRecord<'a>),
    MediaQuery(MediaQuery<'a>),
    NestedCssRule(NestedCssRule<'a>),
    ComposeBlock(ComposeBlock<'a>),
    InjectBlock(InjectBlock<'a>),
}

/// A nested class inside a component block (`.card { .title { … } }`). Lowering
/// reads it as CSS does, a descendant rule on the owner (`.card .title`).
#[derive(Debug, Clone)]
pub struct NestedRecord<'a> {
    pub selector: &'a str,
    pub nodes: Vec<AstNode<'a>>,
    pub span: Span,
}

/// A nested CSS rule inside a component block whose selector may contain
/// combinators, element names, or a fully-qualified path.
/// Lowering resolves the selector relative to the parent component.
/// `children` enables arbitrary-depth nesting: each child is resolved relative
/// to this rule's resolved selector.
#[derive(Debug, Clone)]
pub struct NestedCssRule<'a> {
    pub selector: &'a str,
    pub properties: Vec<Property<'a>>,
    /// `@inject` blocks inside this descendant rule (e.g. `svg { @inject { width } }`).
    /// Lowering mints a var scoped to the resolved selector and emits it as a property.
    pub inject_blocks: Vec<InjectBlock<'a>>,
    pub children: Vec<NestedCssRule<'a>>,
    pub span: Span,
}

/// A top-level CSS rule with a complex selector (combinators, element names,
/// attribute selectors, etc.) that `record` cannot handle, or an `@property` rule.
/// Emitted verbatim to the CSS output; no TypeScript output is generated. An `@property`
/// statement (`@property --x <length>: 0px;`) is one too, as the block it stands for.
#[derive(Debug, Clone)]
pub struct CssRule<'a> {
    pub selector: &'a str,
    /// An `@property` statement's type as written (`<length>`, `type(<length> | auto)`), or `*`
    /// for one with an initial value and no type: the block's `syntax` descriptor, written first
    /// ([`CssRule::syntax_descriptor`]). `None` for any other rule, an `@property` block's
    /// `syntax` being one of its `properties`.
    pub syntax: Option<&'a str>,
    pub properties: Vec<Property<'a>>,
    pub span: Span,
}

impl CssRule<'_> {
    /// Whether it's an `@property` rule with no descriptors (`@property --x {}`, `@property --x;`):
    /// it registers nothing a browser reads (the 2026 draft: "it matches the behavior of an
    /// unregistered custom property"), and declares its names to ccss ([`crate::index`]). The dev
    /// build writes it, outside any layer; production leaves it out, where it would serve nothing.
    pub fn is_bare_property(&self) -> bool {
        self.syntax.is_none() && self.properties.is_empty() && is_at_property(self.selector)
    }

    /// The descriptors an `@property` rule leaves out that the 2026 draft gives defaults to,
    /// `syntax: "*"` and `inherits: true`, which Level 1 requires: written out with them, Chrome
    /// 155 and Lightning CSS read the rule as the draft means it, and without them drop it (probes,
    /// 2026-12-15). None for a rule with no descriptors ([`Self::is_bare_property`]), nor for one
    /// that isn't `@property`.
    pub fn missing_descriptors(&self) -> Vec<(&'static str, &'static str)> {
        if !is_at_property(self.selector) || self.is_bare_property() {
            return Vec::new();
        }
        let has = |key: &str| self.properties.iter().any(|p| p.key.eq_ignore_ascii_case(key));
        let mut missing = Vec::new();
        if self.syntax.is_none() && !has("syntax") {
            missing.push(("syntax", "\"*\""));
        }
        if !has("inherits") {
            missing.push(("inherits", "true"));
        }
        missing
    }

    /// The syntax an `@property` rule registers, unquoted: a statement's type as [`syntax_string`]
    /// gives it, or a block's last `syntax` descriptor's string; `None` where it gives none.
    pub fn registered_syntax(&self) -> Option<&str> {
        match self.syntax {
            Some(t) => Some(syntax_string(t)),
            None => self.properties.iter().rev().find(|p| p.key.eq_ignore_ascii_case("syntax")).map(|p| {
                let v = p.value.trim();
                let quoted = v.len() >= 2 && (v.starts_with('"') && v.ends_with('"') || v.starts_with('\'') && v.ends_with('\''));
                if quoted { v[1..v.len() - 1].trim() } else { v }
            }),
        }
    }

    /// Whether it's an `@property` rule that registers nothing a browser reads, under Level 1 and
    /// under the 2026 draft alike: no initial value and no descriptor but a `syntax` of `*` and an
    /// `inherits` of `true`, each optional. That's a bare rule ([`Self::is_bare_property`]), what
    /// an unregistered custom property already is (`@property --x type(*);`, `@property --x {
    /// syntax: "*"; inherits: true; }`), which Chrome 155 draws as one never registered, or a block
    /// missing `syntax` or `inherits`, which it drops (probes, 2026-12-15). The dev build writes it,
    /// outside any layer; production leaves it out.
    pub fn registers_nothing(&self) -> bool {
        is_at_property(self.selector)
            && self.registered_syntax().is_none_or(|s| s == "*")
            && self.properties.iter().all(|p| {
                !p.important
                    && (p.key.eq_ignore_ascii_case("syntax")
                        || p.key.eq_ignore_ascii_case("inherits") && p.value.trim().eq_ignore_ascii_case("true"))
            })
    }

    /// The `syntax` descriptor's value, quoted, for an `@property` statement with a type or an
    /// initial value: `"<length>"` for `<length>`, `"<length> | auto"` for `type(<length> | auto)`.
    /// The grammar lets no quote or backslash into a type.
    pub fn syntax_descriptor(&self) -> Option<String> {
        Some(format!("\"{}\"", syntax_string(self.syntax?)))
    }
}

/// An `@property` statement's type as the `syntax` descriptor's string holds it: `<length>` as it
/// is, `type(<length> | auto)` as `<length> | auto`.
pub fn syntax_string(ty: &str) -> &str {
    match ty.get(..5) {
        Some(head) if head.eq_ignore_ascii_case("type(") => ty[5..].strip_suffix(')').unwrap_or(&ty[5..]).trim(),
        _ => ty,
    }
}

/// Whether a top-level rule's selector is an `@property` rule's prelude (`@property --x`, any
/// case): the keyword, then whitespace or a comment (`@property--x` is another at-keyword).
pub fn is_at_property(selector: &str) -> bool {
    let s = selector.trim_start();
    s.get(..9).is_some_and(|k| k.eq_ignore_ascii_case("@property"))
        && (s[9..].starts_with(|c: char| c.is_whitespace()) || s[9..].starts_with("/*"))
}

#[derive(Debug, Clone)]
pub struct Property<'a> {
    pub key: &'a str,
    pub value: &'a str,
    pub important: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CSSProperties<'a> {
    pub properties: Vec<Property<'a>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct PseudoSelectorBlock<'a> {
    pub selector: &'a str,
    pub properties: Vec<Property<'a>>,
    /// `@inject` blocks written inside this pseudo/attribute block. Lowering
    /// mints a token suffixed with the pseudo (e.g. `--button-color-hover`) and
    /// folds the resulting `var()` into `properties`.
    pub inject_blocks: Vec<InjectBlock<'a>>,
    /// `@compose` blocks written inside this pseudo/attribute block. Composition by
    /// reference can't apply to a state (you can't conditionally add a class), so
    /// lowering inlines the composed local components' base properties into
    /// `properties` — resolved by `inline_contextual_composes` once the full
    /// component graph is available.
    pub compose_blocks: Vec<ComposeBlock<'a>>,
    /// Nested classes written under this pseudo. Lowering makes each a
    /// descendant rule carrying the pseudo context (`.owner:hover .child`).
    pub nested_records: Vec<NestedRecord<'a>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct VariantsBlock<'a> {
    pub variants: Vec<VariantDefinition<'a>>,
    pub compound: Vec<CompoundVariant<'a>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct VariantOption<'a> {
    pub name: &'a str,
    pub properties: Vec<Property<'a>>,
    pub conditional_blocks: Vec<PseudoSelectorBlock<'a>>,
    pub nested_css_rules: Vec<NestedCssRule<'a>>,
    pub compose_blocks: Vec<ComposeBlock<'a>>,
    pub inject_blocks: Vec<InjectBlock<'a>>,
    /// Nested classes written directly in this variant option. Lowering makes each a
    /// descendant rule under the option's class (`.card--size-s .title`).
    pub nested_records: Vec<NestedRecord<'a>>,
    /// `@media` / `@supports` / `@container` blocks written in this option.
    pub media_queries: Vec<MediaQuery<'a>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct VariantDefinition<'a> {
    pub name: &'a str,
    pub variants: Vec<VariantOption<'a>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompoundSelector<'a> {
    pub variant_name: &'a str,
    pub option_name: &'a str,
    /// Where `option_name` is written; the selector's `span` starts at `variant_name`.
    pub option_span: Span,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CompoundVariant<'a> {
    pub selectors: Vec<CompoundSelector<'a>>,
    pub properties: Vec<Property<'a>>,
    /// State blocks (`&:hover`, `&[data-x]`) written in the compound.
    pub conditional_blocks: Vec<PseudoSelectorBlock<'a>>,
    /// Nested CSS rules written in the compound.
    pub nested_css_rules: Vec<NestedCssRule<'a>>,
    /// `@media` / `@supports` / `@container` blocks written in the compound.
    pub media_queries: Vec<MediaQuery<'a>>,
    pub span: Span,
}
