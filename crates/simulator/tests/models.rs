//! Checks that the real firmware flies the models we write.

use std::{
    path::Path,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use model::{Amount, MixChange, Multiplex, SWITCHES, SdCard};
use simulator::{Config, Simulator, SwitchPosition};

/// Only one simulator can run at a time in a process.
static TURN: Mutex<()> = Mutex::new(());

/// Boots the radio, holds the sticks and waits for the expected outputs.
fn expect_outputs(config: &Config, sticks: [i16; 4], expected: &[(usize, i16)]) {
    let sim = Simulator::start(config.clone()).unwrap();
    for (index, value) in sticks.into_iter().enumerate() {
        sim.set_analog(index, value);
    }
    wait_for_outputs(&sim, expected);
}

fn wait_for_outputs(sim: &Simulator, expected: &[(usize, i16)]) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let channels = sim.channels();
        let matches = |&(channel, value): &(usize, i16)| {
            channels
                .get(channel - 1)
                .is_some_and(|output| (output - value).abs() <= 8)
        };
        if expected.iter().all(matches) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "expected {expected:?}, got {channels:?}\n{}",
            sim.take_trace()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_firmware_flies_our_edits() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = tempfile::tempdir().unwrap();
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let config = Config {
        module: crates.join("../assets/simulator/edgetx-tx16s-simulator.wasm"),
        sd_card: folder.path().to_owned(),
    };
    let card = SdCard::new(folder.path());

    // The firmware creates its default model: four sticks to four channels.
    // Rudder is the first stick and channel.
    expect_outputs(&config, [1024, 0, 0, 0], &[(1, 1024), (2, 0)]);
    let path = card.current_model().unwrap();

    let mut model = SdCard::read_model(&path).unwrap();
    model.change_mix(0, MixChange::Weight(Amount::Percent(-50)));
    model.change_mix(0, MixChange::Name("a\"\\é".into()));
    // Rudder also moves channel 2, on top of the elevator.
    let mix = model.add_mix(2, None);
    model.change_mix(mix, MixChange::Source("Rud".into()));
    model.change_mix(mix, MixChange::Weight(Amount::Percent(25)));
    let mix = model.add_mix(6, None);
    model.change_mix(mix, MixChange::Source("MAX".into()));
    model.change_mix(mix, MixChange::Offset(Amount::Percent(-20)));
    let mix = model.add_mix(6, Some(mix));
    model.change_mix(mix, MixChange::Source("!ch(0)".into()));
    model.change_mix(mix, MixChange::Multiplex(Multiplex::Replace));
    model.change_mix(mix, MixChange::Switch("!ON".into()));
    let mix = model.add_mix(7, Some(mix));
    model.change_mix(mix, MixChange::Source("MIN".into()));
    model.change_mix(mix, MixChange::Weight(Amount::Percent(50)));
    let throttle = model.set_mix_channel(3, 9);
    assert_eq!(model.mixes()[throttle].channel, 9);
    SdCard::write_model(&path, &model).unwrap();
    expect_outputs(
        &config,
        [1024, 0, 1024, 0],
        &[(1, -512), (2, 256), (3, 0), (6, 819), (7, -512), (9, 1024)],
    );

    // A large model in the layout Companion uses, with a mix added at the end.
    let files = crates.join("model/tests/files");
    let mut model = SdCard::read_model(&files.join("companion-glider.yml")).unwrap();
    assert!(model.mixes().iter().all(|mix| mix.channel < 32));
    let mix = model.add_mix(32, None);
    model.change_mix(mix, MixChange::Source("MAX".into()));
    model.change_mix(mix, MixChange::Weight(Amount::Percent(-25)));
    SdCard::write_model(&path, &model).unwrap();
    expect_outputs(&config, [0; 4], &[(32, -256)]);

    // Removing every mix also removes the list, and a new one brings it back.
    let mut model = SdCard::read_model(&files.join("firmware-default.yml")).unwrap();
    while !model.mixes().is_empty() {
        model.remove_mix(0);
    }
    let mix = model.add_mix(5, None);
    model.change_mix(mix, MixChange::Weight(Amount::Percent(75)));
    SdCard::write_model(&path, &model).unwrap();
    expect_outputs(
        &config,
        [1024; 4],
        &[(1, 0), (2, 0), (3, 0), (4, 0), (5, 768)],
    );
}

#[test]
fn every_switch_and_knob_reaches_its_source() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = tempfile::tempdir().unwrap();
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let config = Config {
        module: crates.join("../assets/simulator/edgetx-tx16s-simulator.wasm"),
        sd_card: folder.path().to_owned(),
    };
    drop(Simulator::start(config.clone()).unwrap());
    let path = SdCard::new(folder.path()).current_model().unwrap();
    let mut model = SdCard::read_model(&path).unwrap();
    while !model.mixes().is_empty() {
        model.remove_mix(0);
    }
    let mut channels = 1..;
    let mut add = |source: &str, switch: &str| {
        let channel = channels.next().unwrap();
        let mix = model.add_mix(channel, None);
        model.change_mix(mix, MixChange::Source(source.into()));
        model.change_mix(mix, MixChange::Switch(switch.into()));
        usize::from(channel)
    };
    let switches = SWITCHES.map(|(name, has_middle)| (add(name, "NONE"), has_middle));
    // The firmware's analog inputs, after the four sticks.
    let knobs = [("P1", 4), ("P3", 6), ("SL1", 7), ("SL2", 8)]
        .map(|(name, input)| (add(name, "NONE"), input));
    let buttons = [0, 1, 2, 3, 4, 5].map(|n| add("MAX", &format!("6P1{n}")));
    let down = add("MAX", "SA2");
    SdCard::write_model(&path, &model).unwrap();

    let sim = Simulator::start(config).unwrap();
    let positions = [
        (SwitchPosition::Middle, 0),
        (SwitchPosition::Down, 1024),
        (SwitchPosition::Up, -1024),
    ];
    for (index, (channel, has_middle)) in switches.into_iter().enumerate() {
        wait_for_outputs(&sim, &[(channel, -1024)]);
        for &(position, output) in &positions[usize::from(!has_middle)..] {
            sim.set_switch(index as u8, position);
            wait_for_outputs(&sim, &[(channel, output)]);
        }
    }
    sim.set_switch(0, SwitchPosition::Down);
    wait_for_outputs(&sim, &[(down, 1024)]);
    for (channel, input) in knobs {
        for value in [1024, -512, 0] {
            sim.set_analog(input, value);
            wait_for_outputs(&sim, &[(channel, value)]);
        }
    }
    for pressed in 0..buttons.len() {
        sim.set_analog(5, (pressed as i16 * 2048 + 2) / 5 - 1024);
        let expected =
            std::array::from_fn::<_, 6, _>(|n| (buttons[n], if n == pressed { 1024 } else { 0 }));
        wait_for_outputs(&sim, &expected);
    }
}
