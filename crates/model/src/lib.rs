//! Reads and writes EdgeTX model files without losing anything.
//!
//! [`Document`] keeps a file as it was written. [`Model`] gives the parts we
//! understand a meaning, and changes only those. [`SdCard`] finds the files.

mod card;
mod document;
pub mod label;
mod mix;

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

pub use card::{Error, ModelFile, SdCard};
pub use document::{Document, quote};
pub use mix::{Amount, MAX_CHANNELS, MAX_MIXES, Mix, MixChange, Multiplex, NAME_LENGTH};

const MIXES: &str = "mixData";
/// The entries that follow the mixes in a file, for adding a missing list.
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

/// The mixes changed in the file as well as in the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conflict;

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

    fn mix_items(&self) -> Vec<Range<usize>> {
        self.document
            .find(None, MIXES)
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
        self.mix_items().iter().map(read).collect()
    }

    /// Changes one setting of the mix at `index`. Its other settings, known or
    /// not, stay as they are.
    pub fn change_mix(&mut self, index: usize, change: MixChange) {
        let items = self.mix_items();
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
        let mixes = self.mixes();
        let index = match after {
            Some(after) if mixes.get(after).is_some_and(|m| m.channel == channel) => after + 1,
            _ => place(&mixes, channel),
        };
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
        let list = self
            .document
            .find(None, MIXES)
            .unwrap_or_else(|| self.document.insert_top(MIXES, &AFTER_MIXES));
        self.document.insert_item(list, index, &entries);
        index
    }

    /// Moves a mix to another channel. The firmware needs mixes in channel
    /// order, so this changes its place too. Returns the new one.
    pub fn set_mix_channel(&mut self, index: usize, channel: u8) -> usize {
        let mut mixes = self.mixes();
        let Some(list) = self.document.find(None, MIXES) else {
            return index;
        };
        if index >= mixes.len() || mixes[index].channel == channel {
            return index;
        }
        mixes.remove(index);
        let to = place(&mixes, channel);
        self.document.move_item(list, index, to);
        let item = &self.document.items(list)[to];
        self.document
            .set_in_item(item, "destCh", &(channel - 1).to_string());
        to
    }

    pub fn remove_mix(&mut self, index: usize) {
        if let Some(list) = self.document.find(None, MIXES) {
            self.document.remove_item(list, index);
            // The firmware leaves out empty lists.
            if self.document.items(list).is_empty() {
                self.document.remove_section(list);
            }
        }
    }

    /// What the mixes mean, however they are written.
    fn mix_values(&self) -> Vec<BTreeMap<String, String>> {
        self.mix_items()
            .iter()
            .map(|item| {
                let values = self.document.flatten(item);
                values
                    .into_iter()
                    .filter_map(|(key, value)| Some((key.clone(), meaning(&key, value)?)))
                    .collect()
            })
            .collect()
    }

    pub fn same_mixes(&self, other: &Self) -> bool {
        self.mix_values() == other.mix_values()
    }

    /// Puts the mixes of `edited` into this model, which has been read from the
    /// file again, and keeps everything else. `base` is the model that `edited`
    /// started from; if the file's mixes are no longer the same, nothing
    /// changes.
    pub fn merge_mixes(&mut self, base: &Self, edited: &Self) -> Result<(), Conflict> {
        if !self.same_mixes(base) {
            return Err(Conflict);
        }
        self.take_mixes(edited);
        Ok(())
    }

    /// Replaces this model's mixes with those of `other`.
    pub fn take_mixes(&mut self, other: &Self) {
        let ours = self.document.find(None, MIXES);
        let theirs = other
            .document
            .find(None, MIXES)
            .map(|at| other.document.section(at));
        match (ours, theirs) {
            (Some(at), Some(text)) => self.document.replace_section(at, &text),
            (Some(at), None) => self.document.remove_section(at),
            (None, Some(text)) => {
                let at = self.document.insert_top(MIXES, &AFTER_MIXES);
                self.document.replace_section(at, &text);
            }
            (None, None) => {}
        }
    }

    /// Changes this model's mixes to match those of `other`, a copy of this
    /// model that the radio may have written again in its own way. Mixes that
    /// mean the same stay exactly as they are.
    pub fn update_mixes(&mut self, other: &Self) {
        let theirs = other.mix_items();
        let (Some(list), false) = (self.document.find(None, MIXES), theirs.is_empty()) else {
            return self.take_mixes(other);
        };
        let (old, new) = (self.mix_values(), other.mix_values());
        // From the end, so that places further up stay the same.
        for (gone, came) in changes(&old, &new).into_iter().rev() {
            let kept = gone.len().min(came.len());
            for index in (gone.start + kept..gone.end).rev() {
                self.document.remove_item(list, index);
            }
            for index in (came.start + kept..came.end).rev() {
                let item = theirs[index].clone();
                self.document
                    .copy_item(list, gone.start + kept, &other.document, item);
            }
            for index in 0..kept {
                let item = &theirs[came.start + index];
                self.update_mix(gone.start + index, other, item, list);
            }
        }
    }

    /// Makes one mix mean the same as `item` of `other`.
    fn update_mix(&mut self, index: usize, other: &Self, item: &Range<usize>, list: usize) {
        let lines = |document: &Document, item: &Range<usize>| -> BTreeMap<String, usize> {
            document.paths(item).into_iter().collect()
        };
        let ours = lines(&self.document, &self.document.items(list)[index]);
        let theirs = lines(&other.document, item);
        let differs = |key: &&String| {
            let value = |document: &Document, lines: &BTreeMap<String, usize>| {
                let at = *lines.get(*key)?;
                meaning(key, document.value(at))
            };
            value(&self.document, &ours) != value(&other.document, &theirs)
        };
        let keys: BTreeSet<&String> = ours.keys().chain(theirs.keys()).collect();
        let changed: Option<Vec<(usize, usize)>> = keys
            .into_iter()
            .filter(differs)
            .map(|key| Some((*ours.get(key)?, *theirs.get(key)?)))
            .collect();
        match changed {
            Some(changed) => {
                for (at, from) in changed {
                    self.document.set_value(at, other.document.raw(from));
                }
            }
            // One of them lacks a setting.
            None => {
                self.document
                    .copy_item(list, index, &other.document, item.clone());
                self.document.remove_item(list, index + 1);
            }
        }
    }

    fn numbered(&self, list: &str) -> Vec<(u32, usize)> {
        let Some(list) = self.document.find(None, list) else {
            return Vec::new();
        };
        self.document
            .children(list)
            .filter_map(|(at, key)| Some((key.parse().ok()?, at)))
            .collect()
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
        let trims = (1..=6).map(|n| format!("T{n}"));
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

    /// The switch positions to offer for a mix, as the file names them.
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

/// What a mix's setting means, however it is written. `None` if it has no
/// effect: the firmware leaves out some of those, and one that is missing reads
/// as zero.
fn meaning(key: &str, value: String) -> Option<String> {
    let value = match key {
        "weight" | "offset" | "curve.value" => Amount::from_token(&value).raw(),
        _ => value,
    };
    let default = matches!(value.as_str(), "" | "0" | "NONE" | "ADD" | "000000000");
    (!default).then_some(value)
}

/// The parts that differ between two lists, as ranges in each.
fn changes<T: PartialEq>(old: &[T], new: &[T]) -> Vec<(Range<usize>, Range<usize>)> {
    // How many entries the rest of the lists have in common, in order.
    let mut common = vec![vec![0; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            common[i][j] = if old[i] == new[j] {
                common[i + 1][j + 1] + 1
            } else {
                common[i + 1][j].max(common[i][j + 1])
            };
        }
    }
    let mut changes = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < old.len() || j < new.len() {
        let start = (i, j);
        while i < old.len() || j < new.len() {
            if i < old.len() && j < new.len() && old[i] == new[j] {
                break;
            }
            if j == new.len() || (i < old.len() && common[i + 1][j] >= common[i][j + 1]) {
                i += 1;
            } else {
                j += 1;
            }
        }
        if start != (i, j) {
            changes.push((start.0..i, start.1..j));
        }
        i += 1;
        j += 1;
    }
    changes
}

/// Where a mix for `channel` belongs.
fn place(mixes: &[Mix], channel: u8) -> usize {
    mixes
        .iter()
        .rposition(|mix| mix.channel <= channel)
        .map_or(0, |last| last + 1)
}
