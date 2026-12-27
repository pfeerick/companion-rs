//! Reads and writes EdgeTX model files without losing anything.
//!
//! [`Document`] keeps a file as it was written. [`Model`] gives the parts we
//! understand a meaning, and changes only those. [`SdCard`] finds the files.

mod card;
mod document;
mod input;
pub mod label;
mod mix;
mod output;
mod part;

use std::{collections::BTreeMap, ops::Range};

pub use card::{Error, ModelFile, SdCard};
pub use document::{Document, quote};
pub use input::{
    Curve, INPUT_LIMIT, INPUT_NAME_LENGTH, InputChange, InputLine, MAX_INPUT_LINES, MAX_INPUTS,
    Side, Trim,
};
pub use mix::{Amount, MAX_CHANNELS, MAX_MIXES, MIX_LIMIT, Mix, MixChange, Multiplex, NAME_LENGTH};
pub use output::{Limit, MAX_CURVES, Output, OutputChange, parse_center};
pub use part::{Conflict, Part};

const MIXES: &str = "mixData";
/// The entries that follow the input lines in a file.
const AFTER_LINES: [&str; 4] = ["curves", "points", "logicalSw", "thrTraceSrc"];
const AFTER_MIXES: [&str; 6] = [
    "limitData",
    "expoData",
    "curves",
    "points",
    "logicalSw",
    "thrTraceSrc",
];

const STICKS: [&str; 4] = ["Rud", "Ele", "Thr", "Ail"];
const TRAINER_CHANNELS: u32 = 16;
const CONTROLS: [&str; 5] = ["P1", "P2", "P3", "SL1", "SL2"];
/// The TX16S's switches in its own order, and whether they have a middle position.
pub const SWITCHES: [(&str, bool); 8] = [
    ("SA", true),
    ("SB", true),
    ("SC", true),
    ("SD", true),
    ("SE", true),
    ("SF", false),
    ("SG", true),
    ("SH", false),
];

/// A list of mixes or input lines, sorted by channel or input.
struct Lines {
    list: &'static str,
    /// The setting with the channel or input, which counts from 0.
    number: &'static str,
    /// The entries that follow the list in a file, for adding a missing one.
    followers: &'static [&'static str],
}

const MIX_LINES: Lines = Lines {
    list: MIXES,
    number: "destCh",
    followers: &AFTER_MIXES,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    document: Document,
}

impl std::fmt::Display for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.document.fmt(f)
    }
}

impl Model {
    pub fn parse(text: &str) -> Self {
        Self {
            document: Document::parse(text),
        }
    }

    pub fn name(&self) -> String {
        self.document
            .find(None, "header")
            .and_then(|header| self.document.find(Some(header), "name"))
            .map_or_else(String::new, |at| self.document.value(at))
    }

    /// The EdgeTX version that wrote the file, as major and minor numbers.
    pub fn version(&self) -> Option<(u32, u32)> {
        let version = self.document.value(self.document.find(None, "semver")?);
        let mut numbers = version.split('.').map(|n| n.parse().ok());
        Some((numbers.next()??, numbers.next()??))
    }

    /// The lines of each item in a list at the top level.
    fn items(&self, list: &str) -> Vec<Range<usize>> {
        self.document
            .find(None, list)
            .map_or_else(Vec::new, |at| self.document.items(at))
    }

    pub fn mixes(&self) -> Vec<Mix> {
        let read = |item: &Range<usize>| {
            let value = |key| {
                self.document
                    .find_in_item(item, key)
                    .map_or_else(String::new, |at| self.document.value(at))
            };
            let token = |key| Some(value(key)).filter(|v| !v.is_empty());
            Mix {
                channel: value("destCh").parse::<u8>().unwrap_or(0).saturating_add(1),
                multiplex: Multiplex::from_token(&value("mltpx")),
                source: token("srcRaw").unwrap_or_else(|| "NONE".into()),
                weight: Amount::from_token(&value("weight")),
                offset: Amount::from_token(&value("offset")),
                switch: token("swtch").unwrap_or_else(|| "NONE".into()),
                name: value("name"),
            }
        };
        self.items(MIXES).iter().map(read).collect()
    }

