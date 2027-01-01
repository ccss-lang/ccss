//! Lengths worked out: the one place in this crate that evaluates a value.
//!
//! A theme's value as written (`16px`, `4rem`, `calc(2rem + 2 * 8px)`, `clamp(24px, 50%, 64px)`),
//! once whatever reads it has put its `var()`s in, worked out to pixels by css-values-4's
//! arithmetic, for what draws a theme without a browser. The subset: numbers, `px`, `rem` (of the
//! root size the caller gives), `%` (of what the caller says, per call); `+`, `-`, `*` and `/`
//! inside `calc()`, `min()`, `max()` and `clamp()`, and brackets there. A length added to or
//! compared with a number, or a length times a length, is an error, as in CSS.
//!
//! What's outside the subset is an error that says what, never a guess: a `var()` left in, another
//! unit (`em`, `vw`, `pt`), another function, a `%` with nothing to be of, a `+` or `-` without
//! the spaces CSS asks round them, a comment inside the value. Two more are refused that CSS
//! allows: a division by a length (css-values-4's typed arithmetic makes `4px / 2px` the number 2)
//! and a division by zero (infinity there); and a result past what an `f64` holds is refused, where
//! a browser clamps it.
//!
//! ```
//! use ccss_theme::length::{Basis, Value, evaluate, length};
//!
//! let basis = Basis { root: 16.0, percent_of: None };
//! assert_eq!(length("calc(2rem + 2 * 8px)", basis), Ok(48.0));
//! assert_eq!(evaluate("calc(1 - 0.382)", basis), Ok(Value::Number(0.618)));
//! assert!(length("calc(1rem+8px)", basis).is_err());
//! ```

use std::fmt;

/// The longest value [`evaluate`] reads, in bytes.
pub const MAX_LEN: usize = 4096;

/// How deep functions and brackets may nest in a value: deeper is refused, before it could run
/// out of stack.
pub const MAX_DEPTH: usize = 32;

/// What a value is worked out against.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Basis {
    /// What `1rem` is, in pixels.
    pub root: f64,
    /// What `100%` is, in pixels, if a percentage means anything here.
    pub percent_of: Option<f64>,
}

/// A value worked out: a length (pixels) or a plain number.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value {
    Number(f64),
    Length(f64),
}

/// Why a value wasn't worked out, and where in it (a byte offset).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub at: usize,
}

/// What was wrong with a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// Longer than [`MAX_LEN`].
    TooLong,
    /// Functions and brackets nested deeper than [`MAX_DEPTH`].
    TooDeep,
    /// A `var()` still in it: put them in before working it out.
    Var,
    /// A unit outside the subset (`em`, `vw`, `pt`, …), as written.
    Unit(String),
    /// A function outside the subset (`round`, `env`, …), as written.
    Function(String),
    /// A percentage, where the caller gave nothing for it to be of.
    Percent,
    /// A length and a number added, subtracted or compared (`1px + 2`, `min(1px, 2)`).
    Mixed,
    /// A length times a length.
    LengthTimesLength,
    /// Divided by a length.
    DivideByLength,
    /// Divided by zero.
    DivideByZero,
    /// A `+` or `-` between two values without a space on each side, as CSS asks.
    Spaces,
    /// A number where a length is wanted (other than a plain `0`).
    NotALength,
    /// Too large to hold.
    NotFinite,
    /// Not a value of this kind at all (a stray character, a comment, a bracket unclosed, a
    /// function given the wrong count of arguments, an expression outside a function).
    Syntax,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match &self.kind {
            ErrorKind::TooLong => format!("longer than {MAX_LEN} bytes"),
            ErrorKind::TooDeep => format!("nested deeper than {MAX_DEPTH}"),
            ErrorKind::Var => "a var() left in".to_string(),
            ErrorKind::Unit(unit) => format!("the unit `{unit}`, which isn't px or rem"),
            ErrorKind::Function(name) => {
                format!("the function `{name}()`, which isn't calc, min, max or clamp")
            }
            ErrorKind::Percent => "a percentage, with nothing for it to be of".to_string(),
            ErrorKind::Mixed => "a length and a number together".to_string(),
            ErrorKind::LengthTimesLength => "a length times a length".to_string(),
            ErrorKind::DivideByLength => "divided by a length".to_string(),
            ErrorKind::DivideByZero => "divided by zero".to_string(),
            ErrorKind::Spaces => "a + or - without a space on each side".to_string(),
            ErrorKind::NotALength => "a number where a length is wanted".to_string(),
            ErrorKind::NotFinite => "too large".to_string(),
            ErrorKind::Syntax => "not a length".to_string(),
        };
        write!(f, "{what}, at byte {}", self.at)
    }
}

