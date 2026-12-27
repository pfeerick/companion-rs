//! Runs an EdgeTX radio simulator module.
//!
//! Based on `companion/src/simulation/wasmsimulatorinterface.cpp` in EdgeTX,
//! copyright the EdgeTX contributors, GPLv2.
//!
//! The module is the real firmware compiled to WebAssembly. It starts its own
//! threads, so all calls into it are made from one host thread, owned by
//! [`Simulator`]; the callbacks it makes arrive on its own threads.

mod host;
mod runtime;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread::JoinHandle,
};

use host::Shared;

/// One picture of the radio's screen, in RGB565.
#[derive(Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u16>,
    /// Increases with every new frame.
    pub sequence: u64,
}

impl Frame {
    /// 8-bit BGRA, the order GPU textures use.
    pub fn to_bgra(&self) -> Vec<u8> {
        self.pixels
            .iter()
            .flat_map(|&p| {
                let (r, g, b) = rgb888(p);
                [b, g, r, 255]
            })
            .collect()
    }

    pub fn to_rgb(&self) -> Vec<u8> {
        self.pixels
            .iter()
            .flat_map(|&p| {
                let (r, g, b) = rgb888(p);
                [r, g, b]
            })
            .collect()
    }
}

fn rgb888(p: u16) -> (u8, u8, u8) {
    let r = (p >> 11) as u8 & 0x1f;
    let g = (p >> 5) as u8 & 0x3f;
    let b = p as u8 & 0x1f;
    (r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2)
}

/// Keys, numbered as in the firmware's `EnumKeys`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Key {
    Exit = 1,
    Enter = 2,
    PageUp = 3,
    PageDown = 4,
    Model = 11,
    Telemetry = 12,
    System = 13,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(i8)]
pub enum SwitchPosition {
    #[default]
    Up = -1,
    Middle = 0,
    Down = 1,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub module: PathBuf,
    /// The radio's SD card folder. It must exist.
    pub sd_card: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{0} is not a folder")]
    SdCard(PathBuf),
    #[error("a simulator is already running")]
    AlreadyRunning,
    #[error("{0}")]
    Runtime(String),
}

pub(crate) enum Command {
    Key(Key, bool),
    Switch(u8, SwitchPosition),
    TouchDown(i16, i16),
    TouchUp,
    Rotary(i32),
    LcdReady,
    Stop,
}

/// A running radio. Dropping it stops the firmware.
pub struct Simulator {
    commands: mpsc::Sender<Command>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Simulator {
    /// Boots the firmware. Returns once it has started, or failed to.
    pub fn start(config: Config) -> Result<Self, Error> {
        let module = std::fs::read(&config.module).map_err(|source| Error::Read {
            path: config.module.clone(),
            source,
        })?;
        if !Path::is_dir(&config.sd_card) {
            return Err(Error::SdCard(config.sd_card));
        }
        let (commands, receiver) = mpsc::channel();
        let shared = Arc::new(Shared::new(commands.clone()));
        let (started, wait) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("simulator".into())
            .stack_size(8 * 1024 * 1024)
            .spawn({
                let shared = shared.clone();
                move || runtime::run(module, &config.sd_card, &shared, receiver, started)
            })
            .map_err(|e| Error::Runtime(e.to_string()))?;
        match wait.recv() {
            Ok(Ok(())) => Ok(Self {
                commands,
                shared,
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => Err(Error::Runtime("the simulator thread died".into())),
        }
    }

    /// The latest screen, if it is newer than `after`.
    pub fn frame_after(&self, after: u64) -> Option<Frame> {
        self.shared.frame_after(after)
    }

    pub fn set_key(&self, key: Key, down: bool) {
        self.send(Command::Key(key, down));
    }

    /// Moves a switch. They are numbered from 0, in the radio's own order.
    pub fn set_switch(&self, index: u8, position: SwitchPosition) {
        self.send(Command::Switch(index, position));
    }

    pub fn touch_down(&self, x: i16, y: i16) {
        self.send(Command::TouchDown(x, y));
    }

    pub fn touch_up(&self) {
        self.send(Command::TouchUp);
    }

    pub fn rotate(&self, steps: i32) {
        self.send(Command::Rotary(steps));
    }

    /// Sets a stick, slider or knob, from -1024 to 1024.
    pub fn set_analog(&self, index: usize, value: i16) {
        self.shared.set_analog(index, value);
    }

    /// Output channel values, from -1024 to 1024 at 100%.
    pub fn channels(&self) -> Vec<i16> {
        self.shared.channels()
    }

    /// The firmware's trace output since the last call.
    pub fn take_trace(&self) -> String {
        self.shared.take_trace()
    }

    fn send(&self, command: Command) {
        // Fails only once the firmware has stopped, when input has no effect.
        let _ = self.commands.send(command);
    }
}

impl Drop for Simulator {
    fn drop(&mut self) {
        self.send(Command::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb565_covers_the_full_range() {
        assert_eq!(rgb888(0xffff), (255, 255, 255));
        assert_eq!(rgb888(0x0000), (0, 0, 0));
        assert_eq!(rgb888(0xf800), (255, 0, 0));
        assert_eq!(rgb888(0x07e0), (0, 255, 0));
        assert_eq!(rgb888(0x001f), (0, 0, 255));
    }
}
