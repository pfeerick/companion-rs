//! Comparing and combining versions of a model, one part at a time.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

use crate::{
    AFTER_LINES, AFTER_MIXES, Amount, Document, MIXES, Model,
    input::{INPUT_NAMES, INPUTS},
    output::{AFTER_OUTPUTS, OUTPUTS},
};

/// A part of a model that can be edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Inputs,
    Mixes,
    Outputs,
}

impl Part {
    pub const ALL: [Self; 3] = [Self::Inputs, Self::Mixes, Self::Outputs];
}

/// A part changed in the file as well as in the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conflict;

type Values = BTreeMap<String, String>;

impl Model {
    /// What each item of a list means, however it is written.
    fn list_values(&self, list: &str) -> Vec<Values> {
        let items = self.items(list);
        items.iter().map(|item| self.values(item)).collect()
    }

    /// What the entries of a numbered list mean. Ones without any effect are
    /// left out, as the firmware does.
    fn numbered_values(&self, list: &str) -> BTreeMap<u32, Values> {
        self.numbered(list)
            .into_iter()
            .map(|(number, at)| (number, self.values(&self.inside(at))))
            .filter(|(_, values)| !values.is_empty())
            .collect()
    }

    /// The lines nested in an entry.
    fn inside(&self, at: usize) -> Range<usize> {
        at + 1..self.document.entry(at).end
    }

    fn values(&self, lines: &Range<usize>) -> Values {
        self.document
            .paths(lines)
            .into_iter()
            .filter_map(|(key, at)| {
                let value = meaning(&key, self.document.value(at))?;
                Some((key, value))
            })
            .collect()
    }

    /// Whether a part means the same in both.
    pub fn same_part(&self, other: &Self, part: Part) -> bool {
        match part {
            Part::Inputs => {
                self.list_values(INPUTS) == other.list_values(INPUTS)
                    && self.numbered_values(INPUT_NAMES) == other.numbered_values(INPUT_NAMES)
            }
            Part::Mixes => self.list_values(MIXES) == other.list_values(MIXES),
            Part::Outputs => self.numbered_values(OUTPUTS) == other.numbered_values(OUTPUTS),
        }
    }

    /// Whether everything that can be edited means the same in both.
    pub fn same_parts(&self, other: &Self) -> bool {
        Part::ALL.iter().all(|&part| self.same_part(other, part))
    }

    /// Puts the changes from `base` to `edited` into this model, which has been
    /// read from the file again, and keeps everything else. If a part changed
    /// here too, nothing happens, unless `overwrite` is set.
    pub fn merge(&mut self, base: &Self, edited: &Self, overwrite: bool) -> Result<(), Conflict> {
        let changed: Vec<Part> = Part::ALL
            .into_iter()
            .filter(|&part| !edited.same_part(base, part) && !edited.same_part(self, part))
            .collect();
        if !overwrite && changed.iter().any(|&part| !self.same_part(base, part)) {
            return Err(Conflict);
        }
        for part in changed {
            self.update_part(edited, part);
        }
        Ok(())
    }

    /// Changes this model to match `other`, a copy of it that the radio may
    /// have written again in its own way. Items that mean the same stay exactly
    /// as they are.
    pub fn update(&mut self, other: &Self) {
        for part in Part::ALL {
            self.update_part(other, part);
        }
    }

    fn update_part(&mut self, other: &Self, part: Part) {
        match part {
            Part::Inputs => {
                self.update_list(other, INPUTS, &AFTER_LINES);
                self.update_numbered(other, INPUT_NAMES, &[]);
            }
            Part::Mixes => self.update_list(other, MIXES, &AFTER_MIXES),
            Part::Outputs => self.update_numbered(other, OUTPUTS, &AFTER_OUTPUTS),
        }
    }

    fn update_list(&mut self, other: &Self, key: &str, followers: &[&str]) {
        let theirs = other.items(key);
        let ours = self.document.find(None, key);
        if theirs.is_empty() {
            if let Some(at) = ours {
                self.document.remove_section(at);
            }
            return;
        }
        let (old, new) = (self.list_values(key), other.list_values(key));
        let list = ours.unwrap_or_else(|| self.document.insert_top(key, followers));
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
                let to = gone.start + index;
                let ours = self.document.items(list)[to].clone();
                if !self.update_values(&ours, other, item) {
                    self.document
                        .copy_item(list, to, &other.document, item.clone());
                    self.document.remove_item(list, to + 1);
                }
            }
        }
    }

    fn update_numbered(&mut self, other: &Self, key: &str, followers: &[&str]) {
        let (old, new) = (self.numbered_values(key), other.numbered_values(key));
        let find = |model: &Self, number| {
            let entries = model.numbered(key).into_iter();
            entries.rev().find(|&(n, _)| n == number).map(|(_, at)| at)
        };
        let numbers: BTreeSet<u32> = old.keys().chain(new.keys()).copied().collect();
        for number in numbers {
            if old.get(&number) == new.get(&number) {
                continue;
            }
            let ours = find(self, number);
            let theirs = find(other, number).filter(|_| new.contains_key(&number));
            if let (Some(at), Some(from)) = (ours, theirs)
                && self.update_values(&self.inside(at), other, &other.inside(from))
            {
                continue;
            }
            if let Some(at) = ours {
                self.remove_numbered(key, at);
            }
            if let Some(from) = theirs {
                let list = self
                    .document
                    .find(None, key)
                    .unwrap_or_else(|| self.document.insert_top(key, followers));
                self.document
                    .copy_numbered(list, number, &other.document, from);
            }
        }
    }

    /// Changes the settings in the lines `ours` to mean the same as `theirs`.
    /// Does nothing and returns false if one of them lacks a setting that
    /// differs.
    fn update_values(&mut self, ours: &Range<usize>, other: &Self, theirs: &Range<usize>) -> bool {
        let lines = |model: &Self, lines: &Range<usize>| -> BTreeMap<String, usize> {
            model.document.paths(lines).into_iter().collect()
        };
        let (ours, theirs) = (lines(self, ours), lines(other, theirs));
        let value =
            |document: &Document, at: Option<&usize>, key: &str| meaning(key, document.value(*at?));
        let keys: BTreeSet<&String> = ours.keys().chain(theirs.keys()).collect();
        let changed: Option<Vec<(usize, usize)>> = keys
            .into_iter()
            .filter(|&key| {
                value(&self.document, ours.get(key), key)
                    != value(&other.document, theirs.get(key), key)
            })
            .map(|key| Some((*ours.get(key)?, *theirs.get(key)?)))
            .collect();
        let Some(changed) = changed else {
            return false;
        };
        for (at, from) in changed {
            self.document.set_value(at, other.document.raw(from));
        }
        true
    }
}

/// What a setting means, however it is written. `None` if it has no effect: the
/// firmware leaves out some of those, and one that is missing reads as zero.
fn meaning(key: &str, value: String) -> Option<String> {
    let value = match key {
        "weight" | "offset" | "curve.value" | "min" | "max" => Amount::from_token(&value).raw(),
        // Companion writes this for outputs, but the firmware doesn't read it.
        "failsafe" => return None,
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
