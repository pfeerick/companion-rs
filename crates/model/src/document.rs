//! The YAML that EdgeTX radios and Companion write, kept line by line.
//!
//! The firmware reads a small part of YAML: one `key: value` a line, nested by
//! indentation, and lists marked with dashes. A [`Document`] keeps every line as
//! it was read and edits only what it is told to. So settings that this crate
//! knows nothing about, from newer firmware for example, survive a save.

use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Line {
    /// The whole line, with its line ending.
    text: String,
    /// Where the dash is, or else the key.
    start: usize,
    /// The dash of a list item.
    dash: bool,
    /// Where the key is. After a lone dash, `None`.
    key: Option<Range<usize>>,
    /// The text after the colon, without the spaces around it.
    value: Range<usize>,
}

impl Line {
    fn parse(text: &str) -> Self {
        let content = text.trim_end_matches(['\r', '\n']);
        let bytes = content.as_bytes();
        let spaces = |from: usize| from + bytes[from..].iter().take_while(|&&b| b == b' ').count();
        let start = spaces(0);
        // "-5" is not a list item, but only values can be negative.
        let dash =
            bytes.get(start) == Some(&b'-') && matches!(bytes.get(start + 1), None | Some(b' '));
        let key_start = if dash { spaces(start + 1) } else { start };

        let mut quoted = false;
        let colon = bytes[key_start..].iter().position(|&b| {
            quoted ^= b == b'"';
            b == b':' && !quoted
        });
        let key_end = colon.map_or(content.len(), |at| key_start + at);
        let value_start = colon.map_or(content.len(), |_| spaces(key_end + 1));
        let value_end = value_start.max(content.trim_end().len());
        Self {
            text: text.into(),
            start,
            dash,
            key: (key_start < content.len()).then_some(key_start..key_end),
            value: value_start..value_end,
        }
    }

    fn is_blank(&self) -> bool {
        self.key.is_none() && !self.dash
    }

    fn key(&self) -> Option<&str> {
        let key = &self.text[self.key.clone()?];
        Some(key.trim_end().trim_matches('"'))
    }

    fn key_column(&self) -> Option<usize> {
        self.key.as_ref().map(|key| key.start)
    }

    fn ending(&self) -> &str {
        &self.text[self.text.trim_end_matches(['\r', '\n']).len()..]
    }
}

/// How a list is laid out, so that new items look like their neighbours.
#[derive(Clone, Copy)]
struct ListStyle {
    dash: usize,
    key: usize,
    dash_alone: bool,
}

impl ListStyle {
    /// How the firmware lays out a list whose own key is at `column`.
    fn firmware(column: usize) -> Self {
        Self {
            dash: column + 1,
            key: column + 3,
            dash_alone: true,
        }
    }

    /// How much further in the entries inside an item's entry are.
    fn step(self) -> usize {
        if self.dash_alone { 3 } else { 2 }
    }
}

/// A file made of `key: value` lines. Line numbers identify its entries, and
/// change when items are inserted or removed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Document {
    lines: Vec<Line>,
}

impl std::fmt::Display for Document {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.lines
            .iter()
            .try_for_each(|line| f.write_str(&line.text))
    }
}

impl Document {
    pub fn parse(text: &str) -> Self {
        Self {
            lines: text.split_inclusive('\n').map(Line::parse).collect(),
        }
    }

    /// The lines nested under `parent`, or the whole document.
    fn block(&self, parent: Option<usize>) -> Range<usize> {
        let Some(parent) = parent else {
            return 0..self.lines.len();
        };
        let column = self.lines[parent].key_column().unwrap_or(0);
        let inside = |line: &Line| {
            // A list may start in the same column as the key it belongs to.
            line.is_blank() || line.start > column || (line.dash && line.start == column)
        };
        let first = parent + 1;
        let len = self.lines[first..].iter().take_while(|l| inside(l)).count();
        first..first + len
    }

