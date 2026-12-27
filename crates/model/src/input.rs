//! The inputs: lines that shape the sticks and other controls before they reach
//! the mixes. The first line of an input whose switch is on is the one in use.

use crate::{
    AFTER_LINES, Amount, Lines, MAX_CHANNELS, Model, STICKS,
    label::{self, NONE},
    quote,
};

pub(crate) const INPUTS: &str = "expoData";
pub(crate) const INPUT_NAMES: &str = "inputNames";
const AFTER_INPUT_NAMES: [&str; 4] = [
    "potsWarnEnabled",
    "potsWarnPosition",
    "screenData",
    "topbarData",
];
pub const MAX_INPUT_LINES: usize = 64;
pub const MAX_INPUTS: u8 = MAX_CHANNELS;
pub const INPUT_NAME_LENGTH: usize = 4;
/// How far an input's weight, offset and curve amount go.
pub const INPUT_LIMIT: i32 = 100;
pub(crate) const TRIMS: i32 = 6;

/// The curve that a line bends its source with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Curve {
    Diff(Amount),
    Expo(Amount),
    /// One of [`Curve::FUNCTIONS`], from 1. 0 is none.
    Function(i32),
    /// A curve's number from 1, negative if it is inverted. 0 is none.
    Custom(i32),
}

impl Curve {
    pub const FUNCTIONS: [&str; 6] = ["x>0", "x<0", "|x|", "f>0", "f<0", "|f|"];

    fn from_tokens(kind: &str, value: &str) -> Self {
        let number = || value.parse().unwrap_or(0);
        match kind {
            "1" => Self::Expo(Amount::from_token(value)),
            "2" => Self::Function(number()),
            "3" => Self::Custom(number()),
            _ => Self::Diff(Amount::from_token(value)),
        }
    }

    fn raw(&self) -> (&'static str, String) {
        match self {
            Self::Diff(amount) => ("0", amount.raw()),
            Self::Expo(amount) => ("1", amount.raw()),
            Self::Function(number) => ("2", number.to_string()),
            Self::Custom(number) => ("3", number.to_string()),
        }
    }

    /// How strongly it bends, for the kinds that have that.
    pub fn amount(&self) -> Option<&Amount> {
        match self {
            Self::Diff(amount) | Self::Expo(amount) => Some(amount),
            Self::Function(_) | Self::Custom(_) => None,
        }
    }
}

/// Which half of the source's travel a line is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Both,
    Positive,
    Negative,
}

impl Side {
    pub const ALL: [Self; 3] = [Self::Both, Self::Positive, Self::Negative];

    fn token(self) -> &'static str {
        match self {
            Self::Both => "3",
            Self::Positive => "2",
            Self::Negative => "1",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Both => "Both",
            Self::Positive => "x>0",
            Self::Negative => "x<0",
        }
    }
}

/// The trim that moves an input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trim {
    /// The trim of the stick that is the source. Other sources have none.
    Own,
    Off,
    /// Another trim, counted from 1.
    Other(i32),
}

impl Trim {
    fn from_token(token: &str) -> Self {
        match token.parse().unwrap_or(0) {
            0 => Self::Own,
            number if number < 0 => Self::Other(-number),
            _ => Self::Off,
        }
    }

    fn raw(self) -> String {
        match self {
            Self::Own => "0".into(),
            Self::Off => "1".into(),
            Self::Other(number) => (-number).to_string(),
        }
    }

    /// The trims to offer for a line with this source.
    pub fn choices(source: &str) -> Vec<Self> {
        let own = is_stick(source).then_some(Self::Own);
        own.into_iter()
            .chain([Self::Off])
            .chain((1..=TRIMS).map(Self::Other))
            .collect()
    }

    pub fn label(self, source: &str) -> String {
        match self {
            Self::Own if is_stick(source) => "On".into(),
            Self::Own | Self::Off => "Off".into(),
            Self::Other(number) => label::source(&format!("T{number}"), &[]),
        }
    }
}

fn is_stick(source: &str) -> bool {
    STICKS.contains(&source.trim_start_matches('!'))
}

/// One line of an input, with the settings that can be edited so far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputLine {
    /// Counted from 1.
    pub input: u8,
    pub source: String,
    pub weight: Amount,
    pub offset: Amount,
    pub switch: String,
    pub curve: Curve,
    pub side: Side,
    pub trim: Trim,
    pub name: String,
}

/// A change to one setting of an input line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputChange {
    Source(String),
    Weight(Amount),
    Offset(Amount),
    Switch(String),
    Curve(Curve),
    Side(Side),
    Trim(Trim),
    Name(String),
}

const LINES: Lines = Lines {
    list: INPUTS,
    number: "chn",
    followers: &AFTER_LINES,
};

