//! Boots the real TX16S firmware.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use simulator::{Config, Frame, Key, Simulator};

fn wait_for<T>(what: &str, mut poll: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(value) = poll() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn save(frame: &Frame, name: &str) {
    if let Some(dir) = std::env::var_os("SIMULATOR_SCREENSHOTS") {
        image::save_buffer(
            Path::new(&dir).join(name),
            &frame.to_rgb(),
            frame.width,
            frame.height,
            image::ColorType::Rgb8,
        )
        .unwrap();
    }
}

fn colours(frame: &Frame) -> usize {
    let mut pixels = frame.pixels.clone();
    pixels.sort_unstable();
    pixels.dedup();
    pixels.len()
}

/// The last frame once the screen has been still for a while.
fn settled(sim: &Simulator) -> Frame {
    let mut last: Option<(Frame, Instant)> = None;
    wait_for("a steady picture", || {
        let after = last.as_ref().map_or(0, |(f, _)| f.sequence);
        if let Some(frame) = sim.frame_after(after) {
            let changed = last.as_ref().is_none_or(|(f, _)| f.pixels != frame.pixels);
            let since = match (&last, changed) {
                (Some((_, since)), false) => *since,
                _ => Instant::now(),
            };
            last = Some((frame, since));
        }
        last.as_ref()
            .filter(|(f, since)| since.elapsed() > Duration::from_millis(1500) && colours(f) > 3)
            .map(|(f, _)| f.clone())
    })
}

#[test]
fn boots_draws_and_responds() {
    let sd_card = tempfile::tempdir().unwrap();
    let module = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/simulator/edgetx-tx16s-simulator.wasm");
    let config = Config {
        module,
        sd_card: sd_card.path().to_owned(),
    };

    // Twice, because a restart needs a clean shutdown.
    for round in 1..=2 {
        let sim = Simulator::start(config.clone()).unwrap();
        assert!(
            Simulator::start(config.clone()).is_err(),
            "two simulators cannot run at once"
        );
        let home = settled(&sim);
        save(&home, &format!("{round}-home.png"));
        assert_eq!((home.width, home.height), (480, 272));

        sim.set_key(Key::System, true);
        std::thread::sleep(Duration::from_millis(150));
        sim.set_key(Key::System, false);
        wait_for("the system menu", || sim.frame_after(home.sequence));
        let menu = settled(&sim);
        save(&menu, &format!("{round}-system.png"));
        let changed = menu
            .pixels
            .iter()
            .zip(&home.pixels)
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            changed > menu.pixels.len() / 10,
            "only {changed} pixels changed"
        );

        // A new model maps the four sticks to the first four channels.
        let reach = |what: &str, done: &dyn Fn(&[i16]) -> bool| {
            wait_for(what, || {
                let channels = sim.channels();
                (channels.len() >= 4 && done(&channels[..4])).then_some(channels)
            })
        };
        for stick in 0..4 {
            let centred = |c: &[i16]| c.iter().all(|v| v.abs() < 20);
            sim.set_analog(stick, 1024);
            let high = reach("a high stick", &|c| c.iter().any(|v| v.abs() > 1000));
            let moved = (0..4).find(|&i| high[i].abs() > 1000).unwrap();
            sim.set_analog(stick, -1024);
            reach("the same channel to reverse", &|c| {
                c[moved].abs() > 1000 && c[moved].signum() != high[moved].signum()
            });
            sim.set_analog(stick, 0);
            reach("the channels to centre", &centred);
        }
        println!("{}", sim.take_trace());
    }
}
