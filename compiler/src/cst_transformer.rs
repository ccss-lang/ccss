use crate::{Rule, ast::*, error::ParseError};
use crate::ast::{ComposeBlock, MediaQuery, NestedCssRule, NestedRecord};
use pest::iterators::{Pair, Pairs};

fn span_of(pair: &Pair<Rule>) -> Span {
    let s = pair.as_span();
    Span { start: s.start(), end: s.end() }
}

pub struct AstBuilder;

impl AstBuilder {
    pub fn parse_css_property(pair: Pair<Rule>) -> Result<Property, ParseError> {
        let span = span_of(&pair);
        let mut parts = pair.into_inner();
        let key = parts.next().ok_or(ParseError::MissingPropertyKey)?.as_str();
        // An empty custom property (`--x: ;`) has no value pair.
        let value = match parts.peek() {
            Some(p) if p.as_rule() == Rule::value => parts.next().unwrap().as_str().trim_end(),
            _ => "",
        };
        let important = parts.next().is_some_and(|p| p.as_rule() == Rule::important);
        Ok(Property { key, value, important, span })
    }

    pub fn parse_cond_sel_block(pair: Pair<Rule>) -> Result<PseudoSelectorBlock, ParseError> {
        // A rule named for an id in the block is said here, with the block's selector (see
        // `crate::refused`).
        if let Some(err) = crate::refused(&pair) {
            return Err(err);
        }
        let span = span_of(&pair);
        let mut inner = pair.into_inner();
        let selector = inner
            .next()
            .ok_or(ParseError::MissingPseudoSelector)?
            .as_str();
        let mut properties = Vec::new();
        let mut inject_blocks = Vec::new();
        let mut compose_blocks = Vec::new();
        let mut nested_records = Vec::new();
        for item in inner {
            match item.as_rule() {
                Rule::property => properties.push(Self::parse_css_property(item)?),
                Rule::inject_block => inject_blocks.push(Self::parse_inject_block(item)?),
                Rule::compose_block => compose_blocks.push(Self::parse_compose_block(item)?),
                Rule::nested_record => nested_records.push(Self::parse_nested_record(item)?),
                _ => {}
            }
        }
        Ok(PseudoSelectorBlock { selector, properties, inject_blocks, compose_blocks, nested_records, span })
    }

    pub fn parse_css_properties(pairs: Pairs<Rule>) -> Result<Vec<Property>, ParseError> {
        pairs
            .filter(|p| p.as_rule() == Rule::property)
            .map(Self::parse_css_property)
            .collect()
    }

    pub fn parse_compound_selector(pair: Pair<Rule>) -> Result<CompoundSelector, ParseError> {
        let span = span_of(&pair);
        let mut inner = pair.into_inner();
        let variant_name = inner.next().unwrap().as_str();
        let option = inner.next().unwrap();
        let (option_name, option_span) = (option.as_str(), span_of(&option));
        Ok(CompoundSelector { variant_name, option_name, option_span, span })
    }

    pub fn parse_compound_variant(pair: Pair<Rule>) -> Result<CompoundVariant, ParseError> {
        let span = span_of(&pair);
        let mut def_parts = pair.into_inner();
        let mut selectors: Vec<CompoundSelector> = Vec::new();

        while let Some(s) = def_parts.peek() {
            if s.as_rule() == Rule::compound_variant_selector {
                let list = def_parts.next().unwrap();
                for item in list.into_inner() {
                    if item.as_rule() == Rule::variant_selector {
                        selectors.push(Self::parse_compound_selector(item)?);
                    }
                }
            } else {
                break;
            }
        }

        if selectors.is_empty() {
            return Err(ParseError::MissingCompoundSelectors);
        }
        let mut properties = Vec::new();
        let mut conditional_blocks = Vec::new();
        let mut nested_css_rules = Vec::new();
        let mut media_queries = Vec::new();
        for item in def_parts {
            match item.as_rule() {
                Rule::property => properties.push(Self::parse_css_property(item)?),
                Rule::cond_sel_block => conditional_blocks.push(Self::parse_cond_sel_block(item)?),
                Rule::nested_css_rule => nested_css_rules.push(Self::parse_nested_css_rule(item, &mut media_queries)?),
                Rule::media_block_inner => Self::parse_media_query(item, &[], &mut media_queries)?,
                _ => {}
            }
        }
        Ok(CompoundVariant { selectors, properties, conditional_blocks, nested_css_rules, media_queries, span })
    }

    pub fn parse_compose_block(pair: Pair<Rule>) -> Result<ComposeBlock, ParseError> {
        let span = span_of(&pair);
        let (tokens, token_spans) = pair.into_inner()
            .filter(|p| p.as_rule() == Rule::compose_item)
            .map(|item| {
                // compose_item contains one compose_token; semi is silent so not in CST
                let token = item.into_inner().next().unwrap();
                (token.as_str(), span_of(&token))
            })
            .unzip();
        Ok(ComposeBlock { tokens, token_spans, span })
    }

