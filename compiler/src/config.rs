//! `ccss.json` — the project's configuration: how `@compose` names reach other files' classes
//! (`resolution`, [`Resolution`]), the theme axes (`themeAxes`, [`ThemeConfig`]), the
//! reference sheets that declare names set outside the project's `.ccss` files (`references`,
//! [`Reference`]) and the programs that write more of them (`generators`), and what starts a
//! production build's class names (`prefix`, [`prefix_from_json`]).
//!
//! ```json
//! {
//!   "resolution": "scoped",
//!   "prefix": "x",
//!   "themeAxes": {
//!     "palette": ["background", "color"],
//!     "typography": { "properties": ["font-family", "font-size"] },
//!     "spacing": { "properties": ["gap"], "constants": ["padding", "margin"] }
//!   },
//!   "references": [
//!     "./src/outside.css",
//!     { "sheet": "./ccss/kobalte.css", "package": "@kobalte/core", "versions": ["0.13"] }
//!   ],
//!   "generators": { "tailwind": { "entry": "./app.css" } }
//! }
//! ```
//!
//! Every key is optional, and no other key is read: a key that's none of them is an error, which
//! says that a theme axis goes under `themeAxes`, for one written at the top level.
//!
//! `themeAxes` declares the theme **axes** (`palette`, `typography`, …) and, for
//! each, the set of CSS **properties** it covers. Properties are *partitioned*
//! across axes — every property belongs to exactly one axis — so an
//! `@inject { color; }` routes unambiguously to the axis that covers `color`.
//!
//! An axis is written in either of two shapes, both above: an array is short for
//! `{ "properties": [...] }`. The optional `variants` list declares an axis's variants up
//! front; routing doesn't need it.
//!
//! An axis owns the **union** of `properties` and `constants`. Properties in
//! `properties` route to the per-variant `@<axis>[<variant>]` blocks (the value
//! changes per theme); properties in `constants` route to a single invariant
//! `@<keyword>[<axis>]` block emitted as `:root { … }` (written once). A property
//! may appear in both lists — then it is minted in both, the `:root` value acting
//! as a base that any active variant overrides. The cross-axis partition still
//! holds: a property must belong to exactly one axis.

use crate::lower::InjectedToken;
use indexmap::IndexMap;
use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use std::collections::{HashMap, HashSet};
use std::fmt;

// ── Errors ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub message: String,
}

impl ConfigError {
    fn new(message: impl Into<String>) -> Self {
        ConfigError { message: message.into() }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ConfigError {}

// ── Config model ────────────────────────────────────────────────────────────

/// How a file's `@compose` names reach other files' classes: `ccss.json`'s `resolution`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Resolution {
    /// `"global"`, the default: the project's files share one namespace. A file composes any
    /// file's class with no `@import`, and a class name is unique across the project.
    #[default]
    Global,
    /// `"scoped"`: a file composes only its own classes and those of the files it `@import`s,
    /// directly or through them, and two files may each have a class of the same name.
    Scoped,
}

impl Resolution {
    /// The `resolution` of `ccss.json`'s text `input`, read alone: the rest of the file isn't
    /// checked, so this agrees with a reader that wants only the mode (the Vite plugin, the
    /// language server) even where the theme axes have an error. The default when it has none.
    pub fn from_json(input: &str) -> Result<Resolution, ConfigError> {
        match parse_json(input)? {
            Json::Object(entries) => match entries.into_iter().find(|(k, _)| k == "resolution") {
                Some((_, value)) => Resolution::from_value(value),
                None => Ok(Resolution::Global),
            },
            _ => Err(ConfigError::new("ccss.json: top level must be an object")),
        }
    }

    fn from_value(value: Json) -> Result<Resolution, ConfigError> {
        match value {
            Json::String(s) if s == "global" => Ok(Resolution::Global),
            Json::String(s) if s == "scoped" => Ok(Resolution::Scoped),
            _ => Err(ConfigError::new(
                "ccss.json: 'resolution' must be \"global\" or \"scoped\"",
            )),
        }
    }
}

/// A reference sheet `ccss.json` names: CSS that ccss reads for the custom properties it
/// declares and never writes out ([`crate::references`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// The sheet as written. One starting `./`, `../` or `/` is a path from the folder of the
    /// `ccss.json`; any other is a package path (`tailwindcss/theme.css`), found in the nearest
    /// `node_modules` above that folder that has it. A generated one's is its generator's name.
    pub sheet: String,
    /// The package and the versions a hand-written sheet was written for, when it names them.
    pub pin: Option<Pin>,
    /// Whether a generator writes it, one of `ccss.json`'s `generators`. ccss runs none: the Vite
    /// plugin does, and writes the sheet where ccss reads it ([`crate::references::generated_path`]).
    pub generated: bool,
}

/// The package a reference sheet was written for, and its versions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    pub package: String,
    /// Each a version prefix: `"0.13"` is 0.13.0, 0.13.11 or any other 0.13.x; `"1"`, any 1.x.y.
    pub versions: Vec<String>,
}

impl Pin {
    /// Whether the installed version `installed` (a `package.json`'s `version`) is one the sheet
    /// was written for: equal to one of [`Self::versions`], or one with more parts after it
    /// (`0.13` takes `0.13.11` and `0.13.0-rc.1`, not `0.130.0`).
    pub fn holds(&self, installed: &str) -> bool {
        self.versions.iter().any(|prefix| {
            installed == prefix
                || installed.strip_prefix(prefix.as_str()).is_some_and(|rest| rest.starts_with('.'))
        })
    }
}