    /// Changes one setting of the mix at `index`. Its other settings, known or
    /// not, stay as they are.
    pub fn change_mix(&mut self, index: usize, change: MixChange) {
        let items = self.items(MIXES);
        let Some(item) = items.get(index) else {
            return;
        };
        let (key, raw) = match change {
            MixChange::Multiplex(multiplex) => ("mltpx", multiplex.token().into()),
            MixChange::Source(source) => ("srcRaw", quote(&source)),
            MixChange::Weight(amount) => ("weight", amount.raw()),
            MixChange::Offset(amount) => ("offset", amount.raw()),
            MixChange::Switch(switch) => ("swtch", quote(&switch)),
            MixChange::Name(name) => ("name", quote(&name)),
        };
        self.document.set_in_item(item, key, &raw);
    }

    /// Adds a mix after the last one of its channel, or after `after` if that
    /// is on the same channel. Returns where it went.
    pub fn add_mix(&mut self, channel: u8, after: Option<usize>) -> usize {
        // The stick that usually drives the channel, as the firmware picks one.
        let source = STICKS
            .get(usize::from(channel) - 1)
            .copied()
            .unwrap_or("MAX");
        let entries = [
            ("destCh", (channel - 1).to_string()),
            ("srcRaw", quote(source)),
            ("carryTrim", "0".into()),
            ("mixWarn", "0".into()),
            ("mltpx", Multiplex::Add.token().into()),
            ("delayPrec", "0".into()),
            ("speedPrec", "0".into()),
            ("flightModes", "000000000".into()),
            ("weight", "100".into()),
            ("offset", "0".into()),
            ("delayUp", "0".into()),
            ("swtch", quote("NONE")),
            ("delayDown", "0".into()),
            ("speedUp", "0".into()),
            ("speedDown", "0".into()),
            ("name", quote("")),
        ];
        self.add_line(&MIX_LINES, channel, after, &entries)
    }

    /// Moves a mix to another channel, and so to its place in the list. Returns
    /// the new place.
    pub fn set_mix_channel(&mut self, index: usize, channel: u8) -> usize {
        self.set_line_number(&MIX_LINES, index, channel)
    }

    pub fn remove_mix(&mut self, index: usize) {
        self.remove_line(&MIX_LINES, index);
    }

    /// The channel or input of every line, from 1.
    fn line_numbers(&self, lines: &Lines) -> Vec<u8> {
        let read = |item: &Range<usize>| {
            let at = self.document.find_in_item(item, lines.number)?;
            self.document.value(at).parse::<u8>().ok()
        };
        let items = self.items(lines.list);
        items
            .iter()
            .map(|item| read(item).unwrap_or(0).saturating_add(1))
            .collect()
    }

    fn line_number(&self, lines: &Lines, index: usize) -> Option<u8> {
        self.line_numbers(lines).get(index).copied()
    }

    fn add_line(
        &mut self,
        lines: &Lines,
        number: u8,
        after: Option<usize>,
        entries: &[(&str, String)],
    ) -> usize {
        let numbers = self.line_numbers(lines);
        let index = match after {
            Some(after) if numbers.get(after) == Some(&number) => after + 1,
            _ => place(&numbers, number),
        };
        let list = self
            .document
            .find(None, lines.list)
            .unwrap_or_else(|| self.document.insert_top(lines.list, lines.followers));
        self.document.insert_item(list, index, entries);
        index
    }

    /// The firmware needs lines in the order of their numbers, so a new number
    /// changes a line's place too.
    fn set_line_number(&mut self, lines: &Lines, index: usize, number: u8) -> usize {
        let mut numbers = self.line_numbers(lines);
        let Some(list) = self.document.find(None, lines.list) else {
            return index;
        };
        if numbers.get(index).is_none_or(|&old| old == number) {
            return index;
        }
        numbers.remove(index);
        let to = place(&numbers, number);
        self.document.move_item(list, index, to);
        let item = &self.document.items(list)[to];
        self.document
            .set_in_item(item, lines.number, &(number - 1).to_string());
        to
    }

    fn remove_line(&mut self, lines: &Lines, index: usize) {
        if let Some(list) = self.document.find(None, lines.list) {
            self.document.remove_item(list, index);
            // The firmware leaves out empty lists.
            if self.document.items(list).is_empty() {
                self.document.remove_section(list);
            }
        }
    }

    fn numbered(&self, list: &str) -> Vec<(u32, usize)> {
        self.document
            .find(None, list)
            .map_or_else(Vec::new, |list| self.document.numbered(list))
    }