    pub fn parse_inject_block(pair: Pair<Rule>) -> Result<InjectBlock, ParseError> {
        let span = span_of(&pair);
        let properties = pair.into_inner()
            .filter(|p| p.as_rule() == Rule::inject_item)
            .map(|item| {
                // inject_item contains one ident; semi is silent so not in the CST
                item.into_inner().next().unwrap().as_str()
            })
            .collect();
        Ok(InjectBlock { properties, span })
    }

    pub fn parse_variant_option(pair: Pair<Rule>) -> Result<VariantOption, ParseError> {
        let span = span_of(&pair);
        let mut inner = pair.into_inner();
        let name = inner.next().unwrap().as_str();
        let mut properties = Vec::new();
        let mut conditional_blocks = Vec::new();
        let mut nested_css_rules = Vec::new();
        let mut compose_blocks = Vec::new();
        let mut inject_blocks = Vec::new();
        let mut nested_records = Vec::new();
        let mut media_queries = Vec::new();
        for item in inner {
            match item.as_rule() {
                Rule::property => properties.push(Self::parse_css_property(item)?),
                Rule::cond_sel_block => conditional_blocks.push(Self::parse_cond_sel_block(item)?),
                Rule::nested_css_rule => nested_css_rules.push(Self::parse_nested_css_rule(item, &mut media_queries)?),
                Rule::compose_block => compose_blocks.push(Self::parse_compose_block(item)?),
                Rule::inject_block => inject_blocks.push(Self::parse_inject_block(item)?),
                Rule::nested_record => nested_records.push(Self::parse_nested_record(item)?),
                Rule::media_block_inner => Self::parse_media_query(item, &[], &mut media_queries)?,
                _ => {}
            }
        }
        Ok(VariantOption { name, properties, conditional_blocks, nested_css_rules, compose_blocks, inject_blocks, nested_records, media_queries, span })
    }

    pub fn parse_variant_definition(pair: Pair<Rule>) -> Result<VariantDefinition, ParseError> {
        let span = span_of(&pair);
        let mut variant_parts = pair.into_inner();
        let name = variant_parts
            .next()
            .ok_or(ParseError::MissingVariantName)?
            .as_str();

        // An option written with a `:` after its name is read only to report it here, where
        // it's nested (see `crate::cut_form`).
        let variant_options: Result<Vec<_>, _> = variant_parts
            .map(|p| match p.as_rule() {
                Rule::cut_option_colon => Err(crate::cut_form(&p)),
                _ => Self::parse_variant_option(p),
            })
            .collect();
        Ok(VariantDefinition { name, variants: variant_options?, span })
    }

    pub fn parse_variants_block(pair: Pair<Rule>) -> Result<VariantsBlock, ParseError> {
        let span = span_of(&pair);
        let mut variants: Vec<VariantDefinition> = Vec::new();
        let mut compound: Vec<CompoundVariant> = Vec::new();
        for item in pair.into_inner() {
            match item.as_rule() {
                Rule::variant_definition_block => {
                    variants.push(Self::parse_variant_definition(item)?);
                }
                Rule::compound_variants_block => {
                    for def in item.into_inner() {
                        compound.push(Self::parse_compound_variant(def)?);
                    }
                }
                _ => {}
            }
        }
        Ok(VariantsBlock { variants, compound, span })
    }

    /// Parse an at-rule block into `out`: the block itself (when it holds
    /// anything of its own), then each at-rule block nested in it, flattened,
    /// with `outer` and its own prelude as the nested block's `at`.
    pub fn parse_media_query<'a>(
        pair: Pair<'a, Rule>,
        outer: &[&'a str],
        out: &mut Vec<MediaQuery<'a>>,
    ) -> Result<(), ParseError> {
        let span = span_of(&pair);
        let mut inner = pair.into_inner();
        let prelude = inner.next().ok_or(ParseError::MissingRuleSelector)?.as_str().trim();
        let mut at = outer.to_vec();
        at.push(prelude);
        let mut properties = Vec::new();
        let mut pseudo_blocks = Vec::new();
        let mut nested_css_rules = Vec::new();
        let mut compose_blocks = Vec::new();
        let mut nested = Vec::new();
        let mut lifted = Vec::new();
        for item in inner {
            match item.as_rule() {
                Rule::property => properties.push(Self::parse_css_property(item)?),
                Rule::cond_sel_block => pseudo_blocks.push(Self::parse_cond_sel_block(item)?),
                Rule::nested_css_rule => nested_css_rules.push(Self::parse_nested_css_rule(item, &mut lifted)?),
                Rule::compose_block => compose_blocks.push(Self::parse_compose_block(item)?),
                Rule::media_block_inner => nested.push(item),
                _ => {}
            }
        }
        if !properties.is_empty() || !pseudo_blocks.is_empty() || !nested_css_rules.is_empty() || !compose_blocks.is_empty() {
            out.push(MediaQuery { at: at.clone(), properties, pseudo_blocks, nested_css_rules, compose_blocks, span });
        }
        for item in nested {
            Self::parse_media_query(item, &at, out)?;
        }
        // at-rule blocks of the nested rules in this one, inside this one's at-rules
        for mut mq in lifted {
            mq.at = at.iter().chain(&mq.at).copied().collect();
            out.push(mq);
        }
        Ok(())
    }