/// A project's `ccss.json`, read whole.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectConfig {
    pub resolution: Resolution,
    /// Its `themeAxes`; none when it has no `themeAxes`.
    pub theme_axes: ThemeConfig,
    /// Its `references`, in the order written, then its `generators`' sheets; none when it has
    /// neither.
    pub references: Vec<Reference>,
    /// Its `prefix` ([`prefix_from_json`]); none when it has no `prefix`.
    pub prefix: Option<String>,
    pub inline: Inline,
}

/// Which variables a production build writes out as their values (`inline`): see [`crate::inline`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Inline {
    /// `"none"`, the default.
    #[default]
    None,
    /// `"injected"`: those `@inject` mints.
    Injected,
}

impl Inline {
    /// The `inline` of `ccss.json`'s text `input`, read alone, as [`Resolution::from_json`] reads the
    /// mode.
    pub fn from_json(input: &str) -> Result<Inline, ConfigError> {
        match parse_json(input)? {
            Json::Object(entries) => {
                entries.into_iter().find(|(k, _)| k == "inline").map_or(Ok(Inline::None), |(_, v)| Inline::from_value(v))
            }
            _ => Err(ConfigError::new("ccss.json: top level must be an object")),
        }
    }

    fn from_value(value: Json) -> Result<Inline, ConfigError> {
        match value {
            Json::String(s) if s == "none" => Ok(Inline::None),
            Json::String(s) if s == "injected" => Ok(Inline::Injected),
            _ => Err(ConfigError::new("ccss.json: 'inline' must be \"none\" or \"injected\"")),
        }
    }
}

impl ProjectConfig {
    /// Parse and validate a `ccss.json` document: its `resolution` ([`Resolution`]), its
    /// `themeAxes` ([`ThemeConfig::from_json`]), its `references` and `generators` ([`Reference`])
    /// its `prefix` ([`prefix_from_json`]) and its `inline` ([`Inline`]). A key that's none of them is an error, which names the
    /// key it may be a misspelling of, or else says the theme axes go under `themeAxes`.
    pub fn from_json(input: &str) -> Result<ProjectConfig, ConfigError> {
        let Json::Object(entries) = parse_json(input)? else {
            return Err(ConfigError::new("ccss.json: top level must be an object"));
        };
        let mut config = ProjectConfig::default();
        let mut generated = Vec::new();
        for (key, value) in entries {
            match key.as_str() {
                "resolution" => config.resolution = Resolution::from_value(value)?,
                "themeAxes" => config.theme_axes = ThemeConfig::from_value(value)?,
                "references" => config.references = Reference::list_from_value(value)?,
                "generators" => generated = Reference::generated_from_value(value)?,
                "prefix" => config.prefix = Some(prefix_from_value(value)?),
                "inline" => config.inline = Inline::from_value(value)?,
                _ => {
                    const KEYS: [&str; 6] =
                        ["generators", "inline", "prefix", "references", "resolution", "themeAxes"];
                    let message = match crate::checks::nearest(&key, KEYS) {
                        Some(near) => {
                            format!("ccss.json: unknown key '{key}'; did you mean '{near}'?")
                        }
                        None => format!(
                            "ccss.json: unknown key '{key}': its keys are 'generators', 'inline', \
                             'prefix', 'references', 'resolution' and 'themeAxes', and a theme axis goes \
                             under 'themeAxes' ({{ \"themeAxes\": {{ \"{key}\": … }} }})"
                        ),
                    };
                    return Err(ConfigError::new(message));
                }
            }
        }
        config.references.extend(generated);
        Ok(config)
    }
}

/// The `prefix` of `ccss.json`'s text `input`, read alone, as [`Resolution::from_json`] reads the
/// mode; none when it has none. It starts every class name of a production build, so two sheets
/// built apart can't collide on one page: empty for none, where nothing else's classes share the
/// page ([`crate::prod::check_prefix`]).
pub fn prefix_from_json(input: &str) -> Result<Option<String>, ConfigError> {
    match parse_json(input)? {
        Json::Object(entries) => entries.into_iter().find(|(k, _)| k == "prefix").map(|(_, v)| prefix_from_value(v)).transpose(),
        _ => Err(ConfigError::new("ccss.json: top level must be an object")),
    }
}

fn prefix_from_value(value: Json) -> Result<String, ConfigError> {
    let Json::String(prefix) = value else {
        return Err(ConfigError::new("ccss.json: 'prefix' must be a string, \"\" for none"));
    };
    crate::prod::check_prefix(&prefix).map_err(|e| ConfigError::new(format!("ccss.json: 'prefix' {e}")))?;
    Ok(prefix)
}

impl Reference {
    /// The `references` of `ccss.json`'s text `input`, then its `generators`' sheets, read alone, as
    /// [`Resolution::from_json`] reads the mode: an error in another key doesn't hide them. None
    /// when it has neither.
    pub fn list_from_json(input: &str) -> Result<Vec<Reference>, ConfigError> {
        let Json::Object(entries) = parse_json(input)? else {
            return Err(ConfigError::new("ccss.json: top level must be an object"));
        };
        let (mut named, mut generated) = (Vec::new(), Vec::new());
        for (key, value) in entries {
            match key.as_str() {
                "references" => named = Reference::list_from_value(value)?,
                "generators" => generated = Reference::generated_from_value(value)?,
                _ => {}
            }
        }
        named.extend(generated);
        Ok(named)
    }