impl std::error::Error for Error {}

/// `text` worked out against `basis`: a length or a number.
pub fn evaluate(text: &str, basis: Basis) -> Result<Value, Error> {
    if text.len() > MAX_LEN {
        return Err(Error {
            kind: ErrorKind::TooLong,
            at: MAX_LEN,
        });
    }
    let mut reader = Reader {
        text,
        at: 0,
        depth: 0,
        basis,
    };
    reader.space();
    // Outside a function a value is one term: `1px + 2px` is no CSS value, `calc(1px + 2px)` is.
    let value = reader.term()?;
    reader.space();
    if reader.at != text.len() {
        return Err(reader.error(ErrorKind::Syntax));
    }
    Ok(value)
}

/// `text` worked out against `basis` as a length (pixels): a plain `0` is one, as in CSS, and any
/// other number isn't.
pub fn length(text: &str, basis: Basis) -> Result<f64, Error> {
    match evaluate(text, basis)? {
        Value::Length(px) => Ok(px),
        Value::Number(n) if n == 0.0 && is_plain_number(text.trim_matches(is_space)) => Ok(0.0),
        Value::Number(_) => Err(Error {
            kind: ErrorKind::NotALength,
            at: 0,
        }),
    }
}

/// CSS's whitespace: space, tab, and the three line breaks (no other Unicode space).
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C')
}

/// Whether `text` is a number as written, not worked out (`0`, `-0.0`; not `calc(0)`).
fn is_plain_number(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '+' | '-' | 'e' | 'E'))
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
    depth: usize,
    basis: Basis,
}

