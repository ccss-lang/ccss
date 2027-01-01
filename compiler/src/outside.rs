//! The classes of a project's reference sheets ([`crate::references`]), which `@compose` can name as
//! it names the project's own.
//!
//! A composed one is taken by value: its rules are read from the sheets, written as a ccss class
//! ([`Classes::lower`]) and lowered as the project's are. From there it's one more component, at
//! compose depth 0, so the order of `@compose`, the layers and the grouping treat it as they treat
//! any composed class. Two things set it apart: it has no export, and each file that composes it
//! writes its rules, as no `.ccss` file of its own does.
//!
//! In the dev build it has a name of ccss's ([`minted`]), not the sheet's: a page that loads the
//! sheet too would otherwise apply the sheet's rules to the same element, in the sheet's own place
//! in the cascade, which production, where the name is gone, would not.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use crate::ast::{ComposeBlock, Span};
use crate::layers::split_top_level;
use crate::lower::{self, LowerError, ResolvedAtBlock, ResolvedComponent, ResolvedNestedCssRule};
use crate::prod::{block_end, comment_end, ident_char, prelude_end, string_end, GROUPING};
use crate::references::{References, Sheet};
use crate::CCSSDocument;

/// What starts the name of every composed outside class ([`minted`]).
const PREFIX: &str = "ref--";

/// Whether `name` is one ccss gave an outside class, which no message should suggest.
pub(crate) fn is_minted(name: &str) -> bool {
    name.starts_with(PREFIX)
}

/// The name ccss gives the outside class `name`: `ref--p-2` for `p-2`. In a name holding a character
/// a ccss class name can't, that character is an `_`, and a hash of the name follows, so no two
/// classes share one: `ref--hover_p-2-x1Y2z3` for `hover:p-2`.
fn minted(name: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if name.chars().all(safe) {
        return format!("{PREFIX}{name}");
    }
    let hash = crate::atomize::encode_name(seahash::hash(name.as_bytes()));
    let name: String = name.chars().map(|c| if safe(c) { c } else { '_' }).collect();
    format!("{PREFIX}{name}-{}", &hash[2..])
}

/// A run of declarations of a sheet's style rule, with the nesting resolved: in `.btn { &:hover {
/// @media (…) { … } } }`, those of `.btn:hover` under the `@media`.
#[derive(Debug)]
struct Rule {
    /// Its sheet's place in [`References::sheets`].
    sheet: usize,
    /// The at-rules around it other than `@layer`, outermost first.
    at: Vec<String>,
    /// The cascade layer it's in, outermost first, each by its place in [`Reader::layers`]; empty
    /// for none.
    layer: Vec<usize>,
    selector: String,
    declarations: String,
    /// Where its selector is in its sheet, as written there.
    written: Span,
}

impl Rule {
    /// The rule as CSS, without its layer.
    fn css(&self) -> String {
        // A statement kept as a rule ([`Reader::block`]) is among its at-rules too.
        let statement = self.at.first() == Some(&self.declarations);
        let at = self.at.iter().filter(|_| !statement);
        let (mut out, mut indent) = (String::new(), String::new());
        for block in at.chain([&self.selector]) {
            out.push_str(&format!("{indent}{block} {{\n"));
            indent.push_str("  ");
        }
        for line in self.declarations.lines() {
            out.push_str(&format!("{indent}{}{}\n", line.trim(), if statement { ";" } else { "" }));
        }
        while !indent.is_empty() {
            indent.truncate(indent.len() - 2);
            out.push_str(&format!("{indent}}}\n"));
        }
        out
    }

    /// The order of two rules by their layers: layers side by side as they're first named, and a
    /// rule straight in a layer, or in none, after those of the layers inside it.
    fn by_layer(&self, other: &Rule) -> Ordering {
        let key = |r: &Rule| r.layer.clone().into_iter().chain([usize::MAX]);
        key(self).cmp(key(other))
    }
}

/// The classes the reference sheets' rules name.
#[derive(Debug, Default)]
pub struct Classes {
    rules: Vec<Rule>,
    /// The rules naming each class, in order.
    named: HashMap<String, Vec<usize>>,
    /// Each class asked for so far, lowered, or why it can't be ([`Self::lower`]).
    lowered: Mutex<HashMap<String, Arc<Result<ResolvedComponent<'static>, String>>>>,
}

/// A class of the sheets.
pub struct Class<'r> {
    /// The first sheet with a rule for it, and that rule's place among the sheets' rules.
    sheet: &'r Sheet,
    first: usize,
    component: Arc<Result<ResolvedComponent<'static>, String>>,
}