    pub fn parse_nested_record(pair: Pair<Rule>) -> Result<NestedRecord, ParseError> {
        // A nested rule named for an id is read only to report it here (see `crate::refused`).
        if let Some(err) = crate::refused(&pair) {
            return Err(err);
        }
        let span = span_of(&pair);
        let mut inner = pair.into_inner();
        let selector = inner.next().ok_or(ParseError::MissingRuleSelector)?.as_str();
        let block = inner.next().ok_or(ParseError::MissingRuleBlock)?;
        let nodes = Self::parse_block(block.into_inner())?;
        Ok(NestedRecord { selector, nodes, span })
    }

    /// Parse a `nested_css_rule` as a `NestedCssRule`, recursively parsing
    /// any child `nested_css_rule` nodes inside the body.
    ///
    /// An at-rule block in it (`> li { @media (…) { padding: 4px; } }`) means what CSS nesting
    /// makes it, the rule's selector inside the at-rule (`@media (…) { > li { padding: 4px; } }`):
    /// that block goes to `lifted`, for the enclosing block's at-rule blocks, holding this rule's
    /// selector around what was written in it (its state blocks as rules of their own, `&:hover`),
    /// where it was written. A child rule's blocks go the same way, inside this rule's selector.
    /// Declarations written after an at-rule block are a child `&` rule at their own place, as
    /// CSS keeps them (a nested declarations rule): `padding: 1px` in
    /// `> li { @media (…) { padding: 4px; } padding: 1px; }` comes after the block and wins.
    pub fn parse_nested_css_rule<'a>(
        pair: Pair<'a, Rule>,
        lifted: &mut Vec<MediaQuery<'a>>,
    ) -> Result<NestedCssRule<'a>, ParseError> {
        let span = span_of(&pair);
        let mut inner = pair.into_inner();
        let selector = inner.next().ok_or(ParseError::MissingRuleSelector)?.as_str();
        let body = inner.next().ok_or(ParseError::MissingRuleBlock)?; // nested_css_rule_body
        let mut properties = Vec::new();
        let mut inject_blocks = Vec::new();
        let mut children = Vec::new();
        let mut own_at = Vec::new();
        let mut from_children = Vec::new();
        // the declarations after each at-rule block, up to the next
        let mut later: Vec<Vec<Property<'a>>> = Vec::new();
        for item in body.into_inner() {
            match item.as_rule() {
                Rule::property => {
                    let p = Self::parse_css_property(item)?;
                    match later.last_mut() {
                        Some(run) => run.push(p),
                        None => properties.push(p),
                    }
                }
                Rule::inject_block => inject_blocks.push(Self::parse_inject_block(item)?),
                Rule::nested_css_rule => children.push(Self::parse_nested_css_rule(item, &mut from_children)?),
                Rule::media_block_inner => {
                    let at_span = item.as_span();
                    let mut blocks = Vec::new();
                    Self::parse_media_query(item, &[], &mut blocks)?;
                    for mq in blocks {
                        let only_declarations = mq.compose_blocks.is_empty()
                            && mq.pseudo_blocks.iter().all(|b| {
                                b.compose_blocks.is_empty() && b.inject_blocks.is_empty() && b.nested_records.is_empty()
                            });
                        if !only_declarations {
                            let (line, column) = at_span.start_pos().line_col();
                            return Err(ParseError::AtRule {
                                line,
                                column,
                                what: "an at-rule block inside a nested selector holds declarations, state blocks and \
                                       nested rules; `@compose`, `@inject` and nested classes go in the class's own \
                                       blocks"
                                    .to_string(),
                            });
                        }
                        own_at.push(mq);
                    }
                    later.push(Vec::new());
                }
                _ => {}
            }
        }
        for run in later.into_iter().filter(|r| !r.is_empty()) {
            let span = Span { start: run[0].span.start, end: run[run.len() - 1].span.end };
            children.push(NestedCssRule { selector: "&", properties: run, inject_blocks: Vec::new(), children: Vec::new(), span });
        }
        for mq in own_at {
            let mut kids: Vec<NestedCssRule<'a>> = mq
                .pseudo_blocks
                .into_iter()
                .map(|b| NestedCssRule { selector: b.selector, properties: b.properties, inject_blocks: Vec::new(), children: Vec::new(), span: b.span })
                .collect();
            kids.extend(mq.nested_css_rules);
            let rule = NestedCssRule { selector, properties: mq.properties, inject_blocks: Vec::new(), children: kids, span: mq.span };
            lifted.push(MediaQuery { at: mq.at, properties: Vec::new(), pseudo_blocks: Vec::new(), nested_css_rules: vec![rule], compose_blocks: Vec::new(), span: mq.span });
        }
        for mq in from_children {
            let rule = NestedCssRule { selector, properties: Vec::new(), inject_blocks: Vec::new(), children: mq.nested_css_rules, span: mq.span };
            lifted.push(MediaQuery { nested_css_rules: vec![rule], ..mq });
        }
        Ok(NestedCssRule { selector, properties, inject_blocks, children, span })
    }

    pub fn parse_block(pairs: Pairs<Rule>) -> Result<Vec<AstNode>, ParseError> {
        let mut items: Vec<AstNode> = Vec::new();
        for pair in pairs {
            match pair.as_rule() {
                Rule::property => items.push(AstNode::Property(Self::parse_css_property(pair)?)),
                Rule::cond_sel_block => items.push(AstNode::PseudoSelectorBlock(
                    Self::parse_cond_sel_block(pair)?,
                )),
                Rule::nested_record => {
                    items.push(AstNode::NestedRecord(Self::parse_nested_record(pair)?))
                }
                Rule::variants_block => {
                    items.push(AstNode::VariantsBlock(Self::parse_variants_block(pair)?))
                }
                Rule::media_block_inner => {
                    let mut blocks = Vec::new();
                    Self::parse_media_query(pair, &[], &mut blocks)?;
                    items.extend(blocks.into_iter().map(AstNode::MediaQuery));
                }
                Rule::nested_css_rule => {
                    let mut lifted = Vec::new();
                    items.push(AstNode::NestedCssRule(Self::parse_nested_css_rule(pair, &mut lifted)?));
                    items.extend(lifted.into_iter().map(AstNode::MediaQuery));
                }
                Rule::compose_block => {
                    items.push(AstNode::ComposeBlock(Self::parse_compose_block(pair)?))
                }
                Rule::inject_block => {
                    items.push(AstNode::InjectBlock(Self::parse_inject_block(pair)?))
                }
                _ => {}
            }
        }
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CCSSParser;
    use pest::Parser;

    fn parse_first(input: &str, rule: Rule) -> Pair<'_, Rule> {
        CCSSParser::parse(rule, input)
            .expect("failed to parse")
            .next()
            .expect("expected one top-level pair")
    }

    #[test]
    fn test_parse_property() {
        let input = "color: red;";
        let pair = parse_first(input, Rule::property);
        let prop = AstBuilder::parse_css_property(pair).unwrap();
        assert_eq!(prop.key, "color");
        assert_eq!(prop.value, "red");
        assert!(!prop.important);
        assert_eq!(prop.span.start, 0);
        assert_eq!(prop.span.end, input.len());
    }

    #[test]
    fn test_parse_property_important() {
        let input = "color: red !important;";
        let pair = parse_first(input, Rule::property);
        let prop = AstBuilder::parse_css_property(pair).unwrap();
        assert_eq!(prop.key, "color");
        assert_eq!(prop.value, "red");
        assert!(prop.important);
    }

    #[test]
    fn test_parse_property_complex_value() {
        let input = "border: 1px solid #000;";
        let pair = parse_first(input, Rule::property);
        let prop = AstBuilder::parse_css_property(pair).unwrap();
        assert_eq!(prop.key, "border");
        assert_eq!(prop.value, "1px solid #000");
    }

    #[test]
    fn test_parse_property_function_value() {
        let input = "background: var(--bg-primary);";
        let pair = parse_first(input, Rule::property);
        let prop = AstBuilder::parse_css_property(pair).unwrap();
        assert_eq!(prop.key, "background");
        assert_eq!(prop.value, "var(--bg-primary)");
    }

    #[test]
    fn test_parse_property_calc() {
        let input = "width: calc(100% / 2);";
        let pair = parse_first(input, Rule::property);
        let prop = AstBuilder::parse_css_property(pair).unwrap();
        assert_eq!(prop.value, "calc(100% / 2)");
    }

    #[test]
    fn test_parse_property_quoted_string() {
        let input = r#"font-family: "Arial", sans-serif;"#;
        let pair = parse_first(input, Rule::property);
        let prop = AstBuilder::parse_css_property(pair).unwrap();
        assert_eq!(prop.value, r#""Arial", sans-serif"#);
    }

    #[test]
    fn test_parse_empty_custom_property() {
        for input in ["--x: ;", "--x:;", "--x: !important;"] {
            let pair = parse_first(input, Rule::property);
            let prop = AstBuilder::parse_css_property(pair).unwrap();
            assert_eq!((prop.key, prop.value), ("--x", ""), "{input}");
            assert_eq!(prop.important, input.contains("!important"), "{input}");
        }
        // only a custom property may be empty
        assert!(CCSSParser::parse(Rule::property, "color: ;").is_err());
    }

    #[test]
    fn test_parse_cond_sel_pseudo() {
        let input = "&:hover { background: blue; }";
        let pair = parse_first(input, Rule::cond_sel_block);
        let pseudo = AstBuilder::parse_cond_sel_block(pair).unwrap();
        assert_eq!(pseudo.selector, "&:hover");
        assert_eq!(pseudo.properties[0].key, "background");
    }

    #[test]
    fn test_parse_cond_sel_pseudo_element() {
        let input = "&::before { content: \"\"; }";
        let pair = parse_first(input, Rule::cond_sel_block);
        let pseudo = AstBuilder::parse_cond_sel_block(pair).unwrap();
        assert_eq!(pseudo.selector, "&::before");
    }

    #[test]
    fn test_parse_cond_sel_attribute() {
        let input = "&[data-checked] { background: blue; }";
        let pair = parse_first(input, Rule::cond_sel_block);
        let pseudo = AstBuilder::parse_cond_sel_block(pair).unwrap();
        assert_eq!(pseudo.selector, "&[data-checked]");
    }

    #[test]
    fn test_parse_cond_sel_attribute_with_value() {
        let input = "&[aria-expanded=\"true\"] { display: block; }";
        let pair = parse_first(input, Rule::cond_sel_block);
        let pseudo = AstBuilder::parse_cond_sel_block(pair).unwrap();
        assert_eq!(pseudo.selector, "&[aria-expanded=\"true\"]");
    }

    #[test]
    fn test_parse_cond_sel_chained() {
        let input = "&[data-invalid]:focus-within { box-shadow: none; }";
        let pair = parse_first(input, Rule::cond_sel_block);
        let pseudo = AstBuilder::parse_cond_sel_block(pair).unwrap();
        assert_eq!(pseudo.selector, "&[data-invalid]:focus-within");
    }

    #[test]
    fn test_parse_cond_sel_no_amp_pseudo() {
        let input = ":hover { background: blue; }";
        let pair = parse_first(input, Rule::cond_sel_block);
        let pseudo = AstBuilder::parse_cond_sel_block(pair).unwrap();
        assert_eq!(pseudo.selector, ":hover");
    }

    #[test]
    fn test_parse_cond_sel_no_amp_attribute() {
        let input = "[data-invalid] { border: 1px solid red; }";
        let pair = parse_first(input, Rule::cond_sel_block);
        let pseudo = AstBuilder::parse_cond_sel_block(pair).unwrap();
        assert_eq!(pseudo.selector, "[data-invalid]");
    }

    #[test]
    fn test_parse_cond_sel_no_amp_chained() {
        let input = "[data-invalid]:focus-within { box-shadow: none; }";
        let pair = parse_first(input, Rule::cond_sel_block);
        let pseudo = AstBuilder::parse_cond_sel_block(pair).unwrap();
        assert_eq!(pseudo.selector, "[data-invalid]:focus-within");
    }

    #[test]
    fn test_variant_option_with_pseudo_selector() {
        let input = "primary { color: purple; :hover { opacity: 0.9; } }";
        let pair = parse_first(input, Rule::variant_option_block);
        let opt = AstBuilder::parse_variant_option(pair).unwrap();
        assert_eq!(opt.name, "primary");
        assert_eq!(opt.properties.len(), 1);
        assert_eq!(opt.properties[0].key, "color");
        assert_eq!(opt.conditional_blocks.len(), 1);
        assert_eq!(opt.conditional_blocks[0].selector, ":hover");
        assert_eq!(opt.conditional_blocks[0].properties[0].key, "opacity");
    }

    #[test]
    fn test_variant_option_with_attribute_selector() {
        let input = "active { background: blue; [data-selected] { font-weight: bold; } }";
        let pair = parse_first(input, Rule::variant_option_block);
        let opt = AstBuilder::parse_variant_option(pair).unwrap();
        assert_eq!(opt.name, "active");
        assert_eq!(opt.properties.len(), 1);
        assert_eq!(opt.conditional_blocks.len(), 1);
        assert_eq!(opt.conditional_blocks[0].selector, "[data-selected]");
    }

    #[test]
    fn test_variant_option_with_multiple_selectors() {
        let input = "primary { color: purple; :hover { color: red; } :focus-visible { outline: 2px; } }";
        let pair = parse_first(input, Rule::variant_option_block);
        let opt = AstBuilder::parse_variant_option(pair).unwrap();
        assert_eq!(opt.conditional_blocks.len(), 2);
        assert_eq!(opt.conditional_blocks[0].selector, ":hover");
        assert_eq!(opt.conditional_blocks[1].selector, ":focus-visible");
    }

    #[test]
    fn test_parse_variant_definition() {
        let input = "color { red { color: red; } blue { color: blue; } }";
        let pair = parse_first(input, Rule::variant_definition_block);
        let def = AstBuilder::parse_variant_definition(pair).unwrap();
        assert_eq!(def.name, "color");
        assert_eq!(def.variants.len(), 2);
        assert_eq!(def.variants[0].name, "red");
    }

    #[test]
    fn test_parse_compound_variant() {
        let input = r#"color[red], size[sm] { color: maroon; }"#;
        let pair = parse_first(input, Rule::compound_variant_definition_block);
        let compound = AstBuilder::parse_compound_variant(pair).unwrap();

        assert_eq!(compound.selectors.len(), 2);
        assert_eq!(compound.selectors[0].variant_name, "color");
        assert_eq!(compound.selectors[0].option_name, "red");
        assert_eq!(compound.selectors[1].variant_name, "size");
        assert_eq!(compound.selectors[1].option_name, "sm");
        assert_eq!(compound.properties.len(), 1);
        assert_eq!(compound.properties[0].key, "color");
        assert_eq!(compound.properties[0].value, "maroon");
    }

    #[test]
    fn test_parse_compound_variant_with_states_nested_rules_and_at_rules() {
        let input = "a[x], b[y] { color: red; &:hover { color: blue; } & > i { gap: 0; } \
                     @media (forced-colors: active) { &:hover { color: highlight; } } }";
        let pair = parse_first(input, Rule::compound_variant_definition_block);
        let c = AstBuilder::parse_compound_variant(pair).unwrap();
        assert_eq!(c.properties.len(), 1);
        assert_eq!(c.conditional_blocks[0].selector, "&:hover");
        assert_eq!(c.nested_css_rules.len(), 1);
        assert_eq!(c.media_queries[0].at, vec!["@media (forced-colors: active)"]);
        assert_eq!(c.media_queries[0].pseudo_blocks[0].properties[0].value, "highlight");
    }

    #[test]
    fn test_parse_compound_variant_multiline() {
        let input = "color[red],\n  size[sm] { color: maroon; }";
        let pair = parse_first(input, Rule::compound_variant_definition_block);
        let compound = AstBuilder::parse_compound_variant(pair).unwrap();
        assert_eq!(compound.selectors.len(), 2);
    }

    #[test]
    fn test_ident_with_underscore() {
        let input = "my_variant { red_option { color: red; } }";
        let pair = parse_first(input, Rule::variant_definition_block);
        let def = AstBuilder::parse_variant_definition(pair).unwrap();
        assert_eq!(def.name, "my_variant");
        assert_eq!(def.variants[0].name, "red_option");
    }

    /// An option written with a `:` after its name (`purple: { ... }`) is an error where it's
    /// written, not a `@variants` that falls through to a nested CSS rule.
    #[test]
    fn test_variant_option_colon_is_an_error() {
        let input = "color { red { color: red; } purple: { color: var(--color-accent); } }";
        let pair = parse_first(input, Rule::variant_definition_block);
        let what = "a `:` after a variant option's name isn't part of ccss: write `purple {`";
        match AstBuilder::parse_variant_definition(pair) {
            Err(ParseError::Cut { line, column, what: got }) => {
                assert_eq!((line, column, got.as_str()), (1, 29, what))
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn test_parse_nested_record() {
        let src = ".switch { display: inline-flex; .control { width: 2rem; } }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        assert_eq!(doc.rulesets.len(), 1);
        let nodes = &doc.rulesets[0].nodes;
        assert_eq!(nodes.len(), 2, "expected property + nested record");
        match &nodes[1] {
            crate::AstNode::NestedRecord(nr) => {
                assert_eq!(nr.selector, ".control");
                assert_eq!(nr.nodes.len(), 1);
                match &nr.nodes[0] {
                    crate::AstNode::Property(p) => assert_eq!(p.key, "width"),
                    _ => panic!("expected property inside nested record"),
                }
            }
            _ => panic!("expected nested record"),
        }
    }

    #[test]
    fn test_parse_deeply_nested_record() {
        let src = ".a { .b { .c { color: red; } } }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        let b = match &doc.rulesets[0].nodes[0] {
            crate::AstNode::NestedRecord(nr) => nr,
            _ => panic!("expected nested record"),
        };
        assert_eq!(b.selector, ".b");
        let c = match &b.nodes[0] {
            crate::AstNode::NestedRecord(nr) => nr,
            _ => panic!("expected double-nested record"),
        };
        assert_eq!(c.selector, ".c");
        assert_eq!(c.nodes.len(), 1);
    }

    #[test]
    fn test_comments_ignored() {
        let src = ".foo { color: red; /* block comment */ background: blue; }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        assert_eq!(doc.rulesets[0].nodes.len(), 2);
        let first = match &doc.rulesets[0].nodes[0] {
            crate::AstNode::Property(p) => p,
            _ => panic!("expected property"),
        };
        assert_eq!(first.key, "color");
    }

    #[test]
    fn test_parse_tokens_block() {
        let input = "@constants { --space-sm: 0.5rem; --color-primary: blue; }";
        let pair = parse_first(input, Rule::tokens_block);
        let prop_list = pair.into_inner().next().unwrap();
        let props = AstBuilder::parse_css_properties(prop_list.into_inner()).unwrap();
        assert_eq!(props.len(), 2);
        assert_eq!(props[0].key, "--space-sm");
        assert_eq!(props[0].value, "0.5rem");
        assert_eq!(props[1].key, "--color-primary");
        assert_eq!(props[1].value, "blue");
    }

    #[test]
    fn test_parse_tokens_block_in_document() {
        use crate::CCSSDocument;
        let src = "@constants { --space-sm: 0.5rem; }\n.btn { color: red; }";
        let doc = CCSSDocument::parse(src).unwrap();
        assert_eq!(doc.tokens.len(), 1);
        assert_eq!(doc.tokens[0].properties.len(), 1);
        assert_eq!(doc.tokens[0].properties[0].key, "--space-sm");
        assert_eq!(doc.rulesets.len(), 1);
    }

    // ── Nested CSS rule tests ─────────────────────────────────────────────────

    #[test]
    fn test_parse_nested_css_rule_amp_combinator() {
        let src = ".list-box { & > ul { list-style: none; } }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        assert_eq!(doc.rulesets.len(), 1);
        match &doc.rulesets[0].nodes[0] {
            crate::AstNode::NestedCssRule(nr) => {
                assert_eq!(nr.selector.trim(), "& > ul");
                assert_eq!(nr.properties.len(), 1);
                assert_eq!(nr.properties[0].key, "list-style");
                assert_eq!(nr.properties[0].value, "none");
            }
            other => panic!("expected NestedCssRule, got {:?}", other),
        }
    }

    #[test]
    fn test_parse_nested_css_rule_bare_element() {
        let src = ".list-box { ul { list-style: none; } }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        match &doc.rulesets[0].nodes[0] {
            crate::AstNode::NestedCssRule(nr) => {
                assert_eq!(nr.selector.trim(), "ul");
                assert_eq!(nr.properties[0].key, "list-style");
            }
            other => panic!("expected NestedCssRule, got {:?}", other),
        }
    }

    #[test]
    fn test_parse_nested_css_rule_fully_qualified() {
        let src = ".list-box { .list-box > ul { list-style: none; } }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        match &doc.rulesets[0].nodes[0] {
            crate::AstNode::NestedCssRule(nr) => {
                assert_eq!(nr.selector.trim(), ".list-box > ul");
            }
            other => panic!("expected NestedCssRule, got {:?}", other),
        }
    }

    #[test]
    fn test_bare_class_still_becomes_nested_record() {
        // ".control { }" inside a parent is a NestedRecord, not a NestedCssRule.
        let src = ".switch { .control { width: 2rem; } }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        match &doc.rulesets[0].nodes[0] {
            crate::AstNode::NestedRecord(nr) => {
                assert_eq!(nr.selector, ".control");
            }
            other => panic!("expected NestedRecord, got {:?}", other),
        }
    }

    #[test]
    fn test_parse_top_level_css_rule_with_combinator() {
        let src = ".list-box > ul { list-style: none; }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        assert_eq!(doc.rulesets.len(), 0, "should not be a ruleset");
        assert_eq!(doc.css_rules.len(), 1, "should be a top-level css_rule");
        assert_eq!(doc.css_rules[0].selector.trim(), ".list-box > ul");
        assert_eq!(doc.css_rules[0].properties.len(), 1);
        assert_eq!(doc.css_rules[0].properties[0].key, "list-style");
    }

    #[test]
    fn test_nested_css_rule_and_property_coexist() {
        let src = ".list-box { border: 1px solid red; ul { list-style: none; } }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        assert_eq!(doc.rulesets[0].nodes.len(), 2);
        assert!(matches!(doc.rulesets[0].nodes[0], crate::AstNode::Property(_)));
        assert!(matches!(doc.rulesets[0].nodes[1], crate::AstNode::NestedCssRule(_)));
    }

    #[test]
    fn test_pseudo_selector_not_captured_as_nested_css_rule() {
        // "&:hover { }" must remain a PseudoSelectorBlock, not a NestedCssRule
        let src = ".btn { &:hover { color: red; } }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        match &doc.rulesets[0].nodes[0] {
            crate::AstNode::PseudoSelectorBlock(b) => {
                assert_eq!(b.selector, "&:hover");
            }
            other => panic!("expected PseudoSelectorBlock, got {:?}", other),
        }
    }

    // ── Recursive nested CSS rule tests ──────────────────────────────────────

    #[test]
    fn test_parse_nested_css_rule_two_levels() {
        // ul { li { color: red; } } → ul with one child li
        let src = ".list-box { ul { li { color: red; } } }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        match &doc.rulesets[0].nodes[0] {
            crate::AstNode::NestedCssRule(ul) => {
                assert_eq!(ul.selector.trim(), "ul");
                assert_eq!(ul.properties.len(), 0);
                assert_eq!(ul.children.len(), 1);
                assert_eq!(ul.children[0].selector.trim(), "li");
                assert_eq!(ul.children[0].properties[0].key, "color");
                assert_eq!(ul.children[0].children.len(), 0);
            }
            other => panic!("expected NestedCssRule, got {:?}", other),
        }
    }

    #[test]
    fn test_parse_nested_css_rule_three_levels() {
        let src = ".page { section { ul { li { padding: 0; } } } }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        match &doc.rulesets[0].nodes[0] {
            crate::AstNode::NestedCssRule(section) => {
                assert_eq!(section.selector.trim(), "section");
                assert_eq!(section.children.len(), 1);
                let ul = &section.children[0];
                assert_eq!(ul.selector.trim(), "ul");
                assert_eq!(ul.children.len(), 1);
                let li = &ul.children[0];
                assert_eq!(li.selector.trim(), "li");
                assert_eq!(li.properties[0].key, "padding");
            }
            other => panic!("expected NestedCssRule, got {:?}", other),
        }
    }

    #[test]
    fn test_parse_nested_css_rule_props_and_children() {
        // Properties and children can coexist in the same rule body.
        let src = ".nav { ul { margin: 0; li { display: inline; } } }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        match &doc.rulesets[0].nodes[0] {
            crate::AstNode::NestedCssRule(ul) => {
                assert_eq!(ul.selector.trim(), "ul");
                assert_eq!(ul.properties.len(), 1);
                assert_eq!(ul.properties[0].key, "margin");
                assert_eq!(ul.children.len(), 1);
                assert_eq!(ul.children[0].selector.trim(), "li");
            }
            other => panic!("expected NestedCssRule, got {:?}", other),
        }
    }

    #[test]
    fn test_parse_nested_css_rule_multiple_siblings() {
        let src = ".nav { ul { margin: 0; li { color: red; } a { color: blue; } } }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        match &doc.rulesets[0].nodes[0] {
            crate::AstNode::NestedCssRule(ul) => {
                assert_eq!(ul.children.len(), 2);
                assert_eq!(ul.children[0].selector.trim(), "li");
                assert_eq!(ul.children[1].selector.trim(), "a");
            }
            other => panic!("expected NestedCssRule, got {:?}", other),
        }
    }

    #[test]
    fn test_pseudo_with_nested_child_becomes_nested_css_rule() {
        // A state block takes no rule nested in it but a class's, so "&:hover { span { ... } }"
        // is read as a nested CSS rule.
        let src = ".btn { &:hover { span { color: white; } } }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        match &doc.rulesets[0].nodes[0] {
            crate::AstNode::NestedCssRule(hover) => {
                assert_eq!(hover.selector.trim(), "&:hover");
                assert_eq!(hover.children.len(), 1);
                assert_eq!(hover.children[0].selector.trim(), "span");
                assert_eq!(hover.children[0].properties[0].key, "color");
            }
            other => panic!("expected NestedCssRule, got {:?}", other),
        }
    }

    // ── @import tests ────────────────────────────────────────────────────────

    #[test]
    fn test_parse_import_single_quoted() {
        let src = "@import '../Material/material.ccss';\n.tile { color: red; }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        assert_eq!(doc.imports.len(), 1);
        assert_eq!(doc.imports[0].path, "../Material/material.ccss");
        assert_eq!(doc.rulesets.len(), 1);
    }

    #[test]
    fn test_parse_import_double_quoted() {
        let src = r#"@import "./neighbour.ccss";"#;
        let doc = crate::CCSSDocument::parse(src).unwrap();
        assert_eq!(doc.imports.len(), 1);
        assert_eq!(doc.imports[0].path, "./neighbour.ccss");
    }

    #[test]
    fn test_parse_multiple_imports_preserved_in_order() {
        let src = "\
@import 'a.ccss';
@import 'b.ccss'
@import \"c.ccss\";
.x { color: red; }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        let paths: Vec<&str> = doc.imports.iter().map(|i| i.path).collect();
        assert_eq!(paths, vec!["a.ccss", "b.ccss", "c.ccss"]);
    }

    #[test]
    fn test_parse_import_optional_semicolon() {
        let src = "@import 'a.ccss'\n.x { color: red; }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        assert_eq!(doc.imports[0].path, "a.ccss");
    }

    #[test]
    fn test_parse_import_span_tracks_full_statement() {
        let src = "@import 'foo.ccss';";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        assert_eq!(doc.imports[0].span.start, 0);
        assert_eq!(doc.imports[0].span.end, src.len());
    }

    #[test]
    fn test_parse_import_with_other_top_level_items() {
        let src = "\
@import 'shared.ccss';
@constants { --x: 1px; }
.foo { color: red; }";
        let doc = crate::CCSSDocument::parse(src).unwrap();
        assert_eq!(doc.imports.len(), 1);
        assert_eq!(doc.imports[0].path, "shared.ccss");
        assert_eq!(doc.tokens.len(), 1);
        assert_eq!(doc.rulesets.len(), 1);
    }
}