    /// The sheet of each of `generators`: an object of each generator's name and its `entry`, the
    /// CSS file it reads. The name is the sheet's file name too, so it's letters, digits and `-`.
    fn generated_from_value(value: Json) -> Result<Vec<Reference>, ConfigError> {
        const SHAPE: &str = "such as { \"tailwind\": { \"entry\": \"./app.css\" } }";
        let Json::Object(generators) = value else {
            return Err(ConfigError::new(format!(
                "ccss.json: 'generators' must be an object of each generator's name and its \
                 'entry', {SHAPE}"
            )));
        };
        let mut out = Vec::new();
        for (name, value) in generators {
            if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                return Err(ConfigError::new(format!(
                    "ccss.json: '{name}' isn't a generator's name, {SHAPE}"
                )));
            }
            let entries = match value {
                Json::Object(entries) => entries,
                _ => Vec::new(),
            };
            if let Some((key, _)) = entries.iter().find(|(key, _)| key != "entry") {
                return Err(ConfigError::new(format!(
                    "ccss.json: unknown key '{key}' in the generator '{name}': its key is 'entry'"
                )));
            }
            match entries.into_iter().next() {
                Some((_, Json::String(entry))) if !entry.trim().is_empty() => {}
                _ => {
                    return Err(ConfigError::new(format!(
                        "ccss.json: the generator '{name}' names its 'entry', the path of a CSS \
                         file, {SHAPE}"
                    )));
                }
            }
            out.push(Reference { sheet: name, pin: None, generated: true });
        }
        Ok(out)
    }

    fn list_from_value(value: Json) -> Result<Vec<Reference>, ConfigError> {
        let Json::Array(items) = value else {
            return Err(ConfigError::new(
                "ccss.json: 'references' must be a list of reference sheets, each a path or \
                 { \"sheet\", \"package\", \"versions\" }",
            ));
        };
        items.into_iter().map(Reference::from_value).collect()
    }

    /// One entry of `references`: a sheet's path, or an object with its `sheet`, and its
    /// `package` and `versions` when it's pinned.
    fn from_value(value: Json) -> Result<Reference, ConfigError> {
        let entries = match value {
            Json::String(sheet) => {
                return Ok(Reference { sheet: sheet_path(sheet)?, pin: None, generated: false });
            }
            Json::Object(entries) => entries,
            _ => {
                return Err(ConfigError::new(
                    "ccss.json: each of 'references' is a sheet's path or an object with its \
                     'sheet'",
                ));
            }
        };
        let (mut sheet, mut package, mut versions) = (None, None, None);
        for (key, value) in entries {
            match (key.as_str(), value) {
                ("sheet", Json::String(s)) => sheet = Some(sheet_path(s)?),
                ("package", Json::String(p)) if !p.is_empty() => package = Some(p),
                ("versions", Json::Array(items)) => versions = Some(items),
                ("sheet" | "package" | "versions", _) => {
                    return Err(ConfigError::new(format!(
                        "ccss.json: a reference's '{key}' must be {}",
                        match key.as_str() {
                            "sheet" => "a path",
                            "package" => "a package's name",
                            _ => "a list of versions, such as [\"0.13\"]",
                        }
                    )));
                }
                _ => {
                    const KEYS: [&str; 3] = ["package", "sheet", "versions"];
                    let message = match crate::checks::nearest(&key, KEYS) {
                        Some(near) => format!(
                            "ccss.json: unknown key '{key}' in a reference; did you mean '{near}'?"
                        ),
                        None => format!(
                            "ccss.json: unknown key '{key}' in a reference: its keys are \
                             'sheet', 'package' and 'versions'"
                        ),
                    };
                    return Err(ConfigError::new(message));
                }
            }
        }
        let Some(sheet) = sheet else {
            return Err(ConfigError::new("ccss.json: a reference names its 'sheet'"));
        };
        let pin = match (package, versions) {
            (None, None) => None,
            (Some(package), Some(items)) => {
                let versions = items
                    .into_iter()
                    .map(|item| match item {
                        Json::String(v) if is_version_prefix(&v) => Ok(v),
                        Json::String(v) => Err(ConfigError::new(format!(
                            "ccss.json: '{v}', a version of '{sheet}', isn't a version or the \
                             start of one, such as \"0.13\" (any 0.13.x) or \"2.1.1\""
                        ))),
                        _ => Err(ConfigError::new(format!(
                            "ccss.json: the versions of '{sheet}' must be strings, such as \"0.13\""
                        ))),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if versions.is_empty() {
                    return Err(ConfigError::new(format!(
                        "ccss.json: '{sheet}' names no version of '{package}'"
                    )));
                }
                Some(Pin { package, versions })
            }
            _ => {
                return Err(ConfigError::new(format!(
                    "ccss.json: '{sheet}' names a 'package' and its 'versions', or neither"
                )));
            }
        };
        Ok(Reference { sheet, pin, generated: false })
    }
}

/// A reference's sheet, which can't be empty.
fn sheet_path(sheet: String) -> Result<String, ConfigError> {
    if sheet.trim().is_empty() {
        return Err(ConfigError::new("ccss.json: a reference's sheet is an empty path"));
    }
    Ok(sheet)
}

/// Whether `v` is a version or its start: one to three numbers joined by `.` (`0`, `0.13`,
/// `0.13.11`), and after three, a prerelease (`1.0.0-beta.2`).
fn is_version_prefix(v: &str) -> bool {
    let (core, pre) = match v.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (v, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    let numbers = (1..=3).contains(&parts.len())
        && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    numbers && pre.is_none_or(|pre| parts.len() == 3 && !pre.is_empty())
}

/// The `version` of a `package.json`'s text, if it has one.
pub fn package_version(input: &str) -> Option<String> {
    match parse_json(input).ok()? {
        Json::Object(entries) => entries.into_iter().find_map(|(k, v)| match (k.as_str(), v) {
            ("version", Json::String(v)) => Some(v),
            _ => None,
        }),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AxisConfig {
    /// CSS properties routed to this axis's per-variant `@<axis>[<variant>]`
    /// blocks (the value changes per theme variant), in declaration order.
    pub properties: Vec<String>,
    /// CSS properties routed to this axis's invariant `@<keyword>[<axis>]` block
    /// (written once, the same across every variant), in declaration order. A
    /// property may appear in both `properties` and `constants` — then it is
    /// minted in both places (an invariant `:root` base plus a per-variant
    /// override that wins by specificity when its variant is active).
    pub constants: Vec<String>,
    /// Optionally pre-declared variants for this axis (empty when discovered
    /// from `@<axis>[<variant>]` blocks instead).
    pub variants: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ThemeConfig {
    /// axis name → its configuration, in declaration order.
    pub axes: IndexMap<String, AxisConfig>,
    /// property → owning axis, derived from each axis's `properties ∪ constants`.
    /// Built once at load so routing is a hash lookup and the cross-axis
    /// partition invariant is checked eagerly.
    property_to_axis: HashMap<String, String>,
    /// Properties listed in some axis's `properties` (route to variant blocks).
    variant_props: HashSet<String>,
    /// Properties listed in some axis's `constants` (route to the invariant block).
    constant_props: HashSet<String>,
}

/// An [`InjectedToken`] paired with the axis its property routes to and the
/// destination(s) within that axis. `to_variants` and `to_constants` are not
/// mutually exclusive — a property in both config lists sets both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutedToken {
    pub token: InjectedToken,
    pub axis: String,
    /// Route to the per-variant `@<axis>[<variant>]` blocks.
    pub to_variants: bool,
    /// Route to the invariant `@<keyword>[<axis>]` block.
    pub to_constants: bool,
}

impl ThemeConfig {
    /// Parse and validate the text of a `themeAxes` object, `ccss.json`'s theme axes
    /// ([`ProjectConfig::from_json`] reads the whole file).
    ///
    /// Fails if the JSON is malformed, an axis entry has the wrong shape, or a
    /// property is covered by more than one axis (a partition violation).
    pub fn from_json(input: &str) -> Result<ThemeConfig, ConfigError> {
        ThemeConfig::from_value(parse_json(input)?)
    }

    fn from_value(value: Json) -> Result<ThemeConfig, ConfigError> {
        let obj = match value {
            Json::Object(entries) => entries,
            _ => {
                return Err(ConfigError::new(
                    "ccss.json: 'themeAxes' must be an object of axis → config",
                ));
            }
        };

        let mut axes: IndexMap<String, AxisConfig> = IndexMap::new();
        let mut property_to_axis: HashMap<String, String> = HashMap::new();
        let mut variant_props: HashSet<String> = HashSet::new();
        let mut constant_props: HashSet<String> = HashSet::new();

        for (axis, value) in obj {
            let axis_cfg = AxisConfig::from_json(&axis, value)?;
            // An axis owns the *union* of its variant `properties` and its
            // `constants`; a property listed in both lists of the same axis is the
            // intended "both destinations" case, not a collision. The partition
            // invariant only forbids a property appearing under two *different* axes.
            for prop in axis_cfg.properties.iter().chain(&axis_cfg.constants) {
                match property_to_axis.get(prop) {
                    Some(existing) if existing != &axis => {
                        return Err(ConfigError::new(format!(
                            "ccss.json: property '{prop}' is covered by both axis '{existing}' and \
                             axis '{axis}'; each property must belong to exactly one axis"
                        )));
                    }
                    _ => {
                        property_to_axis.insert(prop.clone(), axis.clone());
                    }
                }
            }
            variant_props.extend(axis_cfg.properties.iter().cloned());
            constant_props.extend(axis_cfg.constants.iter().cloned());
            axes.insert(axis, axis_cfg);
        }

        Ok(ThemeConfig { axes, property_to_axis, variant_props, constant_props })
    }

    /// The axis that covers `property`, if any.
    pub fn axis_for(&self, property: &str) -> Option<&str> {
        self.property_to_axis.get(property).map(String::as_str)
    }

    /// Route a registry of injected tokens to their axes.
    ///
    /// Returns one [`RoutedToken`] per input token, or collects an error for
    /// every token whose property no axis covers — so a misconfigured project
    /// surfaces all offending injects at once rather than one per build.
    pub fn route(&self, tokens: &[InjectedToken]) -> Result<Vec<RoutedToken>, Vec<ConfigError>> {
        let mut routed = Vec::with_capacity(tokens.len());
        let mut errors = Vec::new();
        for token in tokens {
            match self.axis_for(&token.property) {
                Some(axis) => routed.push(RoutedToken {
                    token: token.clone(),
                    axis: axis.to_string(),
                    // A covered property is in at least one of the two lists, so at
                    // least one flag is always true.
                    to_variants: self.variant_props.contains(&token.property),
                    to_constants: self.constant_props.contains(&token.property),
                }),
                None => errors.push(ConfigError::new(format!(
                    "'{}' (injected by '{}') is not covered by any axis in ccss.json",
                    token.property, token.component
                ))),
            }
        }
        if errors.is_empty() { Ok(routed) } else { Err(errors) }
    }
}

impl AxisConfig {
    fn from_json(axis: &str, value: Json) -> Result<AxisConfig, ConfigError> {
        match value {
            // Shorthand: ["background", "color"] == { "properties": [...] }.
            Json::Array(items) => Ok(AxisConfig {
                properties: string_array(axis, "properties", items)?,
                constants: Vec::new(),
                variants: Vec::new(),
            }),
            Json::Object(entries) => {
                let mut properties = None;
                let mut constants = Vec::new();
                let mut variants = Vec::new();
                for (key, val) in entries {
                    match key.as_str() {
                        "properties" => properties = Some(expect_array(axis, "properties", val)?),
                        "constants" => constants = expect_array(axis, "constants", val).and_then(|a| string_array(axis, "constants", a))?,
                        "variants" => variants = expect_array(axis, "variants", val).and_then(|a| string_array(axis, "variants", a))?,
                        _ => {
                            const KEYS: [&str; 3] = ["constants", "properties", "variants"];
                            let message = match crate::checks::nearest(&key, KEYS) {
                                Some(near) => format!(
                                    "ccss.json: unknown key '{key}' in the axis '{axis}'; did you mean '{near}'?"
                                ),
                                None => format!(
                                    "ccss.json: unknown key '{key}' in the axis '{axis}': its keys are \
                                     'properties', 'constants' and 'variants'"
                                ),
                            };
                            return Err(ConfigError::new(message));
                        }
                    }
                }
                let properties = match properties {
                    Some(items) => string_array(axis, "properties", items)?,
                    None => Vec::new(),
                };
                Ok(AxisConfig { properties, constants, variants })
            }
            _ => Err(ConfigError::new(format!(
                "ccss.json: axis '{axis}' must be an array of properties or an object with a \
                 'properties' array"
            ))),
        }
    }
}

fn expect_array(axis: &str, field: &str, value: Json) -> Result<Vec<Json>, ConfigError> {
    match value {
        Json::Array(items) => Ok(items),
        _ => Err(ConfigError::new(format!("ccss.json: axis '{axis}' field '{field}' must be an array"))),
    }
}

fn string_array(axis: &str, field: &str, items: Vec<Json>) -> Result<Vec<String>, ConfigError> {
    items
        .into_iter()
        .map(|item| match item {
            Json::String(s) => Ok(s),
            _ => Err(ConfigError::new(format!(
                "ccss.json: axis '{axis}' field '{field}' must contain only strings"
            ))),
        })
        .collect()
}

// ── JSON ─────────────────────────────────────────────────────────────────────

/// A JSON value whose objects keep every key in the order written, which `serde_json::Value`
/// doesn't: the axes of `themeAxes` are in the order they're listed.
#[derive(Debug, Clone, PartialEq)]
enum Json {
    Object(Vec<(String, Json)>),
    Array(Vec<Json>),
    String(String),
    /// A number, a boolean or null: no key takes one.
    Other,
}

/// `input` as JSON; the error says the line and column it stops making sense at.
fn parse_json(input: &str) -> Result<Json, ConfigError> {
    serde_json::from_str(input).map_err(|e| ConfigError::new(format!("ccss.json: {e}")))
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Json, D::Error> {
        deserializer.deserialize_any(JsonVisitor)
    }
}

struct JsonVisitor;

impl<'de> Visitor<'de> for JsonVisitor {
    type Value = Json;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Json, A::Error> {
        let mut entries = Vec::new();
        while let Some(entry) = map.next_entry()? {
            entries.push(entry);
        }
        Ok(Json::Object(entries))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Json, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element()? {
            items.push(item);
        }
        Ok(Json::Array(items))
    }

    fn visit_str<E>(self, s: &str) -> Result<Json, E> {
        Ok(Json::String(s.to_string()))
    }

    fn visit_bool<E>(self, _: bool) -> Result<Json, E> {
        Ok(Json::Other)
    }

    fn visit_i64<E>(self, _: i64) -> Result<Json, E> {
        Ok(Json::Other)
    }

    fn visit_u64<E>(self, _: u64) -> Result<Json, E> {
        Ok(Json::Other)
    }

    fn visit_f64<E>(self, _: f64) -> Result<Json, E> {
        Ok(Json::Other)
    }

    fn visit_unit<E>(self) -> Result<Json, E> {
        Ok(Json::Other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(var: &str, prop: &str, comp: &str) -> InjectedToken {
        let block = crate::ast::Span { start: 0, end: 0 };
        InjectedToken { var_name: var.into(), property: prop.into(), component: comp.into(), group: None, block }
    }

    #[test]
    fn parses_array_and_object_axis_shapes() {
        let cfg = ThemeConfig::from_json(
            r#"{
              "palette": ["background", "color"],
              "typography": { "properties": ["font-size"], "variants": ["regular", "tight"] },
              "spacing": {}
            }"#,
        )
        .unwrap();

        assert_eq!(cfg.axes["palette"].properties, vec!["background", "color"]);
        assert_eq!(cfg.axes["typography"].variants, vec!["regular", "tight"]);
        assert!(cfg.axes["spacing"].properties.is_empty());
        assert_eq!(cfg.axis_for("color"), Some("palette"));
        assert_eq!(cfg.axis_for("font-size"), Some("typography"));
        assert_eq!(cfg.axis_for("nope"), None);
    }

    #[test]
    fn rejects_property_covered_by_two_axes() {
        let err = ThemeConfig::from_json(
            r#"{ "palette": ["color"], "ink": ["color"] }"#,
        )
        .unwrap_err();
        assert!(err.message.contains("covered by both"), "{}", err.message);
    }

    #[test]
    fn routes_tokens_to_axes_and_reports_uncovered() {
        let cfg = ThemeConfig::from_json(r#"{ "palette": ["color", "background"] }"#).unwrap();

        let ok = cfg
            .route(&[token("--button-color", "color", "button")])
            .unwrap();
        assert_eq!(ok[0].axis, "palette");

        let errs = cfg
            .route(&[token("--button-gap", "gap", "button")])
            .unwrap_err();
        assert_eq!(errs.len(), 1);
        assert!(errs[0].message.contains("'gap'"), "{}", errs[0].message);
        assert!(errs[0].message.contains("button"), "{}", errs[0].message);
    }

    #[test]
    fn parses_constants_list_and_routes_destinations() {
        // `gap` → variants only, `margin` → constants only, `padding` → both.
        let cfg = ThemeConfig::from_json(
            r#"{ "spacing": { "properties": ["gap", "padding"], "constants": ["padding", "margin"] } }"#,
        )
        .unwrap();
        assert_eq!(cfg.axes["spacing"].properties, vec!["gap", "padding"]);
        assert_eq!(cfg.axes["spacing"].constants, vec!["padding", "margin"]);
        // every property routes to the one axis (union membership)
        assert_eq!(cfg.axis_for("gap"), Some("spacing"));
        assert_eq!(cfg.axis_for("margin"), Some("spacing"));

        let r = cfg
            .route(&[
                token("--card-gap", "gap", "card"),
                token("--card-margin", "margin", "card"),
                token("--card-padding", "padding", "card"),
            ])
            .unwrap();
        // gap → variants only
        assert!(r[0].to_variants && !r[0].to_constants, "gap: {:?}", r[0]);
        // margin → constants only
        assert!(!r[1].to_variants && r[1].to_constants, "margin: {:?}", r[1]);
        // padding → both
        assert!(r[2].to_variants && r[2].to_constants, "padding: {:?}", r[2]);
    }

    #[test]
    fn property_in_both_lists_of_one_axis_is_not_a_partition_error() {
        // Same property in `properties` and `constants` of the SAME axis is the
        // intended "both destinations" case, not a collision.
        let cfg = ThemeConfig::from_json(
            r#"{ "spacing": { "properties": ["padding"], "constants": ["padding"] } }"#,
        );
        assert!(cfg.is_ok(), "{:?}", cfg.err());
    }

    #[test]
    fn constants_only_axis_still_partitions_across_axes() {
        // A constants-listed property in a second axis is still a partition violation.
        let err = ThemeConfig::from_json(
            r#"{ "spacing": { "constants": ["padding"] }, "layout": { "properties": ["padding"] } }"#,
        )
        .unwrap_err();
        assert!(err.message.contains("covered by both"), "{}", err.message);
    }

    /// An axis's object holds `properties`, `constants` and `variants`; any other key is an error
    /// that names the axis.
    #[test]
    fn an_axis_refuses_any_other_key() {
        let err = |text: &str| ProjectConfig::from_json(text).unwrap_err().message;
        assert_eq!(
            err(r#"{ "themeAxes": { "palette": { "propertys": ["color"] } } }"#),
            "ccss.json: unknown key 'propertys' in the axis 'palette'; did you mean 'properties'?"
        );
        assert_eq!(
            err(r#"{ "themeAxes": { "palette": { "properties": ["color"], "defaults": "dark" } } }"#),
            "ccss.json: unknown key 'defaults' in the axis 'palette': its keys are 'properties', \
             'constants' and 'variants'"
        );
    }

    /// `ccss.json` holds `resolution` and `themeAxes`, each optional; any other key is an
    /// error that says where it may belong.
    #[test]
    fn reads_resolution_and_theme_axes_and_refuses_any_other_key() {
        let config = ProjectConfig::from_json(
            r#"{ "resolution": "scoped", "themeAxes": { "palette": ["color"] } }"#,
        )
        .unwrap();
        assert_eq!(config.resolution, Resolution::Scoped);
        assert_eq!(config.theme_axes.axis_for("color"), Some("palette"));
        let none = ProjectConfig::from_json("{}").unwrap();
        assert_eq!((none.resolution, none.theme_axes.axes.len()), (Resolution::Global, 0));

        let flat = ProjectConfig::from_json(r#"{ "palette": ["color"] }"#).unwrap_err().message;
        assert_eq!(
            flat,
            "ccss.json: unknown key 'palette': its keys are 'generators', 'inline', 'prefix', 'references', \
             'resolution' and 'themeAxes', and a theme axis goes under 'themeAxes' ({ \
             \"themeAxes\": { \"palette\": … } })"
        );
        let typo = ProjectConfig::from_json(r#"{ "resolutoin": "scoped" }"#).unwrap_err().message;
        assert_eq!(typo, "ccss.json: unknown key 'resolutoin'; did you mean 'resolution'?");
        let mode = ProjectConfig::from_json(r#"{ "resolution": "local" }"#).unwrap_err().message;
        assert_eq!(mode, "ccss.json: 'resolution' must be \"global\" or \"scoped\"");
    }

    /// `prefix` is a string, empty for none or an identifier's start; read alone, an error
    /// elsewhere in the file doesn't hide it.
    #[test]
    fn a_prefix_is_empty_or_an_identifier() {
        assert_eq!(ProjectConfig::from_json(r#"{ "prefix": "x" }"#).unwrap().prefix.as_deref(), Some("x"));
        assert_eq!(ProjectConfig::from_json(r#"{ "prefix": "" }"#).unwrap().prefix.as_deref(), Some(""));
        assert_eq!(ProjectConfig::from_json("{}").unwrap().prefix, None);
        assert_eq!(prefix_from_json(r#"{ "prefix": "_a-1", "resolution": "local" }"#).unwrap().as_deref(), Some("_a-1"));
        assert_eq!(prefix_from_json(r#"{ "resolution": "scoped" }"#).unwrap(), None);
        assert_eq!(
            prefix_from_json(r#"{ "prefix": "1x" }"#).unwrap_err().message,
            "ccss.json: 'prefix' \"1x\": a prefix is empty, or a letter or `_` then letters, digits, `_` or `-`"
        );
        assert_eq!(prefix_from_json(r#"{ "prefix": 2 }"#).unwrap_err().message, "ccss.json: 'prefix' must be a string, \"\" for none");
    }

    #[test]
    fn inline_is_none_or_injected() {
        assert_eq!(Inline::from_json(r#"{ "inline": "injected", "resolution": "local" }"#).unwrap(), Inline::Injected);
        assert_eq!(Inline::from_json(r#"{ "inline": "none" }"#).unwrap(), Inline::None);
        assert_eq!(Inline::from_json("{}").unwrap(), Inline::None);
        let said = "ccss.json: 'inline' must be \"none\" or \"injected\"";
        assert_eq!(Inline::from_json(r#"{ "inline": true }"#).unwrap_err().message, said);
        assert_eq!(ProjectConfig::from_json(r#"{ "inline": "all" }"#).unwrap_err().message, said);
        assert_eq!(ProjectConfig::from_json(r#"{ "inline": "injected" }"#).unwrap().inline, Inline::Injected);
    }

    /// The mode is read alone: an error elsewhere in the file doesn't hide it.
    #[test]
    fn resolution_is_read_without_the_theme_axes() {
        let both = r#"{ "themeAxes": { "a": ["color"], "b": ["color"] }, "resolution": "scoped" }"#;
        assert!(ProjectConfig::from_json(both).is_err());
        assert_eq!(Resolution::from_json(both), Ok(Resolution::Scoped));
        assert_eq!(Resolution::from_json(r#"{ "themeAxes": {} }"#), Ok(Resolution::Global));
        assert!(Resolution::from_json(r#"{ "resolution": 1 }"#).is_err());
    }

    #[test]
    fn rejects_malformed_json() {
        assert!(ThemeConfig::from_json(r#"{ "palette": ["color", ] }"#).is_err()); // trailing comma
        assert!(ThemeConfig::from_json(r#"{ "palette": "color" }"#).is_err()); // wrong shape
        assert!(ThemeConfig::from_json(r#"not json"#).is_err());
        assert!(ThemeConfig::from_json(r#"{} junk"#).is_err()); // trailing junk
        let missing = ProjectConfig::from_json("{\n  \"prefix\": \"x\"\n  \"resolution\": \"global\"\n}").unwrap_err().message;
        assert_eq!(missing, "ccss.json: expected `,` or `}` at line 3 column 3");
    }

    /// `references` lists sheets: a path, or an object with its `sheet` and, pinned, its
    /// `package` and `versions`. Each is checked; it's read alone as the mode is.
    #[test]
    fn reads_references_and_their_pins() {
        let config = ProjectConfig::from_json(
            r#"{ "references": [ "./outside.css", "tailwindcss/theme.css",
                { "sheet": "./ccss/kobalte.css", "package": "@kobalte/core", "versions": ["0.13", "0.14.2"] },
                { "sheet": "./plain.css" } ] }"#,
        )
        .unwrap();
        let sheets: Vec<&str> = config.references.iter().map(|r| r.sheet.as_str()).collect();
        assert_eq!(sheets, ["./outside.css", "tailwindcss/theme.css", "./ccss/kobalte.css", "./plain.css"]);
        let pin = config.references[2].pin.as_ref().unwrap();
        assert_eq!((pin.package.as_str(), pin.versions.len()), ("@kobalte/core", 2));
        assert!(config.references[0].pin.is_none() && config.references[3].pin.is_none());

        let err = |text: &str| ProjectConfig::from_json(text).unwrap_err().message;
        assert_eq!(
            err(r#"{ "references": "./a.css" }"#),
            "ccss.json: 'references' must be a list of reference sheets, each a path or \
             { \"sheet\", \"package\", \"versions\" }"
        );
        assert_eq!(
            err(r#"{ "references": [{ "sheet": "./a.css", "version": ["1"] }] }"#),
            "ccss.json: unknown key 'version' in a reference; did you mean 'versions'?"
        );
        assert_eq!(
            err(r#"{ "references": [{ "sheet": "./a.css", "package": "p" }] }"#),
            "ccss.json: './a.css' names a 'package' and its 'versions', or neither"
        );
        assert_eq!(
            err(r#"{ "references": [{ "sheet": "./a.css", "package": "p", "versions": ["^0.13"] }] }"#),
            "ccss.json: '^0.13', a version of './a.css', isn't a version or the start of one, \
             such as \"0.13\" (any 0.13.x) or \"2.1.1\""
        );
        assert_eq!(
            err(r#"{ "references": [{ "sheet": "./a.css", "package": "p", "versions": [] }] }"#),
            "ccss.json: './a.css' names no version of 'p'"
        );
        assert_eq!(err(r#"{ "references": [{ "package": "p" }] }"#), "ccss.json: a reference names its 'sheet'");
        assert_eq!(err(r#"{ "references": [""] }"#), "ccss.json: a reference's sheet is an empty path");

        let both = r#"{ "themeAxes": { "a": ["color"], "b": ["color"] }, "references": ["./x.css"] }"#;
        assert!(ProjectConfig::from_json(both).is_err());
        assert_eq!(Reference::list_from_json(both).unwrap().len(), 1);
        assert_eq!(Reference::list_from_json("{}").unwrap(), Vec::new());
    }

    /// `generators` names each generator's entry; its sheet is a reference after those written.
    #[test]
    fn reads_generators_as_references_they_write() {
        let text = r#"{ "generators": { "tailwind": { "entry": "./app.css" } }, "references": ["./x.css"] }"#;
        for references in
            [ProjectConfig::from_json(text).unwrap().references, Reference::list_from_json(text).unwrap()]
        {
            let read: Vec<_> = references.iter().map(|r| (r.sheet.as_str(), r.generated)).collect();
            assert_eq!(read, [("./x.css", false), ("tailwind", true)]);
        }
        let err = |text: &str| ProjectConfig::from_json(text).unwrap_err().message;
        assert_eq!(
            err(r#"{ "generators": ["tailwind"] }"#),
            "ccss.json: 'generators' must be an object of each generator's name and its 'entry', \
             such as { \"tailwind\": { \"entry\": \"./app.css\" } }"
        );
        for none in [r#"{}"#, r#"{ "entry": "" }"#, r#"{ "entry": 1 }"#, r#""./app.css""#] {
            assert_eq!(
                err(&format!(r#"{{ "generators": {{ "tailwind": {none} }} }}"#)),
                "ccss.json: the generator 'tailwind' names its 'entry', the path of a CSS file, \
                 such as { \"tailwind\": { \"entry\": \"./app.css\" } }"
            );
        }
        assert_eq!(
            err(r#"{ "generators": { "tailwind": { "entry": "./a.css", "layer": "x" } } }"#),
            "ccss.json: unknown key 'layer' in the generator 'tailwind': its key is 'entry'"
        );
        // Its name is a file's, so it holds no path.
        assert!(err(r#"{ "generators": { "../x": { "entry": "./a.css" } } }"#).contains("'../x' isn't a generator's name"));
    }

    /// A version prefix holds a version equal to it or with more parts after it.
    #[test]
    fn a_pin_holds_the_versions_it_starts() {
        let pin = Pin { package: "p".into(), versions: vec!["0.13".into(), "2".into()] };
        for v in ["0.13", "0.13.0", "0.13.11", "0.13.0-rc.1", "2.0.0", "2.11.4"] {
            assert!(pin.holds(v), "{v}");
        }
        for v in ["0.130.0", "0.14.0", "0.1", "1.0.0", "20.0.0", ""] {
            assert!(!pin.holds(v), "{v}");
        }
        for v in ["0", "0.13", "0.13.11", "1.0.0-beta.2"] {
            assert!(is_version_prefix(v), "{v}");
        }
        for v in ["", "^0.13", "0.13.x", "1.2.3.4", "0.13-beta", "v1", "1..2", "1.0.0-"] {
            assert!(!is_version_prefix(v), "{v}");
        }
        assert_eq!(package_version(r#"{ "name": "p", "version": "0.13.11" }"#).as_deref(), Some("0.13.11"));
        assert_eq!(package_version(r#"{ "name": "p" }"#), None);
        assert_eq!(package_version("not json"), None);
    }

    #[test]
    fn handles_string_escapes_in_keys_and_values() {
        let cfg = ThemeConfig::from_json(r#"{ "pal\u0065tte": ["border\u002dcolor"] }"#).unwrap();
        assert_eq!(cfg.axis_for("border-color"), Some("palette"));
    }

    #[test]
    fn axes_keep_the_order_written() {
        let cfg = ThemeConfig::from_json(r#"{ "z": ["color"], "a": ["gap"], "m": ["font-size"] }"#).unwrap();
        assert_eq!(cfg.axes.keys().collect::<Vec<_>>(), ["z", "a", "m"]);
    }
}