/// What the editor shows of a class of the sheets.
pub struct Shown<'r> {
    /// The first sheet with a rule for it.
    pub sheet: &'r Sheet,
    /// That rule's selector in it.
    pub written: Span,
    /// Each of its rules as CSS, nesting resolved, in the sheets' order.
    pub rules: Vec<String>,
}

impl Classes {
    /// Those of the sheets `texts`, in order.
    pub fn of<'s>(texts: impl IntoIterator<Item = &'s str>) -> Classes {
        let mut reader = Reader::default();
        for (i, text) in texts.into_iter().enumerate() {
            reader.sheet = i;
            // A `}` that closes nothing doesn't end the sheet.
            let mut at = 0;
            while at < text.len() {
                at = reader.block(text, at, &Place::top());
            }
        }
        let mut named: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, rule) in reader.rules.iter().enumerate() {
            let mut names = HashSet::new();
            classes(&rule.selector, &mut names);
            for name in names {
                named.entry(name).or_default().push(i);
            }
        }
        Classes { rules: reader.rules, named, lowered: Mutex::default() }
    }

    /// The name of each class, in no order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.named.keys().map(String::as_str)
    }

    /// What the editor shows of the class `name`, if a rule of `sheets` names it, composable or not.
    pub fn shown<'r>(&self, name: &str, sheets: &'r [Sheet]) -> Option<Shown<'r>> {
        let named = self.named.get(name)?;
        let first = &self.rules[*named.first()?];
        let rules = named.iter().map(|&i| self.rules[i].css()).collect();
        Some(Shown { sheet: &sheets[first.sheet], written: first.written, rules })
    }

    /// The class `name` (as `@compose` writes it, unescaped), if a rule of `sheets` names it.
    pub fn class<'r>(&self, name: &str, sheets: &'r [Sheet]) -> Option<Class<'r>> {
        let first = *self.named.get(name)?.first()?;
        let mut lowered = self.lowered.lock().unwrap_or_else(PoisonError::into_inner);
        let component = match lowered.get(name) {
            Some(component) => component.clone(),
            None => {
                let component = Arc::new(self.lower(name));
                lowered.insert(name.to_string(), component.clone());
                component
            }
        };
        Some(Class { sheet: &sheets[self.rules[first].sheet], first, component })
    }

    /// The class `name`, one the sheets have, as a component: every rule that names it, written in
    /// one ccss class with `&` for its name, in the sheets' order (layer after layer), and lowered.
    /// The error says what stops it.
    fn lower(&self, name: &str) -> Result<ResolvedComponent<'static>, String> {
        let mut rules: Vec<&Rule> = self.named[name]
            .iter()
            .map(|&i| &self.rules[i])
            .filter(|rule| !rule.declarations.is_empty())
            .collect();
        if rules.is_empty() {
            return Err("it has no declarations".to_string());
        }
        rules.sort_by(|a, b| a.by_layer(b));
        let class = minted(name);
        let mut text = format!(".{class} {{\n");
        for rule in rules {
            let held = |at: &str| {
                ["@media", "@supports", "@container"]
                    .iter()
                    .any(|k| at.get(..k.len()).is_some_and(|head| head.eq_ignore_ascii_case(k)))
            };
            if let Some(at) = rule.at.iter().find(|at| !held(at)) {
                return Err(format!("it has `{at}`, which a ccss class can't hold"));
            }
            for selector in split_top_level(&rule.selector, ',') {
                let Some(selector) = naming(selector.trim(), name) else { continue };
                let mut blocks: Vec<&str> = rule.at.iter().map(String::as_str).collect();
                if selector != "&" {
                    blocks.push(&selector);
                }
                for block in &blocks {
                    text.push_str(&format!("{block} {{\n"));
                }
                text.push_str(&rule.declarations);
                text.push_str(&"}\n".repeat(blocks.len()));
            }
        }
        text.push_str("}\n");

        let doc = CCSSDocument::parse(lower::interned(text)).map_err(|e| e.to_string())?;
        let said = |errors: Vec<LowerError>| {
            errors.into_iter().map(|e| e.message).collect::<Vec<_>>().join("; ")
        };
        let (resolved, _) = lower::lower_deferred(doc, &HashSet::new()).map_err(said)?;
        let mut component = resolved
            .components
            .into_iter()
            .find(|c| c.scoped_name == class)
            .ok_or("ccss can't read its rules")?;
        // What a message calls it.
        component.selector = lower::interned(format!(".{name}"));
        crate::guards::validate(std::slice::from_ref(&component)).map_err(|errors| {
            errors.into_iter().map(|(_, m)| m).collect::<Vec<_>>().join("; ")
        })?;
        Ok(component)
    }
}

