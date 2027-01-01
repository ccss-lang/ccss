//! The names a generator's classes can have, for the editor to complete: for Tailwind, the utilities
//! and variants its own compiler lists. The Vite plugin writes the list beside the generator's sheet
//! (`names` in its `tailwind.ts`), so the language server reads a file and runs no Tailwind. The build
//! doesn't read it: a class is composed from the sheet ([`crate::outside`]).
//!
//! The list isn't all Tailwind can make: a value of the author's (`w-[13px]`) is in none.

use serde_json::Value;

/// A generator's list.
#[derive(Debug)]
pub struct Names {
    /// What starts every class, before a `:`: the `tw` of `tw:hover:p-4`.
    prefix: Option<String>,
    /// Each variant without its `:` (`hover`, `group-focus`, `@sm`); one that takes a value of the
    /// author's ends at its bracket (`data-[`).
    variants: Vec<String>,
    /// Each utility, with the place in [`Self::modifiers`] of those it takes: the ones that take the same
    /// together, in the generator's order.
    utilities: Vec<(String, usize)>,
    /// The places in [`Self::utilities`], by name, to look one up.
    by_name: Vec<usize>,
    /// Each set of what can follow a utility's `/`: the `20` of `bg-red-500/20`.
    modifiers: Vec<Vec<String>>,
}

/// A name that could complete a class.
#[derive(Debug, PartialEq, Eq)]
pub struct Candidate {
    /// What it adds to the variants already typed: `p-4`, `hover:`.
    pub label: String,
    /// The class with it: `dark:p-4`, `dark:hover:`.
    pub class: String,
    pub is_variant: bool,
}

impl Names {
    /// The list in `text`, the file the plugin wrote; `None` for any other text.
    pub fn parse(text: &str) -> Option<Names> {
        let list = |value: &Value| -> Option<Vec<String>> {
            value.as_array()?.iter().map(|name| Some(name.as_str()?.to_string())).collect()
        };
        let read: Value = serde_json::from_str(text).ok()?;
        let (mut utilities, mut modifiers) = (Vec::new(), Vec::new());
        for group in read["utilities"].as_array()? {
            utilities.extend(list(&group["names"])?.into_iter().map(|name| (name, modifiers.len())));
            modifiers.push(list(&group["modifiers"])?);
        }
        let mut by_name: Vec<usize> = (0..utilities.len()).collect();
        by_name.sort_unstable_by_key(|&i| &utilities[i].0);
        Some(Names {
            prefix: read["prefix"].as_str().map(str::to_string),
            variants: list(&read["variants"])?,
            utilities,
            by_name,
            modifiers,
        })
    }

    /// Whether `class` is a utility of the list, with any of its variants, one of its modifiers and
    /// `!`: a class the generator makes when it's asked for.
    pub fn has(&self, class: &str) -> bool {
        let mut variants = parts(class);
        let utility = variants.pop().unwrap_or_default();
        if let Some(prefix) = &self.prefix {
            if variants.first() != Some(&prefix.as_str()) {
                return false;
            }
            variants.remove(0);
        }
        let utility = utility.strip_prefix('!').or(utility.strip_suffix('!')).unwrap_or(utility);
        let known = |variant: &&str| !variant.ends_with('[') && self.variants.iter().any(|v| v == variant);
        let modified = |(name, modifier): (&str, &str)| {
            self.modifiers_of(name).is_some_and(|taken| taken.iter().any(|m| m == modifier))
        };
        variants.iter().all(known)
            && (self.modifiers_of(utility).is_some() || utility.rsplit_once('/').is_some_and(modified))
    }

    /// The modifiers the utility `name` takes; `None` where the list has no such utility.
    fn modifiers_of(&self, name: &str) -> Option<&[String]> {
        let at = self.by_name.binary_search_by(|&i| self.utilities[i].0.as_str().cmp(name)).ok()?;
        Some(&self.modifiers[self.utilities[self.by_name[at]].1])
    }