    /// Removes an entry from a numbered list, and the list too if it was the
    /// last one.
    fn remove_numbered(&mut self, list: &str, at: usize) {
        self.document.remove_section(at);
        if let Some(list) = self.document.find(None, list)
            && self.document.children(list).next().is_none()
        {
            self.document.remove_section(list);
        }
    }

    /// The model's inputs, numbered from 0, with their names.
    pub fn inputs(&self) -> Vec<(u32, String)> {
        let mut inputs: BTreeMap<u32, String> = BTreeMap::new();
        if let Some(list) = self.document.find(None, "expoData") {
            for item in self.document.items(list) {
                let number = self.document.find_in_item(&item, "chn");
                if let Some(number) = number.and_then(|at| self.document.value(at).parse().ok()) {
                    inputs.insert(number, String::new());
                }
            }
        }
        for (number, at) in self.numbered("inputNames") {
            if let Some(name) = self.document.find(Some(at), "val") {
                inputs.insert(number, self.document.value(name));
            }
        }
        inputs.into_iter().collect()
    }

    /// The sources to offer for a mix, as the file names them.
    pub fn sources(&self) -> Vec<String> {
        let inputs = self.inputs().into_iter().map(|(n, _)| format!("I{n}"));
        let on = |section, key, off: &str| {
            self.document
                .find(None, section)
                .and_then(|at| self.document.find(Some(at), key))
                .is_some_and(|at| self.document.value(at) != off)
        };
        // Without these settings, the sources would always be zero.
        let heli = on("swashR", "type", "TYPE_NONE").then_some(1..=3);
        let trainer = on("trainerData", "mode", "OFF").then_some(0..TRAINER_CHANNELS);
        let fixed = STICKS.iter().chain(&CONTROLS).map(|&s| s.to_owned());
        let trims = (1..=input::TRIMS).map(|n| format!("T{n}"));
        let switches = SWITCHES.iter().map(|&(name, _)| name.to_owned());
        let logical = self
            .numbered("logicalSw")
            .into_iter()
            .map(|(n, _)| format!("ls({})", n + 1));
        let channels = (0..MAX_CHANNELS).map(|n| format!("ch({n})"));
        let variables = (0..9).map(|n| format!("gv({n})"));
        inputs
            .chain(["MIN".into(), "MAX".into()])
            .chain(fixed)
            .chain(heli.into_iter().flatten().map(|n| format!("CYC{n}")))
            .chain(trims)
            .chain(switches)
            .chain(logical)
            .chain(trainer.into_iter().flatten().map(|n| format!("tr({n})")))
            .chain(channels)
            .chain(variables)
            .collect()
    }

    /// The sources to offer for an input: all but the inputs themselves.
    pub fn input_sources(&self) -> Vec<String> {
        let mut sources = self.sources();
        sources.drain(..self.inputs().len());
        sources
    }

    /// The names of the curves that have one, by number from 1.
    pub fn curve_names(&self) -> BTreeMap<i32, String> {
        let name = |(number, at): (u32, usize)| {
            let name = self.document.value(self.document.find(Some(at), "name")?);
            Some((number as i32 + 1, name)).filter(|(_, name)| !name.is_empty())
        };
        self.numbered("curves")
            .into_iter()
            .filter_map(name)
            .collect()
    }

    /// The switch positions to offer for a mix or an input, as the file names them.
    pub fn switches(&self) -> Vec<String> {
        let positions = SWITCHES.iter().flat_map(|&(name, middle)| {
            [Some(0), middle.then_some(1), Some(2)]
                .into_iter()
                .flatten()
                .map(move |position| format!("{name}{position}"))
        });
        let buttons = (0..6).map(|n| format!("6P1{n}"));
        let logical = self
            .numbered("logicalSw")
            .into_iter()
            .map(|(n, _)| format!("L{}", n + 1));
        let modes = (0..9).map(|n| format!("FM{n}"));
        let on: Vec<String> = positions
            .chain(buttons)
            .chain(logical)
            .chain(modes)
            .collect();
        let off = on.iter().map(|switch| format!("!{switch}"));
        ["NONE".to_owned()]
            .into_iter()
            .chain(on.clone())
            .chain(off)
            .collect()
    }
}

/// Where a line for `number` belongs among lines with these numbers.
fn place(numbers: &[u8], number: u8) -> usize {
    numbers
        .iter()
        .rposition(|&other| other <= number)
        .map_or(0, |last| last + 1)
}