impl Reader<'_> {
    fn error(&self, kind: ErrorKind) -> Error {
        Error { kind, at: self.at }
    }

    fn rest(&self) -> &str {
        &self.text[self.at..]
    }

    /// Past any whitespace: whether there was some.
    fn space(&mut self) -> bool {
        let before = self.at;
        self.at = self.text.len() - self.rest().trim_start_matches(is_space).len();
        self.at > before
    }

    fn eat(&mut self, c: char) -> bool {
        if self.rest().starts_with(c) {
            self.at += c.len_utf8();
            true
        } else {
            false
        }
    }

    /// One deeper, or refused past `MAX_DEPTH`.
    fn deeper(&mut self) -> Result<(), Error> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            Err(self.error(ErrorKind::TooDeep))
        } else {
            Ok(())
        }
    }

    /// Terms added and subtracted: CSS asks a space before and after a `+` or `-` between them.
    fn sum(&mut self) -> Result<Value, Error> {
        self.space();
        let mut value = self.product()?;
        loop {
            let before = self.space();
            let sign = match self.rest().chars().next() {
                Some(c @ ('+' | '-')) => c,
                _ => return Ok(value),
            };
            let at = self.at;
            self.at += 1;
            let after = self.space();
            if !(before && after) {
                return Err(Error {
                    kind: ErrorKind::Spaces,
                    at,
                });
            }
            let next = self.product()?;
            value = match (value, next) {
                (Value::Number(a), Value::Number(b)) => {
                    Value::Number(if sign == '+' { a + b } else { a - b })
                }
                (Value::Length(a), Value::Length(b)) => {
                    Value::Length(if sign == '+' { a + b } else { a - b })
                }
                _ => {
                    return Err(Error {
                        kind: ErrorKind::Mixed,
                        at,
                    });
                }
            };
            finite(value).map_err(|kind| Error { kind, at })?;
        }
    }

    /// Terms multiplied and divided.
    fn product(&mut self) -> Result<Value, Error> {
        let mut value = self.term()?;
        loop {
            // The space before what isn't a `*` or `/` is the sum's to see.
            let before = self.at;
            self.space();
            let at = self.at;
            let times = if self.eat('*') {
                true
            } else if self.eat('/') {
                false
            } else {
                self.at = before;
                return Ok(value);
            };
            self.space();
            let next = self.term()?;
            value = if times {
                match (value, next) {
                    (Value::Number(a), Value::Number(b)) => Value::Number(a * b),
                    (Value::Length(a), Value::Number(b)) | (Value::Number(b), Value::Length(a)) => {
                        Value::Length(a * b)
                    }
                    (Value::Length(_), Value::Length(_)) => {
                        return Err(Error {
                            kind: ErrorKind::LengthTimesLength,
                            at,
                        });
                    }
                }
            } else {
                match next {
                    Value::Length(_) => {
                        return Err(Error {
                            kind: ErrorKind::DivideByLength,
                            at,
                        });
                    }
                    // Zero, or negative zero.
                    Value::Number(0.0) => {
                        return Err(Error {
                            kind: ErrorKind::DivideByZero,
                            at,
                        });
                    }
                    Value::Number(b) => match value {
                        Value::Number(a) => Value::Number(a / b),
                        Value::Length(a) => Value::Length(a / b),
                    },
                }
            };
            finite(value).map_err(|kind| Error { kind, at })?;
        }
    }

    /// A number, a dimension, a percentage, a bracketed sum (inside a function), or a function.
    fn term(&mut self) -> Result<Value, Error> {
        let start = self.at;
        let rest = self.rest();
        let first = rest
            .chars()
            .next()
            .ok_or_else(|| self.error(ErrorKind::Syntax))?;
        if first == '(' && self.depth > 0 {
            self.at += 1;
            self.deeper()?;
            let value = self.sum()?;
            self.space();
            if !self.eat(')') {
                return Err(self.error(ErrorKind::Syntax));
            }
            self.depth -= 1;
            return Ok(value);
        }
        if let Some(len) = number_len(rest) {
            let n: f64 = rest[..len]
                .parse()
                .map_err(|_| self.error(ErrorKind::Syntax))?;
            self.at += len;
            let unit_len = self
                .rest()
                .find(|c: char| !(c.is_ascii_alphabetic() || c == '%'))
                .unwrap_or(self.rest().len());
            let unit = self.rest()[..unit_len].to_ascii_lowercase();
            let value = match unit.as_str() {
                "" => Value::Number(n),
                "px" => Value::Length(n),
                "rem" => Value::Length(n * self.basis.root),
                "%" => match self.basis.percent_of {
                    Some(whole) => Value::Length(n / 100.0 * whole),
                    None => {
                        return Err(Error {
                            kind: ErrorKind::Percent,
                            at: start,
                        });
                    }
                },
                _ => {
                    return Err(Error {
                        kind: ErrorKind::Unit(self.rest()[..unit_len].to_string()),
                        at: self.at,
                    });
                }
            };
            self.at += unit_len;
            return finite(value).map_err(|kind| Error { kind, at: start });
        }
        let name_len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(rest.len());
        // A name has a letter: `-(` is no function's.
        let named = rest[..name_len].bytes().any(|b| b.is_ascii_alphabetic());
        if named && rest[name_len..].starts_with('(') {
            let name = rest[..name_len].to_ascii_lowercase();
            if name == "var" {
                return Err(Error {
                    kind: ErrorKind::Var,
                    at: start,
                });
            }
            if !matches!(name.as_str(), "calc" | "min" | "max" | "clamp") {
                return Err(Error {
                    kind: ErrorKind::Function(rest[..name_len].to_string()),
                    at: start,
                });
            }
            self.at += name_len + 1;
            self.deeper()?;
            let mut args = vec![self.sum()?];
            self.space();
            while name != "calc" && self.eat(',') {
                args.push(self.sum()?);
                self.space();
            }
            if !self.eat(')') {
                return Err(self.error(ErrorKind::Syntax));
            }
            self.depth -= 1;
            return apply(&name, &args).map_err(|kind| Error { kind, at: start });
        }
        Err(self.error(ErrorKind::Syntax))
    }
}

