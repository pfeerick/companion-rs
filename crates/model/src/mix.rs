//! One line of the mixer.

use crate::label;

pub const MAX_MIXES: usize = 64;
pub const MAX_CHANNELS: u8 = 32;
pub const NAME_LENGTH: usize = 6;
/// How far a mix's weight and offset go.
pub const MIX_LIMIT: i32 = 500;
pub(crate) const GLOBAL_VARIABLES: u32 = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Multiplex {
    Add,
    Multiply,
    Replace,
}

impl Multiplex {
    pub const ALL: [Self; 3] = [Self::Add, Self::Multiply, Self::Replace];

    pub(crate) fn token(self) -> &'static str {
        match self {
            Self::Add => "ADD",
            Self::Multiply => "MUL",
            Self::Replace => "REPL",
        }
    }

    /// Like the firmware, takes anything unknown as Add.
    pub(crate) fn from_token(token: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|m| m.token() == token)
            .unwrap_or(Self::Add)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Add => "Add",
            Self::Multiply => "Multiply",
            Self::Replace => "Replace",
        }
    }
}

/// A weight or offset: a percentage, or a source to take it from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Amount {
    Percent(i32),
    /// A source as the file names it, such as `gv(0)` or `!gv(0)`.
    Source(String),
}

impl Amount {
    pub(crate) fn from_token(token: &str) -> Self {
        match token.parse() {
            Ok(number) => Self::Percent(number),
            Err(_) if token.is_empty() => Self::Percent(0),
            Err(_) => Self::Source(modern_variable(token).unwrap_or_else(|| token.into())),
        }
    }

    pub(crate) fn raw(&self) -> String {
        match self {
            Self::Percent(number) => number.to_string(),
            Self::Source(source) => crate::quote(source),
        }
    }

    /// Reads what someone typed: a percentage up to `limit` either way, or
    /// `GV1` to `GV9`.
    pub fn parse(text: &str, limit: i32) -> Result<Self, String> {
        let text = text.trim();
        let number = text.trim_end_matches('%').trim_end();
        if let Ok(number) = number.parse::<i32>()
            && number.abs() <= limit
        {
            return Ok(Self::Percent(number));
        }
        modern_variable(&text.to_ascii_uppercase())
            .map(Self::Source)
            .ok_or_else(|| format!("Enter -{limit} to {limit}, or GV1 to GV{GLOBAL_VARIABLES}"))
    }

    /// What to show in an editor. [`Amount::parse`] reads it back, except for
    /// sources other than global variables.
    pub fn text(&self) -> String {
        match self {
            Self::Percent(number) => number.to_string(),
            Self::Source(source) => source_text(source),
        }
    }
}

/// A source as [`modern_variable`] reads it, if it is a global variable.
pub(crate) fn source_text(source: &str) -> String {
    match source.strip_prefix('!') {
        Some(source) => format!("-{}", label::source(source, &[])),
        None => label::source(source, &[]),
    }
}

/// `GV3` and `-GV3`, which older files use, as `gv(2)` and `!gv(2)`.
pub(crate) fn modern_variable(text: &str) -> Option<String> {
    let (sign, name) = match text.strip_prefix('-') {
        Some(name) => ("!", name),
        None => ("", text),
    };
    let number: u32 = name.strip_prefix("GV")?.parse().ok()?;
    (1..=GLOBAL_VARIABLES)
        .contains(&number)
        .then(|| format!("{sign}gv({})", number - 1))
}

/// A mixer line, with the settings that can be edited so far. Sources and
/// switches keep the file's own names; [`crate::Model`] has their labels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mix {
    /// Counted from 1.
    pub channel: u8,
    pub multiplex: Multiplex,
    pub source: String,
    pub weight: Amount,
    pub offset: Amount,
    pub switch: String,
    pub name: String,
}

/// A change to one setting of a mix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MixChange {
    Multiplex(Multiplex),
    Source(String),
    Weight(Amount),
    Offset(Amount),
    Switch(String),
    Name(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_amounts() {
        for (text, amount) in [
            ("55", Amount::Percent(55)),
            (" -500% ", Amount::Percent(-500)),
            ("gv1", Amount::Source("gv(0)".into())),
            ("-GV9", Amount::Source("!gv(8)".into())),
        ] {
            let parsed = Amount::parse(text, MIX_LIMIT).unwrap();
            assert_eq!(parsed, amount);
            assert_eq!(Amount::parse(&parsed.text(), MIX_LIMIT), Ok(amount));
        }
        assert!(Amount::parse("101", 100).is_err());
        for text in ["501", "-501", "", "ten", "1.5", "GV0", "GV10", "GV", "--5"] {
            assert!(Amount::parse(text, MIX_LIMIT).is_err(), "{text:?}");
        }
    }

    #[test]
    fn old_and_new_variable_names_are_the_same() {
        assert_eq!(Amount::from_token("-GV3"), Amount::from_token("!gv(2)"));
        assert_eq!(Amount::from_token("GV5"), Amount::from_token("gv(4)"));
        assert_eq!(Amount::from_token("!ch(9)").text(), "-CH10");
    }
}