    /// The entries directly inside a block, one line each.
    fn entries(&self, block: Range<usize>) -> impl Iterator<Item = usize> + '_ {
        let column = self.lines[block.clone()].iter().find_map(Line::key_column);
        block.filter(move |&at| column.is_some() && self.lines[at].key_column() == column)
    }

    fn find_in(&self, block: Range<usize>, key: &str) -> Option<usize> {
        // The firmware lets a later duplicate win.
        self.entries(block)
            .filter(|&at| self.lines[at].key() == Some(key))
            .last()
    }

    /// The entry called `key` under `parent`, or at the top.
    pub fn find(&self, parent: Option<usize>, key: &str) -> Option<usize> {
        self.find_in(self.block(parent), key)
    }

    /// The entries under `parent`, with their keys.
    pub fn children(&self, parent: usize) -> impl Iterator<Item = (usize, &str)> {
        self.entries(self.block(Some(parent)))
            .filter_map(|at| Some((at, self.lines[at].key()?)))
    }

    /// The lines of each item in the list under `parent`.
    pub fn items(&self, parent: usize) -> Vec<Range<usize>> {
        let block = self.block(Some(parent));
        let Some(first) = block.clone().find(|&at| !self.lines[at].is_blank()) else {
            return Vec::new();
        };
        if !self.lines[first].dash {
            return Vec::new();
        }
        let column = self.lines[first].start;
        let starts: Vec<usize> = block
            .clone()
            .filter(|&at| self.lines[at].dash && self.lines[at].start == column)
            .collect();
        let ends = starts.iter().skip(1).copied().chain([block.end]);
        starts.iter().zip(ends).map(|(&s, e)| s..e).collect()
    }

    pub fn find_in_item(&self, item: &Range<usize>, key: &str) -> Option<usize> {
        self.find_in(item.clone(), key)
    }

    /// An entry's value with quotes and escapes removed.
    pub fn value(&self, at: usize) -> String {
        let line = &self.lines[at];
        unquote(&line.text[line.value.clone()])
    }

    /// Replaces an entry's value. `raw` is written as it is; see [`quote`].
    pub fn set_value(&mut self, at: usize, raw: &str) {
        let line = &self.lines[at];
        let Some(key) = &line.key else { return };
        let text = format!("{}: {raw}{}", &line.text[..key.end], line.ending());
        self.lines[at] = Line::parse(&text);
    }

    /// Sets a value in a list item, adding the entry if it is missing.
    pub fn set_in_item(&mut self, item: &Range<usize>, key: &str, raw: &str) {
        if let Some(at) = self.find_in_item(item, key) {
            return self.set_value(at, raw);
        }
        let Some((at, column)) = item
            .clone()
            .find_map(|at| Some((at, self.lines[at].key_column()?)))
        else {
            return;
        };
        let line = format!("{:column$}{key}: {raw}{}", "", self.ending());
        // After the first entry, which may share its line with the dash, and
        // whatever is nested in it.
        let after = self.block(Some(at)).end.min(item.end);
        self.insert_text(after, &line);
    }

    /// Sets a value directly inside an entry, adding it if it is missing.
    pub fn set_in_entry(&mut self, at: usize, key: &str, raw: &str) {
        let inside = self.block(Some(at));
        if !inside.is_empty() {
            return self.set_in_item(&inside, key, raw);
        }
        let column = self.lines[at].key_column().unwrap_or(0) + 3;
        let line = format!("{:column$}{key}: {raw}{}", "", self.ending());
        self.insert_text(at + 1, &line);
    }

    fn list_style(&self, parent: usize) -> Option<ListStyle> {
        let item = self.items(parent).into_iter().next()?;
        let dash = &self.lines[item.start];
        Some(ListStyle {
            dash: dash.start,
            key: item.clone().find_map(|at| self.lines[at].key_column())?,
            dash_alone: dash.key.is_none(),
        })
    }

    /// Inserts a list item before the item now at `index`.
    pub fn insert_item(&mut self, parent: usize, index: usize, entries: &[(&str, String)]) {
        let style = self.list_style(parent).unwrap_or(ListStyle::firmware(
            self.lines[parent].key_column().unwrap_or(0),
        ));
        let ending = self.ending().to_owned();
        let mut text = format!("{:1$}-", "", style.dash);
        if style.dash_alone {
            text += &ending;
        }
        for (i, (key, raw)) in entries.iter().enumerate() {
            let column = if i == 0 && !style.dash_alone {
                style.key - style.dash - 1
            } else {
                style.key
            };
            text += &format!("{:column$}{key}: {raw}{ending}", "");
        }
        self.insert_list_text(parent, index, &text);
    }

    /// Moves a list item so that it ends up at `to`.
    pub fn move_item(&mut self, parent: usize, from: usize, to: usize) {
        let Some(item) = self.items(parent).get(from).cloned() else {
            return;
        };
        let text: String = self.lines[item.clone()].iter().map(|l| &*l.text).collect();
        self.lines.drain(item);
        self.insert_list_text(parent, to, &text);
    }

    pub fn remove_item(&mut self, parent: usize, index: usize) {
        if let Some(item) = self.items(parent).get(index).cloned() {
            self.lines.drain(item);
        }
    }

    fn insert_list_text(&mut self, parent: usize, index: usize, text: &str) {
        // An empty list may be written as "[]", which cannot have items.
        if !self.lines[parent].value.is_empty() {
            self.set_value(parent, "");
        }
        let items = self.items(parent);
        let at = items
            .get(index)
            .map(|item| item.start)
            .or(items.last().map(|item| item.end))
            .unwrap_or(parent + 1);
        self.insert_text(at, text);
    }

    /// Adds an entry at the top level, before the first of `followers`.
    pub fn insert_top(&mut self, key: &str, followers: &[&str]) -> usize {
        let at = self
            .entries(0..self.lines.len())
            .find(|&at| self.lines[at].key().is_some_and(|k| followers.contains(&k)))
            .unwrap_or(self.lines.len());
        self.insert_text(at, &format!("{key}: {}", self.ending()));
        at
    }

    /// An entry and everything nested in it, as text.
    pub fn section(&self, at: usize) -> String {
        self.lines[at..self.block(Some(at)).end]
            .iter()
            .map(|line| &*line.text)
            .collect()
    }

    /// Replaces an entry and everything nested in it.
    pub fn replace_section(&mut self, at: usize, text: &str) {
        let ending = self.ending().to_owned();
        self.lines.drain(at..self.block(Some(at)).end);
        let text: String = text.lines().flat_map(|line| [line, &ending]).collect();
        self.insert_text(at, &text);
    }

    pub fn remove_section(&mut self, at: usize) {
        self.lines.drain(at..self.block(Some(at)).end);
    }

    /// Every entry in a list item, by its path, such as `curve.type`.
    pub fn paths(&self, item: &Range<usize>) -> Vec<(String, usize)> {
        let mut parents: Vec<(usize, String)> = Vec::new();
        let mut paths = Vec::new();
        for at in item.clone() {
            let line = &self.lines[at];
            let (Some(column), Some(key)) = (line.key_column(), line.key()) else {
                continue;
            };
            parents.retain(|(parent, _)| *parent < column);
            let path = match parents.last() {
                Some((_, parent)) => format!("{parent}.{key}"),
                None => key.into(),
            };
            paths.push((path.clone(), at));
            parents.push((column, path));
        }
        paths
    }

    /// An entry's value as it is written.
    pub fn raw(&self, at: usize) -> &str {
        let line = &self.lines[at];
        &line.text[line.value.clone()]
    }

    /// Inserts a copy of another document's list item before the item now at
    /// `index`, laid out like its new neighbours.
    pub fn copy_item(&mut self, parent: usize, index: usize, from: &Self, item: Range<usize>) {
        let style = self.list_style(parent).unwrap_or(ListStyle::firmware(
            self.lines[parent].key_column().unwrap_or(0),
        ));
        let ending = self.ending().to_owned();
        let mut text = format!("{:1$}-", "", style.dash);
        if style.dash_alone {
            text += &ending;
        }
        for (i, (depth, entry)) in from.outline(item).into_iter().enumerate() {
            let column = if i == 0 && !style.dash_alone {
                style.key - style.dash - 1
            } else {
                style.key + depth * style.step()
            };
            text += &format!("{:column$}{entry}{ending}", "");
        }
        self.insert_list_text(parent, index, &text);
    }

    /// Entries without their indentation, and how deeply nested they are.
    fn outline(&self, range: Range<usize>) -> Vec<(usize, &str)> {
        let mut parents: Vec<usize> = Vec::new();
        let entries = self.paths(&range).into_iter().map(|(_, at)| {
            let line = &self.lines[at];
            let column = line.key_column().unwrap_or(0);
            parents.retain(|&parent| parent < column);
            let depth = parents.len();
            parents.push(column);
            (depth, &line.text[column..line.value.end])
        });
        entries.collect()
    }

    /// The lines of an entry and everything nested in it.
    pub fn entry(&self, at: usize) -> Range<usize> {
        at..self.block(Some(at)).end
    }

    /// The entries of a numbered list, such as `0:`, `1:` and `4:`.
    pub fn numbered(&self, parent: usize) -> Vec<(u32, usize)> {
        self.children(parent)
            .filter_map(|(at, key)| Some((key.parse().ok()?, at)))
            .collect()
    }

    /// Adds an entry to a numbered list that doesn't have that number yet.
    /// `entries` go inside it.
    pub fn insert_numbered(&mut self, parent: usize, number: u32, entries: &[(&str, String)]) {
        let entries: Vec<_> = entries
            .iter()
            .map(|(key, raw)| (1, format!("{key}: {raw}")))
            .collect();
        self.insert_outline(parent, number, &entries);
    }

    /// Inserts a copy of a numbered entry from another document, laid out like
    /// its new neighbours.
    pub fn copy_numbered(&mut self, parent: usize, number: u32, from: &Self, at: usize) {
        let entries: Vec<_> = from
            .outline(from.entry(at))
            .into_iter()
            .skip(1)
            .map(|(depth, entry)| (depth, entry.to_owned()))
            .collect();
        self.insert_outline(parent, number, &entries);
    }

    fn insert_outline(&mut self, parent: usize, number: u32, entries: &[(usize, String)]) {
        if !self.lines[parent].value.is_empty() {
            self.set_value(parent, "");
        }
        let column = |at: usize| self.lines[at].key_column().unwrap_or(0);
        let neighbours = self.numbered(parent);
        let first = neighbours.first().map(|&(_, at)| at);
        let start = first.map_or(column(parent) + 3, column);
        let step = first
            .and_then(|at| self.children(at).next())
            .map_or(start - column(parent), |(at, _)| column(at) - start);
        let ending = self.ending();
        let mut text = format!("{:start$}{number}: {ending}", "");
        for (depth, entry) in entries {
            let column = start + depth * step;
            text += &format!("{:column$}{entry}{ending}", "");
        }
        let at = neighbours
            .iter()
            .find(|&&(other, _)| other > number)
            .map_or(self.block(Some(parent)).end, |&(_, at)| at);
        self.insert_text(at, &text);
    }

    /// Sets a value nested under `parent` in the entries of `range`, adding
    /// what is missing.
    pub fn set_nested(&mut self, range: &Range<usize>, parent: &str, key: &str, raw: &str) {
        if self.find_in(range.clone(), parent).is_none() {
            self.set_in_item(range, parent, "");
        }
        // It may have been added just after the first entry.
        let range = range.start..range.end + 1;
        let Some(parent) = self.find_in(range.start..range.end.min(self.lines.len()), parent)
        else {
            return;
        };
        if let Some(at) = self.find(Some(parent), key) {
            return self.set_value(at, raw);
        }
        let column = self
            .children(parent)
            .next()
            .and_then(|(at, _)| self.lines[at].key_column())
            .unwrap_or(self.lines[parent].key_column().unwrap_or(0) + 3);
        let line = format!("{:column$}{key}: {raw}{}", "", self.ending());
        self.insert_text(self.block(Some(parent)).end, &line);
    }

    /// The line ending the document uses.
    fn ending(&self) -> &str {
        match self.lines.first().map(Line::ending) {
            Some("") | None => "\n",
            Some(ending) => ending,
        }
    }

    fn insert_text(&mut self, at: usize, text: &str) {
        // The last line of a file may lack a line ending.
        if at > 0 && self.lines[at - 1].ending().is_empty() {
            let text = format!("{}{}", self.lines[at - 1].text, self.ending());
            self.lines[at - 1] = Line::parse(&text);
        }
        self.lines
            .splice(at..at, text.split_inclusive('\n').map(Line::parse));
    }
}