/// `calc`, `min`, `max` or `clamp` of `args`, each of one type.
fn apply(name: &str, args: &[Value]) -> Result<Value, ErrorKind> {
    let length = matches!(args.first(), Some(Value::Length(_)));
    let mut numbers = Vec::with_capacity(args.len());
    for arg in args {
        match (arg, length) {
            (Value::Length(v), true) | (Value::Number(v), false) => numbers.push(*v),
            _ => return Err(ErrorKind::Mixed),
        }
    }
    let n = match (name, numbers.as_slice()) {
        ("calc", [v]) => *v,
        ("min", [first, rest @ ..]) => rest.iter().fold(*first, |a, b| a.min(*b)),
        ("max", [first, rest @ ..]) => rest.iter().fold(*first, |a, b| a.max(*b)),
        // CSS's: the least wins over the most where they cross.
        ("clamp", [least, v, most]) => least.max(v.min(*most)),
        _ => return Err(ErrorKind::Syntax),
    };
    Ok(if length {
        Value::Length(n)
    } else {
        Value::Number(n)
    })
}

fn finite(value: Value) -> Result<Value, ErrorKind> {
    let (Value::Number(n) | Value::Length(n)) = value;
    if n.is_finite() {
        Ok(value)
    } else {
        Err(ErrorKind::NotFinite)
    }
}