impl Model {
    pub fn input_lines(&self) -> Vec<InputLine> {
        let read = |item: &std::ops::Range<usize>| {
            let value = |key| {
                self.document
                    .find_in_item(item, key)
                    .map_or_else(String::new, |at| self.document.value(at))
            };
            let curve = |key| {
                self.document
                    .find_in_item(item, "curve")
                    .and_then(|at| self.document.find(Some(at), key))
                    .map_or_else(String::new, |at| self.document.value(at))
            };
            let token = |key| Some(value(key)).filter(|v| !v.is_empty());
            let side = value("mode");
            InputLine {
                input: value("chn").parse::<u8>().unwrap_or(0).saturating_add(1),
                source: token("srcRaw").unwrap_or_else(|| NONE.into()),
                weight: Amount::from_token(&value("weight")),
                offset: Amount::from_token(&value("offset")),
                switch: token("swtch").unwrap_or_else(|| NONE.into()),
                curve: Curve::from_tokens(&curve("type"), &curve("value")),
                side: Side::ALL
                    .into_iter()
                    .find(|s| s.token() == side)
                    .unwrap_or(Side::Both),
                trim: Trim::from_token(&value("trimSource")),
                name: value("name"),
            }
        };
        self.items(INPUTS).iter().map(read).collect()
    }

    /// Changes one setting of the input line at `index`. Its other settings,
    /// known or not, stay as they are.
    pub fn change_input(&mut self, index: usize, change: InputChange) {
        let items = self.items(INPUTS);
        let Some(item) = items.get(index) else {
            return;
        };
        let (key, raw) = match change {
            InputChange::Curve(curve) => {
                let (kind, value) = curve.raw();
                self.document.set_nested(item, "curve", "type", kind);
                let item = &self.items(INPUTS)[index];
                self.document.set_nested(item, "curve", "value", &value);
                return;
            }
            InputChange::Source(source) => ("srcRaw", quote(&source)),
            InputChange::Weight(amount) => ("weight", amount.raw()),
            InputChange::Offset(amount) => ("offset", amount.raw()),
            InputChange::Switch(switch) => ("swtch", quote(&switch)),
            InputChange::Side(side) => ("mode", side.token().into()),
            InputChange::Trim(trim) => ("trimSource", trim.raw()),
            InputChange::Name(name) => ("name", quote(&name)),
        };
        self.document.set_in_item(item, key, &raw);
    }

    /// Adds a line after the last one of its input, or after `after` if that is
    /// of the same input. Returns where it went.
    pub fn add_input(&mut self, input: u8, after: Option<usize>) -> usize {
        let source = STICKS.get(usize::from(input) - 1).copied().unwrap_or("MAX");
        let entries = [
            ("mode", Side::Both.token().into()),
            ("scale", "0".into()),
            ("flightModes", "000000000".into()),
            ("srcRaw", quote(source)),
            ("weight", "100".into()),
            ("trimSource", Trim::Own.raw()),
            ("offset", "0".into()),
            ("swtch", quote(NONE)),
            ("chn", (input - 1).to_string()),
            ("name", quote("")),
        ];
        let index = self.add_line(&LINES, input, after, &entries);
        self.change_input(index, InputChange::Curve(Curve::Expo(Amount::Percent(0))));
        index
    }

    /// Moves a line to another input, and so to its place in the list. Returns
    /// the new place. If it was the input's only line, the name goes with it.
    pub fn set_input_number(&mut self, index: usize, input: u8) -> usize {
        let Some(from) = self.line_number(&LINES, index) else {
            return index;
        };
        let to = self.set_line_number(&LINES, index, input);
        if let Some(name) = self.drop_unused_name(from)
            && self.input_name(input).is_empty()
        {
            self.set_input_name(input, &name);
        }
        to
    }

    pub fn remove_input(&mut self, index: usize) {
        if let Some(input) = self.line_number(&LINES, index) {
            self.remove_line(&LINES, index);
            self.drop_unused_name(input);
        }
    }

    /// Removes and returns the name of an input without lines, as the radio
    /// does.
    fn drop_unused_name(&mut self, input: u8) -> Option<String> {
        if self.input_lines().iter().any(|line| line.input == input) {
            return None;
        }
        let name = self.input_name(input);
        self.set_input_name(input, "");
        Some(name)
    }

    pub fn input_name(&self, input: u8) -> String {
        let inputs = self.inputs();
        let number = u32::from(input) - 1;
        let name = inputs.into_iter().find(|(n, _)| *n == number);
        name.map(|(_, name)| name).unwrap_or_default()
    }

    /// Names an input, which all its lines share.
    pub fn set_input_name(&mut self, input: u8, name: &str) {
        let number = u32::from(input) - 1;
        let list = self.document.find(None, INPUT_NAMES);
        let entry = list.and_then(|list| {
            let entries = self.document.numbered(list);
            entries.into_iter().rfind(|&(n, _)| n == number)
        });
        match (entry, name.is_empty()) {
            (None, true) => {}
            (Some((_, at)), false) => self.document.set_in_entry(at, "val", &quote(name)),
            (None, false) => {
                let list = list
                    .unwrap_or_else(|| self.document.insert_top(INPUT_NAMES, &AFTER_INPUT_NAMES));
                let entries = [("val", quote(name))];
                self.document.insert_numbered(list, number, &entries);
            }
            (Some((_, at)), true) => self.remove_numbered(INPUT_NAMES, at),
        }
    }
}