    /// The names that could complete the class of which `typed` is typed, `limit` of them at most: the
    /// nearest first ([`nearness`]), and of those as near, the variants first.
    pub fn completing(&self, typed: &str, limit: usize) -> Vec<Candidate> {
        let mut variants = parts(typed);
        let mut rest = variants.pop().unwrap_or_default();
        let mut lead = typed[..typed.len() - rest.len()].to_string();
        // With no prefix typed yet, each name is offered with it.
        let mut added = String::new();
        let mut found: [Vec<(&str, bool)>; 3] = Default::default();
        match &self.prefix {
            Some(prefix) if variants.is_empty() => added = format!("{prefix}:"),
            Some(prefix) if variants[0] != prefix => return Vec::new(),
            _ => {}
        }
        if let Some(after) = rest.strip_prefix('!') {
            lead.push('!');
            rest = after;
        }
        let candidate = |name: &str, is_variant| Candidate {
            label: format!("{added}{name}"),
            class: format!("{lead}{added}{name}"),
            is_variant,
        };
        if let Some((name, typed)) = rest.rsplit_once('/')
            && let Some(modifiers @ [_, ..]) = self.modifiers_of(name)
        {
            let near = modifiers.iter().filter(|modifier| modifier.starts_with(typed));
            return near.take(limit).map(|m| candidate(&format!("{name}/{m}"), false)).collect();
        }
        for variant in self.variants.iter().filter(|v| !variants.contains(&v.as_str())) {
            if let Some(near) = nearness(variant, rest) {
                found[near].push((variant, true));
            }
        }
        for (name, _) in &self.utilities {
            if let Some(near) = nearness(name, rest) {
                found[near].push((name, false));
            }
        }
        let named = found.into_iter().flatten().map(|(name, is_variant)| {
            match is_variant && !name.ends_with('[') {
                true => candidate(&format!("{name}:"), true),
                false => candidate(name, is_variant),
            }
        });
        let prefix = self.prefix.as_ref().filter(|p| variants.is_empty() && nearness(p, rest) == Some(0));
        let prefix = prefix.map(|p| format!("{p}:")).map(|p| Candidate {
            label: p.clone(),
            class: p,
            is_variant: true,
        });
        prefix.into_iter().chain(named).take(limit).collect()
    }
}

/// How near `name` is to what's `typed` of it, in any case: 0 where it starts so, 1 where it holds it, 2
/// where it has its characters in their order (`bgred` in `bg-red-500`); `None` where it hasn't.
pub fn nearness(name: &str, typed: &str) -> Option<usize> {
    let (name, typed) = (name.as_bytes(), typed.as_bytes());
    if name.len() < typed.len() {
        return None;
    }
    if typed.is_empty() {
        return Some(0);
    }
    if let Some(at) = name.windows(typed.len()).position(|part| part.eq_ignore_ascii_case(typed)) {
        return Some(at.min(1));
    }
    let mut left = name.iter();
    typed.iter().all(|c| left.any(|n| n.eq_ignore_ascii_case(c))).then_some(2)
}

