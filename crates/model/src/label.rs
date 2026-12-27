//! Readable labels for the names that model files use for sources and switches.
//! Anything unknown is shown as the file has it.

use std::collections::BTreeMap;

/// The TX16S's knobs and sliders, as the radio labels them.
const CONTROLS: [(&str, &str); 5] = [
    ("P1", "S1"),
    ("P2", "6POS"),
    ("P3", "S2"),
    ("SL1", "LS"),
    ("SL2", "RS"),
];
const TRIMS: [&str; 4] = ["Rud", "Ele", "Thr", "Ail"];

/// How files write that there is no source or switch.
pub(crate) const NONE: &str = "NONE";

/// `name(3)` as 3.
fn argument(token: &str, name: &str) -> Option<u32> {
    token
        .strip_prefix(name)?
        .strip_prefix('(')?
        .strip_suffix(')')?
        .parse()
        .ok()
}

fn number(token: &str, prefix: &str) -> Option<u32> {
    let digits = token.strip_prefix(prefix)?;
    digits.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
    digits.parse().ok()
}

/// `inputs` holds the model's input numbers, from 0, with their names.
pub fn source(token: &str, inputs: &[(u32, String)]) -> String {
    if let Some(token) = token.strip_prefix('!') {
        return format!("!{}", source(token, inputs));
    }
    if let Some((_, label)) = CONTROLS.iter().find(|(name, _)| *name == token) {
        return (*label).into();
    }
    if let Some(input) = number(token, "I") {
        let name = inputs
            .iter()
            .find(|(number, _)| *number == input)
            .map_or("", |(_, name)| name);
        return format!("[I{}]{name}", input + 1);
    }
    if let Some(trim) = number(token, "T").filter(|&trim| trim > 0) {
        return match TRIMS.get(trim as usize - 1) {
            Some(stick) => format!("Trim {stick}"),
            None => format!("Trim T{trim}"),
        };
    }
    for (name, prefix, first) in [
        ("ch", "CH", 1),
        ("gv", "GV", 1),
        ("tr", "TR", 1),
        ("ls", "L", 0),
    ] {
        if let Some(n) = argument(token, name) {
            return if name == "ls" {
                format!("{prefix}{n:02}")
            } else {
                format!("{prefix}{}", n + first)
            };
        }
    }
    match token {
        NONE => "---".into(),
        _ => token.into(),
    }
}

/// `number` counts from 1 and is negative for an inverted curve. `names` has
/// the names of the curves that have one.
pub fn curve(number: i32, names: &BTreeMap<i32, String>) -> String {
    if number == 0 {
        return "---".into();
    }
    let sign = if number < 0 { "!" } else { "" };
    let number = number.abs();
    match names.get(&number) {
        Some(name) => format!("{sign}CV{number} {name}"),
        None => format!("{sign}CV{number}"),
    }
}

pub fn switch(token: &str) -> String {
    if let Some(token) = token.strip_prefix('!') {
        return format!("!{}", switch(token));
    }
    if token == NONE || token.is_empty() {
        return "---".into();
    }
    if let Some(n) = number(token, "L") {
        return format!("L{n:02}");
    }
    let bytes = token.as_bytes();
    // A button of a 6-position control, such as `6P12`.
    if let [b'6', b'P', control @ b'0'..=b'9', button @ b'0'..=b'5'] = bytes
        && let Some((_, label)) = CONTROLS.get(usize::from(control - b'0'))
    {
        return format!("{label}{}", button - b'0' + 1);
    }
    if let [b'S', b'A'..=b'Z', position @ b'0'..=b'2'] = bytes {
        let arrow = ["↑", "-", "↓"][(position - b'0') as usize];
        return format!("{}{arrow}", &token[..2]);
    }
    token.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        let inputs = [(0, "Rud".to_owned())];
        for (token, label) in [
            ("I0", "[I1]Rud"),
            ("I4", "[I5]"),
            ("ch(9)", "CH10"),
            ("!gv(0)", "!GV1"),
            ("ls(3)", "L03"),
            ("P1", "S1"),
            ("T3", "Trim Thr"),
            ("T5", "Trim T5"),
            ("Tmr1", "Tmr1"),
            ("MAX", "MAX"),
            ("NONE", "---"),
            ("tele(-2)", "tele(-2)"),
        ] {
            assert_eq!(source(token, &inputs), label);
        }
        let names = BTreeMap::from([(2, "Fla".to_owned())]);
        assert_eq!(
            [0, 1, -2].map(|n| curve(n, &names)),
            ["---", "CV1", "!CV2 Fla"]
        );
        for (token, label) in [
            ("SA0", "SA↑"),
            ("!SH2", "!SH↓"),
            ("L1", "L01"),
            ("NONE", "---"),
            ("FM3", "FM3"),
            ("6P10", "6POS1"),
            ("!6P15", "!6POS6"),
            ("TrimRudLeft", "TrimRudLeft"),
        ] {
            assert_eq!(switch(token), label);
        }
    }
}
