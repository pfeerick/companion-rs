//! Checks against files in the layouts that the firmware and Companion write.

use std::path::Path;

use model::{Amount, Conflict, Document, Mix, MixChange, Model, Multiplex, SdCard};

fn files() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/files");
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.path().extension().is_some_and(|e| e == "yml"))
        .map(|entry| {
            let text = std::fs::read_to_string(entry.path()).unwrap();
            (entry.file_name().into_string().unwrap(), text)
        })
        .collect();
    files.sort();
    assert!(files.len() > 5);
    files
}

fn models() -> Vec<(String, String)> {
    let mut files = files();
    files.retain(|(_, text)| text.contains("mixData:"));
    files
}

fn file(name: &str) -> String {
    files().into_iter().find(|(n, _)| n == name).unwrap().1
}

/// The lines that differ, as removed and added.
fn difference<'a>(old: &'a str, new: &'a str) -> (Vec<&'a str>, Vec<&'a str>) {
    let (old, new): (Vec<_>, Vec<_>) = (
        old.split_inclusive('\n').collect(),
        new.split_inclusive('\n').collect(),
    );
    let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let end = old[start..]
        .iter()
        .rev()
        .zip(new[start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (
        old[start..old.len() - end].to_vec(),
        new[start..new.len() - end].to_vec(),
    )
}

#[test]
fn files_come_back_byte_for_byte() {
    for (name, text) in files() {
        assert_eq!(Document::parse(&text).to_string(), text, "{name}");
    }
}

#[test]
fn every_mix_is_found() {
    for (name, text) in models() {
        let mixes = Model::parse(&text).mixes();
        assert_eq!(mixes.len(), text.matches("destCh:").count(), "{name}");
        assert!(mixes.iter().all(|m| m.source != "NONE"), "{name}");
        assert!(mixes.is_sorted_by_key(|m| m.channel), "{name}");
    }
}

#[test]
fn reads_a_mix() {
    let model = Model::parse(&file("companion-glider.yml"));
    assert_eq!(model.name(), "Willow 2m");
    assert_eq!(
        model.mixes()[1],
        Mix {
            channel: 1,
            multiplex: Multiplex::Add,
            source: "ch(20)".into(),
            weight: Amount::Percent(100),
            offset: Amount::Percent(0),
            switch: "NONE".into(),
            name: "Camber".into(),
        }
    );
    let default = Model::parse(&file("firmware-default.yml"));
    let names: Vec<_> = default.inputs().into_iter().map(|(_, name)| name).collect();
    assert_eq!(names, ["Rud", "Ele", "Thr", "Ail"]);
}

#[test]
fn both_layouts_give_the_same_mixes() {
    let companion = Model::parse(&file("companion-glider.yml"));
    let firmware = Model::parse(&file("firmware-glider.yml"));
    assert_eq!(companion.mixes().len(), 34);
    assert!(companion.same_mixes(&firmware));
}

#[test]
fn a_change_touches_one_line() {
    for (name, text) in models() {
        let count = Model::parse(&text).mixes().len();
        for index in 0..count {
            let mut model = Model::parse(&text);
            let mut expected = model.mixes();
            model.change_mix(index, MixChange::Weight(Amount::Percent(-37)));
            expected[index].weight = Amount::Percent(-37);
            assert_eq!(model.mixes(), expected, "{name} {index}");
            let new = model.to_string();
            let (removed, added) = difference(&text, &new);
            assert_eq!((removed.len(), added.len()), (1, 1), "{name} {index}");
            assert_eq!(added[0].trim(), "weight: -37");
        }
    }
}

#[test]
fn adding_then_removing_changes_nothing() {
    for (name, text) in models() {
        for channel in [1, 4, 32] {
            let mut model = Model::parse(&text);
            let count = model.mixes().len();
            let at = model.add_mix(channel, None);
            let mixes = model.mixes();
            assert_eq!(mixes.len(), count + 1, "{name}");
            assert_eq!(mixes[at].channel, channel, "{name}");
            assert_eq!(mixes[at].weight, Amount::Percent(100), "{name}");
            assert!(mixes.is_sorted_by_key(|m| m.channel), "{name}");
            model.remove_mix(at);
            assert_eq!(model.to_string(), text, "{name}");
        }
    }
}

#[test]
fn changing_the_channel_keeps_the_order() {
    for (name, text) in models() {
        let mut model = Model::parse(&text);
        let moved = model.mixes()[0].clone();
        let to = model.set_mix_channel(0, 32);
        let mixes = model.mixes();
        assert_eq!(to, mixes.len() - 1, "{name}");
        assert_eq!(
            mixes[to],
            Mix {
                channel: 32,
                ..moved
            },
            "{name}"
        );
        assert!(mixes.is_sorted_by_key(|m| m.channel), "{name}");
        // Only the mixes moved.
        assert_eq!(model.to_string().len(), text.len() + 1, "{name}");
    }
}

#[test]
fn the_last_mix_can_go_and_a_new_one_come() {
    for (name, text) in models() {
        let mut model = Model::parse(&text);
        for _ in 0..model.mixes().len() {
            model.remove_mix(0);
        }
        assert!(!model.to_string().contains("mixData"), "{name}");
        model.add_mix(3, None);
        let mixes = model.mixes();
        assert_eq!((mixes.len(), mixes[0].channel), (1, 3), "{name}");
        // The rest of the file is still there.
        let new = model.to_string();
        let (removed, _) = difference(&text, &new);
        assert!(removed.iter().all(|l| !l.contains("limitData")), "{name}");
        assert_eq!(model.name(), Model::parse(&text).name(), "{name}");
        assert_eq!(model.inputs(), Model::parse(&text).inputs(), "{name}");
    }
}

#[test]
fn missing_settings_are_added() {
    let mut model = Model::parse("mixData:\n  - destCh: 0\n    srcRaw: I0\n  - destCh: 1\n");
    model.change_mix(0, MixChange::Name("a\"b".into()));
    model.change_mix(1, MixChange::Source("MAX".into()));
    assert_eq!(model.mixes()[0].name, "a\"b");
    assert_eq!(model.mixes()[0].source, "I0");
    assert_eq!(model.mixes()[1].source, "MAX");
}

#[test]
fn merging_keeps_changes_made_elsewhere() {
    let text = file("firmware-default.yml");
    let base = Model::parse(&text);
    let mut edited = base.clone();
    edited.change_mix(0, MixChange::Weight(Amount::Percent(50)));

    // The radio saved another setting meanwhile.
    let mut on_card = Model::parse(&text.replace("name: \"MODEL01\"", "name: \"Glider\""));
    assert_eq!(on_card.merge_mixes(&base, &edited), Ok(()));
    assert_eq!(on_card.name(), "Glider");
    assert_eq!(on_card.mixes(), edited.mixes());

    // It changed the mixes too.
    let mut on_card = base.clone();
    on_card.change_mix(1, MixChange::Name("Radio".into()));
    let before = on_card.clone();
    assert_eq!(on_card.merge_mixes(&base, &edited), Err(Conflict));
    assert_eq!(on_card, before);
}

#[test]
fn layout_does_not_matter_when_comparing() {
    let companion = Model::parse(
        "mixData:\n  - destCh: 0\n    srcRaw: I0\n    weight: -GV3\n    curve:\n      type: 0\n      value: 0\n    name: \"\"\n",
    );
    let firmware = Model::parse(
        "mixData: \r\n -\r\n   destCh: 0\r\n   weight: \"!gv(2)\"\r\n   srcRaw: \"I0\"\r\n   swtch: \"NONE\"\r\n",
    );
    assert!(companion.same_mixes(&firmware));
}

#[test]
fn finds_and_saves_the_current_model() {
    let dir = tempfile::tempdir().unwrap();
    let card = SdCard::new(dir.path());
    assert!(card.current_model().is_err());
    for folder in ["RADIO", "MODELS"] {
        std::fs::create_dir(dir.path().join(folder)).unwrap();
    }
    std::fs::write(
        dir.path().join("RADIO/radio.yml"),
        file("firmware-radio.yml"),
    )
    .unwrap();
    let path = card.current_model().unwrap();
    assert_eq!(path, dir.path().join("MODELS").join("model1.yml"));

    let mut model = Model::parse(&file("firmware-default.yml"));
    model.add_mix(5, None);
    SdCard::write_model(&path, &model).unwrap();
    SdCard::write_model(&path, &model).unwrap();
    assert_eq!(SdCard::read_model(&path).unwrap(), model);
    assert_eq!(
        std::fs::read_dir(dir.path().join("MODELS"))
            .unwrap()
            .count(),
        1
    );

    for bad in ["../x.yml", "/etc/x.yml", "", ".."] {
        let settings = format!("currModelFilename: \"{bad}\"\n");
        std::fs::write(dir.path().join("RADIO/radio.yml"), settings).unwrap();
        assert!(card.current_model().is_err(), "{bad}");
    }
}

#[test]
fn offers_heli_and_trainer_sources_only_when_set_up() {
    let offered = |text: &str, source: &str| {
        Model::parse(text)
            .sources()
            .iter()
            .any(|name| name == source)
    };
    let off = "swashR:\n   type: TYPE_NONE\ntrainerData:\n   mode: OFF\n";
    let on = "swashR:\n   type: TYPE_120\ntrainerData:\n   mode: MASTER_TRAINER_JACK\n";
    for source in ["CYC1", "CYC3", "tr(0)", "tr(15)"] {
        assert!(offered(on, source), "{source}");
        assert!(!offered(off, source), "{source}");
        assert!(!offered("", source), "{source}");
    }
}