/// Writes text the way the firmware does, with anything unusual escaped.
pub fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for byte in text.bytes() {
        match byte {
            b'"' | b'\\' => out += &format!("\\x{byte:02X}"),
            0x20..=0x7e => out.push(byte as char),
            _ => out += &format!("\\x{byte:02X}"),
        }
    }
    out.push('"');
    out
}

fn unquote(raw: &str) -> String {
    let Some(quoted) = raw.strip_prefix('"') else {
        return raw.into();
    };
    let mut out = Vec::new();
    let mut bytes = quoted.bytes();
    while let Some(byte) = bytes.next() {
        match byte {
            b'"' => break,
            b'\\' => match bytes.next() {
                Some(b'x') => {
                    let mut digit = || bytes.next().and_then(|b| (b as char).to_digit(16));
                    let (Some(high), Some(low)) = (digit(), digit()) else {
                        break;
                    };
                    out.push((high << 4 | low) as u8);
                }
                Some(b'b') => out.push(8),
                Some(b't') => out.push(b'\t'),
                Some(b'n') => out.push(b'\n'),
                Some(b'f') => out.push(12),
                Some(b'r') => out.push(b'\r'),
                Some(other) => out.push(other),
                None => break,
            },
            other => out.push(other),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_list_layouts() {
        for text in [
            "mixData: \r\n -\r\n   destCh: 0\r\n   curve: \r\n      type: 1\r\n   name: \"A\"\r\n -\r\n   destCh: 1\r\nview: 0\r\n",
            "mixData:\n  - destCh: 0\n    curve:\n      type: 1\n    name: A\n  - destCh: 1\nview: 0\n",
            "mixData:\n- destCh: 0\n  curve:\n    type: 1\n  name: A\n- destCh: 1\nview: 0",
        ] {
            let doc = Document::parse(text);
            assert_eq!(doc.to_string(), text);
            let mixes = doc.find(None, "mixData").unwrap();
            let items = doc.items(mixes);
            assert_eq!(items.len(), 2, "{text}");
            let name = doc.find_in_item(&items[0], "name").unwrap();
            assert_eq!(doc.value(name), "A");
            assert_eq!(doc.find_in_item(&items[1], "name"), None);
            // Nested entries are not the item's own.
            assert_eq!(doc.find_in_item(&items[0], "type"), None);
            let (path, at) = &doc.paths(&items[0])[2];
            assert_eq!((&**path, &*doc.value(*at)), ("curve.type", "1"));
            assert_eq!(doc.value(doc.find(None, "view").unwrap()), "0");
        }
    }

    #[test]
    fn an_edit_changes_one_line() {
        let mut doc = Document::parse("a: 1\r\nb: \"x\" \r\nc:\r\n");
        doc.set_value(1, &quote("y"));
        doc.set_value(2, "5");
        assert_eq!(doc.to_string(), "a: 1\r\nb: \"y\"\r\nc: 5\r\n");
    }

    #[test]
    fn text_survives_quoting() {
        for text in ["Flaps", "", "a\"b\\c", "Größe", "\n\t", "k: v", "模型"] {
            let quoted = quote(text);
            assert!(quoted.is_ascii());
            assert_eq!(unquote(&quoted), text);
        }
        assert_eq!(unquote("\"a\\nb\""), "a\nb");
    }

    #[test]
    fn new_items_follow_the_files_own_layout() {
        let entries = [("destCh", "2".to_owned()), ("name", quote("N"))];
        let mut doc = Document::parse("m:\n  - destCh: 0\n    name: A\nview: 0\n");
        doc.insert_item(0, 1, &entries);
        assert_eq!(
            doc.to_string(),
            "m:\n  - destCh: 0\n    name: A\n  - destCh: 2\n    name: \"N\"\nview: 0\n"
        );
        doc.move_item(0, 1, 0);
        doc.remove_item(0, 1);
        assert_eq!(
            doc.to_string(),
            "m:\n  - destCh: 2\n    name: \"N\"\nview: 0\n"
        );

        let mut empty = Document::parse("m: []\r\nview: 0\r\n");
        empty.insert_item(0, 0, &entries);
        assert_eq!(
            empty.to_string(),
            "m: \r\n -\r\n   destCh: 2\r\n   name: \"N\"\r\nview: 0\r\n"
        );
    }
}