/// How long the number at the start of `text` is, as CSS's tokenizer reads one: a sign, digits
/// with a point among or before them, and an exponent (`1e3`, but not `2em`'s `e`).
fn number_len(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut at = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let whole = digits(at);
    at += whole;
    let mut fraction = 0;
    if bytes.get(at) == Some(&b'.') {
        fraction = digits(at + 1);
        if fraction > 0 {
            at += 1 + fraction;
        }
    }
    if whole + fraction == 0 {
        return None;
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(at + 1), Some(b'+' | b'-')));
        let exponent = digits(at + 1 + sign);
        if exponent > 0 {
            at += 1 + sign + exponent;
        }
    }
    Some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: Basis = Basis {
        root: 16.0,
        percent_of: None,
    };
    const OF_200: Basis = Basis {
        root: 16.0,
        percent_of: Some(200.0),
    };

    fn kind(text: &str, basis: Basis) -> ErrorKind {
        evaluate(text, basis).unwrap_err().kind
    }

    #[test]
    fn works_out_what_a_browser_computes() {
        // Worked out by css-values-4's arithmetic, not measured in a browser: a root font size of
        // 16px, and 200px for a percentage to be of where there's one. (A browser's `width` would
        // drop the negatives and snap to 1/64px; a registered `<length>` custom property's
        // computed value is how to hold these to one.)
        let cases: &[(&str, Basis, f64)] = &[
            ("16px", ROOT, 16.0),
            ("0px", ROOT, 0.0),
            ("4rem", ROOT, 64.0),
            ("2.5rem", ROOT, 40.0),
            ("-8px", ROOT, -8.0),
            (".5rem", ROOT, 8.0),
            ("1e1px", ROOT, 10.0),
            ("1E1PX", ROOT, 10.0),
            ("calc(2rem + 2 * 8px)", ROOT, 48.0),
            ("calc(2rem + 2*8px)", ROOT, 48.0),
            ("calc( 32px - 2 * 0.5rem )", ROOT, 16.0),
            (
                "calc(3.2rem + 2 * 0.621rem)",
                ROOT,
                3.2 * 16.0 + 2.0 * 0.621 * 16.0,
            ),
            ("calc((24px + 2 * 4px) / 2)", ROOT, 16.0),
            ("calc(2 * (1rem - 4px))", ROOT, 24.0),
            ("calc(-1 * 8px)", ROOT, -8.0),
            ("calc(1px * -1)", ROOT, -1.0),
            ("calc(calc(8px) * 2)", ROOT, 16.0),
            ("min(24px, 2rem)", ROOT, 24.0),
            ("max(24px, 2rem, 30px)", ROOT, 32.0),
            ("min(8px)", ROOT, 8.0),
            ("clamp(24px, calc(1.5rem + 8px), 64px)", ROOT, 32.0),
            ("clamp(24px, 1px, 64px)", ROOT, 24.0),
            ("clamp(24px, 100px, 64px)", ROOT, 64.0),
            // The least wins where it's past the most.
            ("clamp(64px, 40px, 24px)", ROOT, 64.0),
            (
                "max(4px, calc(12px * (1 - 0.618)))",
                ROOT,
                12.0 * (1.0 - 0.618),
            ),
            ("50%", OF_200, 100.0),
            ("calc(50% - 2 * 8px)", OF_200, 84.0),
            ("min(25%, 64px)", OF_200, 50.0),
            ("CALC(1REM + 2PX)", ROOT, 18.0),
            ("  calc(1rem)  ", ROOT, 16.0),
        ];
        for &(text, basis, want) in cases {
            let got = length(text, basis).unwrap_or_else(|e| panic!("{text}: {e}"));
            assert!((got - want).abs() < 1e-9, "{text}: {got} for {want}");
        }
    }

    #[test]
    fn numbers_stay_numbers() {
        assert_eq!(evaluate("0.618", ROOT), Ok(Value::Number(0.618)));
        assert_eq!(
            evaluate("calc(1 - 0.382)", ROOT),
            Ok(Value::Number(1.0 - 0.382))
        );
        assert_eq!(evaluate("max(1, 2, 3)", ROOT), Ok(Value::Number(3.0)));
        assert_eq!(evaluate("calc(16px / 2)", ROOT), Ok(Value::Length(8.0)));
        // A plain 0 is a length, as CSS has it; a worked-out one, or another number, isn't.
        assert_eq!(length("0", ROOT), Ok(0.0));
        assert_eq!(
            length("calc(0)", ROOT).unwrap_err().kind,
            ErrorKind::NotALength
        );
        assert_eq!(length("16", ROOT).unwrap_err().kind, ErrorKind::NotALength);
    }

    #[test]
    fn says_what_is_outside_the_subset() {
        assert_eq!(kind("var(--unit)", ROOT), ErrorKind::Var);
        assert_eq!(kind("calc(var(--unit) * 2)", ROOT), ErrorKind::Var);
        assert_eq!(kind("2em", ROOT), ErrorKind::Unit("em".into()));
        assert_eq!(
            kind("calc(1rem + 10vw)", ROOT),
            ErrorKind::Unit("vw".into())
        );
        assert_eq!(kind("12pt", ROOT), ErrorKind::Unit("pt".into()));
        assert_eq!(
            kind("round(up, 13px, 4px)", ROOT),
            ErrorKind::Function("round".into())
        );
        assert_eq!(
            kind("env(safe-area-inset-top)", ROOT),
            ErrorKind::Function("env".into())
        );
        assert_eq!(kind("50%", ROOT), ErrorKind::Percent);
        assert_eq!(kind("calc(1px + 2)", ROOT), ErrorKind::Mixed);
        assert_eq!(kind("min(1px, 2)", ROOT), ErrorKind::Mixed);
        assert_eq!(kind("clamp(1, 2px, 3)", ROOT), ErrorKind::Mixed);
        assert_eq!(kind("calc(2px * 3px)", ROOT), ErrorKind::LengthTimesLength);
        assert_eq!(kind("calc(4px / 2px)", ROOT), ErrorKind::DivideByLength);
        assert_eq!(kind("calc(4px / 0)", ROOT), ErrorKind::DivideByZero);
        assert_eq!(kind("calc(4px / (1 - 1))", ROOT), ErrorKind::DivideByZero);
        assert_eq!(kind("calc(4px / -0)", ROOT), ErrorKind::DivideByZero);
        assert_eq!(kind("calc(4px / (0 * -1))", ROOT), ErrorKind::DivideByZero);
        assert_eq!(kind("calc(1rem+8px)", ROOT), ErrorKind::Spaces);
        assert_eq!(kind("calc(1rem +8px)", ROOT), ErrorKind::Spaces);
        assert_eq!(kind("calc(1rem- 8px)", ROOT), ErrorKind::Spaces);
        assert_eq!(kind("calc(1e308px * 10)", ROOT), ErrorKind::NotFinite);
        assert_eq!(kind("calc(1e308px + 1e308px)", ROOT), ErrorKind::NotFinite);
        assert_eq!(kind("calc(-1e308px - 1e308px)", ROOT), ErrorKind::NotFinite);
        let nan = "calc((1e308px + 1e308px) - (1e308px + 1e308px))";
        assert_eq!(kind(nan, ROOT), ErrorKind::NotFinite);
        assert_eq!(
            kind("min(calc(1e308 + 1e308), 1)", ROOT),
            ErrorKind::NotFinite
        );
        assert_eq!(kind(&"9".repeat(400), ROOT), ErrorKind::NotFinite);
    }

    #[test]
    fn what_the_errors_say() {
        // A bracket after a minus is no function: a syntax error, not an unknown function `-`.
        assert_eq!(kind("calc(-(1px))", ROOT), ErrorKind::Syntax);
        // Unicode's other spaces aren't CSS's whitespace.
        assert_eq!(kind("calc(1px\u{a0}+\u{a0}2px)", ROOT), ErrorKind::Syntax);
        assert_eq!(length("\t\n16px\x0C\r", ROOT), Ok(16.0));
        // A comment inside a value, which the parser keeps as written, isn't read here.
        assert_eq!(kind("calc(1px /* why */ + 1px)", ROOT), ErrorKind::Syntax);
    }

    #[test]
    fn what_does_not_read() {
        for text in [
            "",
            "px",
            "16 px",
            "1px + 2px",
            "(1px)",
            "calc()",
            "calc(1px",
            "calc(1px))",
            "calc(1px, 2px)",
            "clamp(1px, 2px)",
            "clamp(1px, 2px, 3px, 4px)",
            "min()",
            "calc(* 2px)",
            "calc(2px *)",
            "calc(- 2px)",
            "calc(1px /* a comment */ + 1px)",
            "calc(-(1px))",
            "calc(1px\u{a0}+\u{a0}2px)",
            "calc(1px\u{2003}+ 2px)",
            "\u{a0}16px",
            "calc (1px)",
            "16px;",
            "16px 8px",
            "--x",
            ".",
            "+.e1px",
            "1.px",
        ] {
            assert!(evaluate(text, OF_200).is_err(), "{text:?} read");
        }
    }

    #[test]
    fn deep_or_long_values_are_refused_not_followed() {
        let deep = format!(
            "{}1px{}",
            "calc(".repeat(MAX_DEPTH + 1),
            ")".repeat(MAX_DEPTH + 1)
        );
        assert_eq!(kind(&deep, ROOT), ErrorKind::TooDeep);
        let deep = format!(
            "calc({}1px{})",
            "(".repeat(MAX_DEPTH),
            ")".repeat(MAX_DEPTH)
        );
        assert_eq!(kind(&deep, ROOT), ErrorKind::TooDeep);
        let within = format!("{}1px{}", "calc(".repeat(MAX_DEPTH), ")".repeat(MAX_DEPTH));
        assert_eq!(length(&within, ROOT), Ok(1.0));
        let long = format!("calc({} + 1px)", "1px + ".repeat(MAX_LEN / 6));
        assert_eq!(kind(&long, ROOT), ErrorKind::TooLong);
        // Anything at all within the bounds, read without a panic: every byte, and every pair of
        // the characters a value is made of.
        for byte in 0..=255u8 {
            let _ = evaluate(&format!("calc(1px {} 2px)", byte as char), OF_200);
        }
        let alphabet = [
            "1", "p", "x", "(", ")", "+", "-", "*", "/", " ", ".", "e", "%", ",", "c",
        ];
        for a in alphabet {
            for b in alphabet {
                for c in alphabet {
                    let _ = evaluate(&format!("{a}{b}{c}"), OF_200);
                    let _ = evaluate(&format!("calc({a}{b}{c})"), OF_200);
                }
            }
        }
    }
}