/// An outside class a project composes, and the sheet it's from.
pub struct Composed {
    pub component: ResolvedComponent<'static>,
    pub sheet: PathBuf,
}

/// Find the outside classes that `components` compose, each component by the `references` that
/// govern its file, and put the name ccss gives each ([`minted`]) in place of the token. Gives each
/// class once, in the sheets' order. `project` says where the project has a class of a name, if it
/// has one: composing an outside class is what uses it, and then the two can't share a name. Each
/// error is given with the component it's in, to be said in its file.
pub fn resolve(
    components: &mut [ResolvedComponent<'_>],
    references: &[Option<&References>],
    project: &dyn Fn(&str) -> Option<String>,
    errors: &mut Vec<(usize, LowerError)>,
) -> Vec<Composed> {
    let mut composed: BTreeMap<(usize, String), Composed> = BTreeMap::new();
    for (i, (component, references)) in components.iter_mut().zip(references).enumerate() {
        let Some(references) = references.filter(|r| !r.sheets.is_empty()) else { continue };
        each_token(component, &mut |token, span, copied| {
            let class = references.class(token)?;
            let sheet = &class.sheet.name;
            let mut fail = |message: String| {
                errors.push((i, LowerError { message, span }));
                None
            };
            if let Some(place) = project(token) {
                return fail(format!(
                    "'{token}' names two classes: the project's, in {place}, and one in the \
                     reference sheet '{sheet}', which composing it uses; give the project's \
                     another name"
                ));
            }
            let outside = match &*class.component {
                Ok(outside) => outside,
                Err(why) => {
                    return fail(format!(
                        "'{token}', from the reference sheet '{sheet}', can't be composed: {why}"
                    ));
                }
            };
            let only_declarations = outside.pseudo_blocks.is_empty()
                && outside.media_queries.is_empty()
                && outside.nested_css_rules.is_empty();
            if copied && !only_declarations {
                return fail(format!(
                    "'{token}', from the reference sheet '{sheet}', can't be composed here: in a \
                     state block, a nested rule or an at-rule block, @compose copies a class's \
                     declarations, and this one has states, at-rules or nested rules too; compose \
                     it in the class's own @compose"
                ));
            }
            let name = outside.scoped_name.clone();
            composed.entry((class.first, name.clone())).or_insert_with(|| Composed {
                component: outside.clone(),
                sheet: class.sheet.path.clone(),
            });
            Some(name)
        });
    }
    composed.into_values().collect()
}

/// The classes of `outside` that `components`, a file's, compose: what the file writes with its own.
pub fn composed_by<'a>(
    components: &[ResolvedComponent<'a>],
    outside: &[ResolvedComponent<'a>],
) -> Vec<ResolvedComponent<'a>> {
    if outside.is_empty() {
        return Vec::new();
    }
    let tokens: HashSet<&str> =
        components.iter().flat_map(|c| crate::module_loader::compose_tokens(c)).collect();
    outside.iter().filter(|c| tokens.contains(c.scoped_name.as_str())).cloned().collect()
}

/// What [`each_token`] calls: given a token, where it's written, and whether its `@compose` copies the
/// class's declarations (in a state, a nested rule or an at-rule block), the name to write in the
/// token's place, if another.
type Rename<'f> = &'f mut dyn FnMut(&str, Span, bool) -> Option<String>;

/// Call `f` on each token `c` composes.
fn each_token(c: &mut ResolvedComponent<'_>, f: Rename) {
    fn listed(tokens: &mut [String], spans: &mut HashMap<String, Span>, class: Span, f: Rename) {
        for token in tokens {
            let at = spans.get(token).copied().unwrap_or(class);
            if let Some(name) = f(token, at, false) {
                spans.entry(name.clone()).or_insert(at);
                *token = name;
            }
        }
    }
    fn blocks(blocks: &mut [ComposeBlock<'_>], f: Rename) {
        for block in blocks {
            for (token, at) in block.tokens.iter_mut().zip(&block.token_spans) {
                if let Some(name) = f(token, *at, true) {
                    *token = lower::interned(name);
                }
            }
        }
    }
    fn rules(rules: &mut [ResolvedNestedCssRule<'_>], f: Rename) {
        for (token, at) in rules.iter_mut().flat_map(|rule| &mut rule.composed) {
            if let Some(name) = f(token, *at, true) {
                *token = name;
            }
        }
    }
    fn at_blocks(at_blocks: &mut [ResolvedAtBlock<'_>], f: Rename) {
        for block in at_blocks {
            blocks(&mut block.compose_blocks, f);
            rules(&mut block.nested_css_rules, f);
        }
    }
    listed(&mut c.base_composed, &mut c.compose_spans, c.span, f);
    for state in &mut c.pseudo_blocks {
        blocks(&mut state.compose_blocks, f);
    }
    rules(&mut c.nested_css_rules, f);
    at_blocks(&mut c.media_queries, f);
    for option in c.variants.values_mut().flat_map(|options| options.values_mut()) {
        listed(&mut option.composed, &mut option.compose_spans, option.span, f);
        for state in &mut option.conditional_blocks {
            blocks(&mut state.compose_blocks, f);
        }
        rules(&mut option.nested_css_rules, f);
        at_blocks(&mut option.media_queries, f);
    }
}

// ── Reading a sheet ──────────────────────────────────────────────────────────

/// Reads the sheets' style rules, one sheet after another.
#[derive(Default)]
struct Reader {
    sheet: usize,
    rules: Vec<Rule>,
    /// Every cascade layer's full name (`a.b`), in the order first named.
    layers: Vec<String>,
}

/// Where a block is: what [`Rule`] keeps of the blocks around it.
#[derive(Clone)]
struct Place {
    at: Vec<String>,
    layer: Vec<usize>,
    selector: Option<String>,
    /// Where [`Self::selector`]'s own part is written.
    written: Span,
}

impl Place {
    /// Outside any block.
    fn top() -> Place {
        let written = Span { start: 0, end: 0 };
        Place { at: Vec::new(), layer: Vec::new(), selector: None, written }
    }
}

impl Reader {
    /// Read the block whose content starts at `i`, to its `}` or the sheet's end, and give the offset
    /// past it.
    fn block(&mut self, css: &str, mut i: usize, place: &Place) -> usize {
        let first = self.rules.len();
        let mut declarations = String::new();
        loop {
            let (end, stop) = prelude_end(css, i);
            let start = text_start(css, i.min(end));
            let text = without_comments(&css[start..end]);
            i = end + 1;
            if stop == b'{' && text.starts_with("--") && text.contains(':') {
                // A custom property whose value holds a block.
                i = block_end(css, end);
                declarations.push_str(&format!("{text}{};\n", &css[end..i]));
            } else if stop == b'{' {
                self.keep(place, std::mem::take(&mut declarations));
                i = match self.inside(place, &text) {
                    Some(mut inside) => {
                        if !text.starts_with('@') {
                            inside.written = Span { start, end: start + css[start..end].trim_end().len() };
                        }
                        self.block(css, i, &inside)
                    }
                    None => block_end(css, end),
                };
            } else {
                if let Some(names) = text.strip_prefix("@layer") {
                    for name in names.split(',') {
                        self.layer(place, name.trim());
                    }
                } else if text.starts_with('@') {
                    // A statement no ccss class holds (`@apply …;`), kept so that composing the
                    // class says so.
                    self.keep(place, std::mem::take(&mut declarations));
                    let at = Place { at: vec![text.clone()], ..place.clone() };
                    self.keep(&at, text);
                } else if !text.is_empty() {
                    declarations.push_str(&format!("{text};\n"));
                }
                if stop != b';' {
                    if !declarations.is_empty() {
                        self.keep(place, declarations);
                    } else if self.rules.len() == first {
                        // A rule with nothing in it: the sheet has its class all the same.
                        self.push(place, declarations);
                    }
                    return i;
                }
            }
        }
    }

    /// Add the rule holding `declarations` at `place`, if there are any.
    fn keep(&mut self, place: &Place, declarations: String) {
        if !declarations.is_empty() {
            self.push(place, declarations);
        }
    }

    /// Add the rule holding `declarations` at `place`, if that's in a style rule.
    fn push(&mut self, place: &Place, declarations: String) {
        if let Some(selector) = &place.selector {
            self.rules.push(Rule {
                sheet: self.sheet,
                at: place.at.clone(),
                layer: place.layer.clone(),
                selector: selector.clone(),
                declarations,
                written: place.written,
            });
        }
    }

    /// The place inside the block that `prelude` opens at `place`; `None` for an at-rule whose block
    /// holds no style rules (`@keyframes`, `@font-face`, `@theme`).
    fn inside(&mut self, place: &Place, prelude: &str) -> Option<Place> {
        let mut inside = place.clone();
        let Some(at) = prelude.strip_prefix('@') else {
            inside.selector = Some(nested(place.selector.as_deref(), prelude));
            return Some(inside);
        };
        let keyword: String = at.chars().take_while(|c| ident_char(*c)).collect();
        if keyword.eq_ignore_ascii_case("layer") {
            inside.layer = self.layer(place, at[keyword.len()..].trim());
        } else if place.selector.is_some() || GROUPING.contains(&&*keyword.to_ascii_lowercase()) {
            inside.at.push(prelude.split_whitespace().collect::<Vec<_>>().join(" "));
        } else {
            return None;
        }
        Some(inside)
    }

    /// The layer `name` (`a`, `a.b`, or empty for one with no name) named at `place`.
    fn layer(&mut self, place: &Place, name: &str) -> Vec<usize> {
        let mut layer = place.layer.clone();
        for part in name.split('.') {
            // Each layer with no name is one of its own: a number, which no name starts with.
            let part = if part.is_empty() { self.layers.len().to_string() } else { part.to_string() };
            let full = match layer.last() {
                Some(&outer) => format!("{}.{part}", self.layers[outer]),
                None => part,
            };
            let at = self.layers.iter().position(|known| *known == full).unwrap_or_else(|| {
                self.layers.push(full);
                self.layers.len() - 1
            });
            layer.push(at);
        }
        layer
    }
}

/// The offset at or after `i` of the first text that's no space or comment.
fn text_start(css: &str, mut i: usize) -> usize {
    loop {
        i += css[i..].len() - css[i..].trim_start().len();
        if !css[i..].starts_with("/*") {
            return i;
        }
        i = comment_end(css, i).min(css.len());
    }
}

/// The comment straight above what's written at `start` of `css`, on lines of its own: its text. `None` where
/// a blank line or anything else is between.
pub fn comment_above(css: &str, start: usize) -> Option<String> {
    let before = &css[..start];
    let above = before.trim_end();
    if before[above.len()..].matches('\n').count() > 1 {
        return None;
    }
    let open = above.strip_suffix("*/")?.rfind("/*")?;
    let line = above[..open].rsplit('\n').next().unwrap_or_default();
    if !line.trim().is_empty() {
        return None;
    }
    let text = above[open + 2..above.len() - 2].trim_start_matches(['*', '!']);
    let lines = text.lines().map(|line| line.trim().trim_start_matches('*').trim());
    let text = lines.collect::<Vec<_>>().join("\n").trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// `css` without its `/* … */` comments, trimmed.
pub(crate) fn without_comments(css: &str) -> String {
    let b = css.as_bytes();
    let mut out = String::new();
    let (mut kept, mut i) = (0, 0);
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => i = string_end(b, i),
            b'\\' => i += 2,
            b'/' if b.get(i + 1) == Some(&b'*') => {
                out.push_str(&css[kept..i]);
                i = comment_end(css, i);
                kept = i;
            }
            _ => i += 1,
        }
    }
    out.push_str(&css[kept..]);
    out.trim().to_string()
}

// ── Selectors ────────────────────────────────────────────────────────────────

/// A piece of a selector.
enum Piece<'s> {
    /// A class: as written, its `.` included, and its name, unescaped.
    Class(&'s str, String),
    /// The nesting selector, `&`.
    Nesting,
    /// A pseudo-class with arguments: its name, its `:` included, and what's in its parentheses.
    Function(&'s str, &'s str),
    /// Anything else, attribute selectors and pseudo-classes with no arguments included.
    Other(&'s str),
}

fn pieces(selector: &str) -> Vec<Piece<'_>> {
    let b = selector.as_bytes();
    let mut out = Vec::new();
    let (mut other, mut i) = (0, 0);
    while i < b.len() {
        let start = i;
        let piece = match b[i] {
            b'"' | b'\'' => {
                i = string_end(b, i);
                continue;
            }
            b'[' => {
                i = closing(b, i) + 1;
                continue;
            }
            b'&' => {
                i += 1;
                Piece::Nesting
            }
            b'.' if name_end(selector, i + 1) > i + 1 => {
                i = name_end(selector, i + 1);
                Piece::Class(&selector[start..i], unescaped(&selector[start + 1..i]))
            }
            b':' => {
                let name = i + b[i..].iter().take_while(|&&c| c == b':').count();
                i = name_end(selector, name);
                if b.get(i) != Some(&b'(') {
                    continue;
                }
                let (open, close) = (i, closing(b, i));
                i = close + 1;
                Piece::Function(&selector[start..open], &selector[open + 1..close])
            }
            // A name, its escapes included, or one other character.
            _ => {
                let c = selector[i..].chars().next().map_or(1, char::len_utf8);
                i = name_end(selector, i).max(i + c);
                continue;
            }
        };
        if other < start {
            out.push(Piece::Other(&selector[other..start]));
        }
        out.push(piece);
        other = i;
    }
    if other < b.len() {
        out.push(Piece::Other(&selector[other..]));
    }
    out
}

/// The offset of the bracket that closes the one at `open`, or the end.
fn closing(b: &[u8], open: usize) -> usize {
    let (mut depth, mut i) = (0usize, open);
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => {
                i = string_end(b, i);
                continue;
            }
            b'\\' => i += 1,
            b'(' | b'[' => depth += 1,
            b')' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
        i += 1;
    }
    b.len()
}

/// The end of the name at `i`, its escapes included.
fn name_end(css: &str, mut i: usize) -> usize {
    while let Some(c) = css[i..].chars().next() {
        if c == '\\' {
            i += escape(&css[i..]).1;
        } else if ident_char(c) {
            i += c.len_utf8();
        } else {
            break;
        }
    }
    i
}

/// The character that the escape `css` starts with stands for, and the escape's length: a backslash,
/// then up to six hex digits and a space, or any other character.
fn escape(css: &str) -> (char, usize) {
    let digits = css[1..].bytes().take(6).take_while(u8::is_ascii_hexdigit).count();
    if digits > 0 {
        let code = u32::from_str_radix(&css[1..=digits], 16).ok().and_then(char::from_u32);
        let space = css[1 + digits..].starts_with([' ', '\t', '\n']) as usize;
        return (code.unwrap_or(char::REPLACEMENT_CHARACTER), 1 + digits + space);
    }
    let c = css[1..].chars().next();
    (c.unwrap_or(char::REPLACEMENT_CHARACTER), 1 + c.map_or(0, char::len_utf8))
}

fn unescaped(name: &str) -> String {
    let mut out = String::new();
    let mut i = 0;
    while let Some(c) = name[i..].chars().next() {
        let (c, length) = if c == '\\' { escape(&name[i..]) } else { (c, c.len_utf8()) };
        out.push(c);
        i += length;
    }
    out
}

/// Whether `selector` has no combinator: it's about one element.
fn is_compound(selector: &str) -> bool {
    let b = selector.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'(' | b'[' => i = closing(b, i) + 1,
            b'\\' => i += escape(&selector[i..]).1,
            b'>' | b'+' | b'~' => return false,
            c if c.is_ascii_whitespace() => return false,
            _ => i += 1,
        }
    }
    true
}

