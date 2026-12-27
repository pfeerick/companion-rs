//! The outputs: what each channel does on its way to the receiver.

use std::ops::RangeInclusive;

use crate::{
    MAX_CHANNELS, Model,
    mix::{GLOBAL_VARIABLES, modern_variable, source_text},
    quote,
};

pub(crate) const OUTPUTS: &str = "limitData";
pub(crate) const AFTER_OUTPUTS: [&str; 5] =
    ["expoData", "curves", "points", "logicalSw", "thrTraceSrc"];
pub const MAX_CURVES: i32 = 32;
/// The usual end points, in tenths of a percent. Files count from these.
const FULL: i32 = 1000;
const EXTENDED: i32 = 1500;
/// A centred servo's pulse in microseconds, and how far it can be moved.
const CENTER: i32 = 1500;
const CENTER_RANGE: i32 = 500;

/// An end point or subtrim: a percentage, or a source to take it from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Limit {
    /// In tenths of a percent.
    Tenths(i32),
    /// A source as the file names it, such as `gv(0)` or `!gv(0)`.
    Source(String),
}

impl Limit {
    fn from_token(token: &str, zero: i32) -> Self {
        match token.parse::<i32>() {
            Ok(number) => Self::Tenths(number.saturating_add(zero)),
            Err(_) if token.is_empty() => Self::Tenths(zero),
            Err(_) => Self::Source(modern_variable(token).unwrap_or_else(|| token.into())),
        }
    }

    fn raw(&self, zero: i32) -> String {
        match self {
            Self::Tenths(number) => (number - zero).to_string(),
            Self::Source(source) => quote(source),
        }
    }

    /// Reads what someone typed: a percentage, or `GV1` to `GV9`. `range` is in
    /// tenths of a percent.
    pub fn parse(text: &str, range: RangeInclusive<i32>) -> Result<Self, String> {
        let text = text.trim();
        let number = text.trim_end_matches('%').trim_end();
        if let Ok(number) = number.parse::<f64>() {
            let tenths = number * 10.;
            let whole = tenths.round();
            if (tenths - whole).abs() < 1e-6 && range.contains(&(whole as i32)) {
                return Ok(Self::Tenths(whole as i32));
            }
        }
        modern_variable(&text.to_ascii_uppercase())
            .map(Self::Source)
            .ok_or_else(|| {
                format!(
                    "Enter {} to {} with at most one decimal, or GV1 to GV{GLOBAL_VARIABLES}",
                    range.start() / 10,
                    range.end() / 10
                )
            })
    }

    /// What to show in an editor.
    pub fn text(&self) -> String {
        match self {
            Self::Tenths(number) => format!("{:.1}", f64::from(*number) / 10.),
            Self::Source(source) => source_text(source),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    pub name: String,
    pub subtrim: Limit,
    pub min: Limit,
    pub max: Limit,
    pub inverted: bool,
    /// A curve's number from 1, negative if it is inverted, or 0 for none.
    pub curve: i32,
    /// In microseconds.
    pub center: i32,
    /// Whether subtrim moves the end points too.
    pub symmetrical: bool,
}

/// A change to one setting of an output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputChange {
    Name(String),
    Subtrim(Limit),
    Min(Limit),
    Max(Limit),
    Inverted(bool),
    Curve(i32),
    Center(i32),
    Symmetrical(bool),
}

/// Reads a typed pulse width in microseconds.
pub fn parse_center(text: &str) -> Result<i32, String> {
    let range = CENTER - CENTER_RANGE..=CENTER + CENTER_RANGE;
    let number = text.trim().trim_end_matches("µs").trim_end();
    number
        .parse()
        .ok()
        .filter(|number| range.contains(number))
        .ok_or_else(|| format!("Enter {} to {}", range.start(), range.end()))
}

impl Model {
    /// Every channel's output, also those that the file leaves out because
    /// they have the usual settings.
    pub fn outputs(&self) -> Vec<Output> {
        let entries = self.numbered(OUTPUTS);
        let read = |channel: u32| {
            let at = entries.iter().rfind(|(number, _)| *number == channel);
            let value = |key| {
                at.and_then(|&(_, at)| self.document.find(Some(at), key))
                    .map_or_else(String::new, |at| self.document.value(at))
            };
            let number = |key| value(key).parse::<i32>().unwrap_or(0);
            Output {
                name: value("name"),
                subtrim: Limit::from_token(&value("offset"), 0),
                min: Limit::from_token(&value("min"), -FULL),
                max: Limit::from_token(&value("max"), FULL),
                inverted: number("revert") != 0,
                curve: number("curve"),
                center: number("ppmCenter").saturating_add(CENTER),
                symmetrical: number("symetrical") != 0,
            }
        };
        (0..u32::from(MAX_CHANNELS)).map(read).collect()
    }

    /// How far the end points may go, in tenths of a percent.
    pub fn output_limit(&self) -> i32 {
        let extended = self
            .document
            .find(None, "extendedLimits")
            .is_some_and(|at| self.document.value(at) == "1");
        if extended { EXTENDED } else { FULL }
    }

    /// Changes one setting of a channel's output. Channels count from 1.
    pub fn change_output(&mut self, channel: u8, change: OutputChange) {
        let flag = |on: bool| u8::from(on).to_string();
        let (key, raw) = match change {
            OutputChange::Name(name) => ("name", quote(&name)),
            OutputChange::Subtrim(limit) => ("offset", limit.raw(0)),
            OutputChange::Min(limit) => ("min", limit.raw(-FULL)),
            OutputChange::Max(limit) => ("max", limit.raw(FULL)),
            OutputChange::Inverted(on) => ("revert", flag(on)),
            OutputChange::Curve(curve) => ("curve", curve.to_string()),
            OutputChange::Center(center) => ("ppmCenter", (center - CENTER).to_string()),
            OutputChange::Symmetrical(on) => ("symetrical", flag(on)),
        };
        let number = u32::from(channel) - 1;
        let list = self
            .document
            .find(None, OUTPUTS)
            .unwrap_or_else(|| self.document.insert_top(OUTPUTS, &AFTER_OUTPUTS));
        let find = |model: &Self| {
            let entries = model.document.numbered(list);
            entries.into_iter().rfind(|&(n, _)| n == number)
        };
        if find(self).is_none() {
            let zeros = [
                "min",
                "max",
                "ppmCenter",
                "offset",
                "symetrical",
                "revert",
                "curve",
            ];
            let mut entries: Vec<_> = zeros.map(|key| (key, "0".to_owned())).into();
            entries.push(("name", quote("")));
            self.document.insert_numbered(list, number, &entries);
        }
        if let Some((_, at)) = find(self) {
            self.document.set_in_entry(at, key, &raw);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_limits() {
        for (text, limit) in [
            ("-105.5%", Limit::Tenths(-1055)),
            (" 0 ", Limit::Tenths(0)),
            ("gv2", Limit::Source("gv(1)".into())),
        ] {
            let parsed = Limit::parse(text, -1500..=0).unwrap();
            assert_eq!(parsed, limit);
            assert_eq!(Limit::parse(&parsed.text(), -1500..=0), Ok(limit));
        }
        for text in ["", "1", "-150.1", "-1.25", "nan", "inf", "x", "-1e30"] {
            assert!(Limit::parse(text, -1500..=0).is_err(), "{text}");
        }
        assert_eq!(parse_center("1520 µs"), Ok(1520));
        assert!(parse_center("999").is_err());
    }
}