/// A class's variants, then its utility: split at each `:` outside brackets and parentheses.
fn parts(class: &str) -> Vec<&str> {
    let (mut out, mut start, mut depth) = (Vec::new(), 0, 0i32);
    for (i, c) in class.bytes().enumerate() {
        match c {
            b'[' | b'(' => depth += 1,
            b']' | b')' => depth -= 1,
            b':' if depth <= 0 => {
                out.push(&class[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&class[start..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(prefix: &str) -> Names {
        let text = r#"{
            "from": "x", "prefix": PREFIX,
            "variants": ["hover", "dark", "group-hover", "data-["],
            "utilities": [
                { "modifiers": [], "names": ["p-2", "p-10", "w-1/2", "hidden", "-m-2"] },
                { "modifiers": ["5", "50", "100"], "names": ["bg-red-500", "bg-blue-500"] },
                { "modifiers": ["tight"], "names": ["text-sm"] }
            ]
        }"#;
        Names::parse(&text.replace("PREFIX", prefix)).unwrap()
    }

    fn labels(names: &Names, typed: &str) -> Vec<String> {
        names.completing(typed, 100).into_iter().map(|c| c.label).collect()
    }

    #[test]
    fn a_listed_class_is_known_with_its_variants_and_modifiers() {
        let names = names("null");
        for class in ["p-2", "w-1/2", "-m-2", "hover:p-2", "dark:group-hover:p-2", "bg-red-500/50", "text-sm/tight", "!p-2", "p-2!", "dark:!p-2"] {
            assert!(names.has(class), "{class}");
        }
        for class in ["", "p-3", "p-2/50", "bg-red-500/51", "bg-red-500/tight", "nope:p-2", "hover:", "data-[:p-2", "data-[x]:p-2", "p-[2px]", "tw:p-2"] {
            assert!(!names.has(class), "{class}");
        }
    }

    #[test]
    fn a_prefixed_projects_classes_are_known_with_the_prefix_alone() {
        let names = names("\"tw\"");
        assert!(names.has("tw:p-2") && names.has("tw:hover:p-2"));
        assert!(!names.has("p-2") && !names.has("hover:tw:p-2") && !names.has("hover:p-2"));
    }

    #[test]
    fn the_nearest_names_come_first_and_variants_before_utilities() {
        let names = names("null");
        assert_eq!(labels(&names, "h"), ["hover:", "hidden", "group-hover:"]);
        assert_eq!(labels(&names, "P-"), ["p-2", "p-10", "group-hover:"]);
        assert_eq!(labels(&names, "red"), ["bg-red-500"]);
        assert_eq!(labels(&names, "bgblue"), ["bg-blue-500"]);
        assert_eq!(labels(&names, "zz"), [""; 0]);
        assert_eq!(labels(&names, "").len(), 12);
        assert_eq!(names.completing("", 3).len(), 3);
    }

    #[test]
    fn a_name_is_completed_after_the_variants_typed() {
        let names = names("null");
        let of = |typed: &str| {
            let found = names.completing(typed, 100);
            found.into_iter().map(|c| (c.label, c.class, c.is_variant)).collect::<Vec<_>>()
        };
        let one = |label: &str, class: &str, is_variant| (label.to_string(), class.to_string(), is_variant);
        assert_eq!(of("dark:p-1"), [one("p-10", "dark:p-10", false)]);
        assert_eq!(of("data-[a=b:c]:hi"), [one("hidden", "data-[a=b:c]:hidden", false)]);
        assert_eq!(of("dark:!hi"), [one("hidden", "dark:!hidden", false)]);
        assert_eq!(of("dark:dat"), [one("data-[", "dark:data-[", true)]);
        // In a bracket not closed yet, nothing of the list's.
        assert_eq!(of("data-[a:hi"), []);
        // One typed already isn't offered again.
        assert_eq!(of("hover:hover"), [one("group-hover:", "hover:group-hover:", true)]);
    }

    #[test]
    fn a_modifier_is_completed_after_a_utility_that_takes_it() {
        let names = names("null");
        assert_eq!(labels(&names, "bg-red-500/5"), ["bg-red-500/5", "bg-red-500/50"]);
        assert_eq!(labels(&names, "text-sm/"), ["text-sm/tight"]);
        assert_eq!(labels(&names, "p-2/"), [""; 0]);
        // A name's own `/` is no modifier's.
        assert_eq!(labels(&names, "w-1/"), ["w-1/2"]);
        assert_eq!(names.completing("dark:bg-red-500/1", 9)[0].class, "dark:bg-red-500/100");
    }

    #[test]
    fn a_prefix_is_completed_with_each_name_until_its_typed() {
        let names = names("\"tw\"");
        assert_eq!(labels(&names, "p-"), ["tw:p-2", "tw:p-10", "tw:group-hover:"]);
        assert_eq!(names.completing("hid", 9)[0].class, "tw:hidden");
        assert_eq!(labels(&names, "t")[0], "tw:");
        let after = names.completing("tw:p-", 9);
        assert_eq!((after[0].label.as_str(), after[0].class.as_str()), ("p-2", "tw:p-2"));
        assert_eq!(labels(&names, "hover:p-"), [""; 0]);
    }

    #[test]
    fn another_files_text_is_no_list() {
        for text in ["", "{", "[]", "{}", r#"{ "variants": [1], "utilities": [] }"#] {
            assert!(Names::parse(text).is_none(), "{text}");
        }
    }
}