/// `selector`, written in a rule of selector `parent`, as it reads outside it (CSS Nesting): `&` is the
/// parent, and a selector without one is of the parent's descendants.
fn nested(parent: Option<&str>, selector: &str) -> String {
    let parts = split_top_level(selector, ',').into_iter().map(str::trim);
    let Some(parent) = parent else { return parts.collect::<Vec<_>>().join(", ") };
    let list = format!(":is({parent})");
    let one = split_top_level(parent, ',').len() == 1;
    // As it is, a parent can start a selector if it's one selector, and can follow another part of
    // one if it's also about one element and names no type, which would run into that part.
    let first = if one { parent } else { &list[..] };
    let after = match one && is_compound(parent) && parent.starts_with(['.', ':', '[', '#']) {
        true => parent,
        false => &list[..],
    };
    parts
        .map(|part| {
            let mut found = false;
            let out = with_parent(part, first, after, &mut found);
            if found { out } else { format!("{first} {part}") }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// `part` with each `&` replaced: by `first` where it starts the selector, else by `after`.
fn with_parent(part: &str, first: &str, after: &str, found: &mut bool) -> String {
    let mut out = String::new();
    for piece in pieces(part) {
        match piece {
            Piece::Nesting => {
                *found = true;
                out.push_str(if out.is_empty() { first } else { after });
            }
            Piece::Function(function, arguments) => {
                let arguments = with_parent(arguments, after, after, found);
                out.push_str(&format!("{function}({arguments})"));
            }
            Piece::Class(text, _) | Piece::Other(text) => out.push_str(text),
        }
    }
    out
}

/// The classes `selector` names, but for those only in a `:not()`: a rule for what doesn't have a class
/// isn't one of the class's.
fn classes(selector: &str, names: &mut HashSet<String>) {
    for piece in pieces(selector) {
        match piece {
            Piece::Class(_, name) => {
                names.insert(name);
            }
            Piece::Function(function, arguments) if !function.eq_ignore_ascii_case(":not") => {
                classes(arguments, names);
            }
            _ => {}
        }
    }
}

/// `selector`, one with no top-level comma, with the class `name` written `&`; `None` where it doesn't name
/// it ([`classes`]). Of the selectors in an `:is()` or a `:where()`, only those that name it are kept.
fn naming(selector: &str, name: &str) -> Option<String> {
    let mut named = false;
    let out = with_class(selector, name, &mut named);
    named.then_some(out)
}

fn with_class(selector: &str, name: &str, named: &mut bool) -> String {
    let mut out = String::new();
    for piece in pieces(selector) {
        match piece {
            Piece::Class(_, class) if class == name => {
                *named = true;
                out.push('&');
            }
            Piece::Class(text, _) | Piece::Other(text) => out.push_str(text),
            // Outside any rule, `&` is the page's root.
            Piece::Nesting => out.push_str(":scope"),
            Piece::Function(function, arguments) => {
                let is = |known: &str| function.eq_ignore_ascii_case(known);
                let mut all: Vec<(String, bool)> = split_top_level(arguments, ',')
                    .into_iter()
                    .map(|part| {
                        let mut named = false;
                        (with_class(part.trim(), name, &mut named), named)
                    })
                    .collect();
                if all.iter().any(|(_, named)| *named) && !is(":not") {
                    *named = true;
                    if is(":is") || is(":where") {
                        all.retain(|(_, named)| *named);
                    }
                }
                let all: Vec<String> = all.into_iter().map(|(part, _)| part).collect();
                if is(":is") && all == ["&"] {
                    out.push('&');
                } else {
                    out.push_str(&format!("{function}({})", all.join(", ")));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The classes of a sheet holding `css`.
    fn read(css: &str) -> Classes {
        Classes::of([css])
    }

    /// Each rule naming `class`: its at-rules and its selector, then its declarations.
    fn rules(css: &str, class: &str) -> Vec<(String, String)> {
        let classes = read(css);
        let named = classes.named.get(class).cloned().unwrap_or_default();
        named
            .into_iter()
            .map(|i| &classes.rules[i])
            .map(|r| {
                let place = r.at.iter().chain([&r.selector]).cloned().collect::<Vec<_>>().join(" | ");
                (place, r.declarations.split_whitespace().collect::<Vec<_>>().join(" "))
            })
            .collect()
    }

    #[test]
    fn nesting_is_resolved_as_css_nesting_does() {
        let one = |parent, selector| nested(Some(parent), selector);
        assert_eq!(nested(None, ".a , .b"), ".a, .b");
        assert_eq!(one(".a", "&:hover"), ".a:hover");
        assert_eq!(one(".a", "> svg"), ".a > svg");
        assert_eq!(one(".a", "svg, &.on"), ".a svg, .a.on");
        assert_eq!(one(".a", ".dark &"), ".dark .a");
        assert_eq!(one(".a, .b", "&:hover"), ":is(.a, .b):hover");
        assert_eq!(one(".a", ":where(& > *)"), ":where(.a > *)");
        assert_eq!(one(".a", "&:is(:where(.group):hover *)"), ".a:is(:where(.group):hover *)");
        // a parent of more than one element, or a type, can't follow another part as it is
        assert_eq!(one(".a .b", ".dark &"), ".dark :is(.a .b)");
        assert_eq!(one("a", ".x&"), ".x:is(a)");
        // an `&` in a string is no nesting selector
        assert_eq!(one(".a", "[title=\"&\"]"), ".a [title=\"&\"]");
    }

    #[test]
    fn a_comment_is_a_rules_only_straight_above_it() {
        let above = |css: &str| comment_above(css, css.find(".a").unwrap());
        assert_eq!(above("/* One. */\n.a {}").as_deref(), Some("One."));
        assert_eq!(above(".b {}\n  /**\n   * One.\n   * Two.\n   */\n  .a {}").as_deref(), Some("One.\nTwo."));
        assert_eq!(above("/* One. */ .a {}").as_deref(), Some("One."));
        for css in [".a {}", "/* A banner. */\n\n.a {}", ".b {} /* b's */\n.a {}", "/* */\n.a {}", "/* x */ .b {}\n.a {}"] {
            assert_eq!(above(css), None, "{css}");
        }
    }

    #[test]
    fn a_shown_class_has_its_rules_as_css_and_the_first_ones_place() {
        let css = "/* x */ .b { /* y */ .a:hover , i { top: 0;\n  color: rgb(\n 1 2 3) } @apply p-2; }\n.a{}";
        let shown = |name: &str| {
            let classes = read(css);
            let rules: Vec<String> = classes.named[name].iter().map(|&i| classes.rules[i].css()).collect();
            let written = classes.rules[classes.named[name][0]].written;
            (rules, css[written.start..written.end].to_string())
        };
        let (rules, written) = shown("a");
        assert_eq!(written, ".a:hover , i");
        assert_eq!(rules, [".b .a:hover, .b i {\n  top: 0;\n  color: rgb(\n  1 2 3);\n}\n", ".a {\n}\n"]);
        let (rules, written) = shown("b");
        assert_eq!(written, ".a:hover , i");
        assert_eq!(rules[1], ".b {\n  @apply p-2;\n}\n");
    }

    #[test]
    fn a_class_becomes_the_nesting_selector_where_a_rule_is_about_it() {
        let is = |selector, name| naming(selector, name);
        assert_eq!(is(".p-2", "p-2").as_deref(), Some("&"));
        assert_eq!(is(".hover\\:p-2:hover", "hover:p-2").as_deref(), Some("&:hover"));
        assert_eq!(is(".w-1\\/2", "w-1/2").as_deref(), Some("&"));
        assert_eq!(is(".\\32 xl", "2xl").as_deref(), Some("&"));
        assert_eq!(is(".dark .a > .b", "a").as_deref(), Some(".dark & > .b"));
        assert_eq!(is(":is(.a, .b) > i", "a").as_deref(), Some("& > i"));
        assert_eq!(is(":where(.a, .b):hover", "a").as_deref(), Some(":where(&):hover"));
        assert_eq!(is(".a:not(.b)", "a").as_deref(), Some("&:not(.b)"));
        assert_eq!(is(".x:has(.a)", "a").as_deref(), Some(".x:has(&)"));
        for (selector, name) in [
            (".p-20", "p-2"),
            (".a-b", "a"),
            (".x:not(.a)", "a"),
            ("[data-x=\".a\"]", "a"),
            ("a", "a"),
        ] {
            assert_eq!(is(selector, name), None, "{selector}");
        }
    }

    #[test]
    fn a_sheets_rules_are_read_with_what_is_around_them() {
        let css = "@charset \"utf-8\";\n\
            /* .a { color: red } */\n\
            .a { color: blue; &:hover { @media (hover: hover) { color: green } } gap: 1px }\n\
            @media (min-width: 1px) { @supports (a: b) { .a, .b { margin: 0 } } }\n\
            @keyframes k { from { color: red } }\n\
            @font-face { font-family: a; src: url(\"a}.woff\") }\n\
            } .a::after { content: \"}\"; --raw: { x: y }; }\n\
            .a { width: 1px";
        let expected = [
            (".a", "color: blue;"),
            ("@media (hover: hover) | .a:hover", "color: green;"),
            (".a", "gap: 1px;"),
            ("@media (min-width: 1px) | @supports (a: b) | .a, .b", "margin: 0;"),
            (".a::after", "content: \"}\"; --raw:{ x: y };"),
            (".a", "width: 1px;"),
        ];
        let expected: Vec<(String, String)> =
            expected.iter().map(|(at, text)| (at.to_string(), text.to_string())).collect();
        assert_eq!(rules(css, "a"), expected);
        assert_eq!(rules(css, "b").len(), 1);
    }

    #[test]
    fn a_class_with_nothing_in_it_is_still_a_class() {
        let classes = read(".a {} .b { .c { color: red; } } :not(.d) { color: red; }");
        let mut names: Vec<&String> = classes.named.keys().collect();
        names.sort();
        assert_eq!(names, ["a", "b", "c"]);
        assert_eq!(classes.lower("a").unwrap_err(), "it has no declarations");
    }

    /// Layers in the order first named, a layer's own rules after its sublayers', and those in no
    /// layer last, as CSS ranks them.
    #[test]
    fn a_class_reads_its_sheets_layers_in_their_order() {
        let css = "@layer base, late;\n\
            .a { color: none; }\n\
            @layer late { .a { color: late; } }\n\
            @layer base { .a { color: base; } @layer in { .a { color: in; } } }\n\
            @layer base.in { .a { color: again; } }";
        let a = read(css).lower("a").unwrap();
        let colors: Vec<&str> = a.base_properties.iter().map(|p| p.value).collect();
        assert_eq!(colors, ["in", "again", "base", "late", "none"]);
    }

    #[test]
    fn a_minted_name_is_one_ccss_can_write_and_no_two_classes_share_it() {
        assert_eq!(minted("p-2"), "ref--p-2");
        let names = ["hover:p-2", "hover/p-2", "hover_p-2"].map(minted);
        assert!(names[0].starts_with("ref--hover_p-2-") && names[1].starts_with("ref--hover_p-2-"));
        assert_eq!(names[2], "ref--hover_p-2");
        assert_eq!(names.iter().collect::<HashSet<_>>().len(), 3);
        assert!(names.iter().all(|n| is_minted(n)));
    }
}
