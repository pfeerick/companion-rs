# companion-rs

A settings editor and simulator for [EdgeTX](https://edgetx.org) radios, written
in Rust with [GPUI](https://gpui.rs). It is an experiment, and not part of the
EdgeTX project.

> [!WARNING]
> **Don't share builds of this app.** You can build and run it yourself, but a
> build combines GPLv2 code from EdgeTX with Apache 2.0 crates such as GPUI. The
> FSF considers those licences incompatible. See [Licence](#licence).

The app runs the real TX16S firmware in a simulator, next to tables of the
selected model's inputs, mixes and outputs. **Send to radio** saves your edits to
the simulated SD card and restarts the radio with them. Changes made on the radio
show up in the tables.

**Open card…** opens the folder of a radio's SD card. The simulator runs on a
temporary copy of its models, settings, scripts and images, so your own files
change only when you press **Save to card**. That saves the inputs, mixes and
outputs of the model you are looking at, after putting a copy of the old file in
`BACKUP/companion-rs` on the card. Anything else you change on the simulated
radio is lost when you close the app or open another card.

Cards from other radios open too, but can't be saved to: the TX16S firmware
drops the switches and knobs it doesn't have. The same goes for models last
saved by EdgeTX before version 2.12, which wrote some settings differently.

Only inputs, mixes and outputs can be edited so far, and not yet their flight
modes or the curves they use. The simulator has the radio's sticks, switches,
knobs and sliders, but no trim buttons and no sound.

## Run it

You need [Rust](https://rustup.rs), CMake and a C compiler. On Windows that means
Visual Studio's C++ tools with its clang component, plus Ninja, which comes with them.

    git clone --recurse-submodules https://github.com/pfeerick/companion-rs
    cd companion-rs
    cargo run --release

On macOS, install the Xcode command line tools (`xcode-select --install`). On
Ubuntu, also install `libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev
libx11-xcb-dev libfontconfig1-dev`.

To open a card straight away, add its folder: `cargo run --release -- path/to/card`.
Without one, the simulated SD card is kept in `companion-rs/tx16s` in the
system's temporary folder. Set `COMPANION_SD_CARD` to use another folder. The
firmware writes to that one, so never point it at your only backup.

## Builds

The **Build** workflow tests every pull request on Windows, Linux and macOS, on
x64 and arm64. It doesn't package or upload the app, because
[builds can't be shared](#licence). To check a change on your own computer:

    cargo test --release
    cargo run --release

## Layout

| Crate | What it does |
|---|---|
| `crates/app` | The GPUI interface |
| `crates/model` | Reads and writes EdgeTX model files; has no interface code |
| `crates/simulator` | Runs a radio's firmware module; has no interface code |
| `crates/wamr-sys` | Builds and binds WAMR, the WebAssembly runtime |

Saving a model changes only the lines that were edited. Everything else in the
file, including settings this app doesn't know, stays as it was.

WAMR is used because the firmware needs `wasi-threads`, which Wasmtime does not
support. Its options and Windows patches match EdgeTX's `cmake/FetchWamr.cmake`, plus
two patches of our own: one for Windows arm64, and one for a WAMR crash in file
reads and writes.

## Licence

The source code is licensed under the [GNU GPL, version 2 only](LICENSE). It
comes with no warranty.

These parts come from [EdgeTX](https://github.com/EdgeTX/edgetx), copyright the
EdgeTX contributors, also under GPLv2:

- `crates/simulator` follows Companion's `wasmsimulatorinterface.cpp`.
- `crates/wamr-sys/cmake` has WAMR build options and two patches from EdgeTX's
  `cmake` folder: `wamr-fix-win-backslash-comments.patch` and
  `wamr-fix-win-handle-filepath-drive.patch`.
- `assets/simulator` has a build of the firmware. Its
  [README](assets/simulator/README.md) says which source it was built from.

`crates/model` and `crates/app` are written for this project, but the names,
limits and rules for model files came from reading EdgeTX's source.

GPUI and the other crates are not in this repository. Cargo downloads them when
you build, and they keep their own licences. Some are Apache 2.0 only, so don't
publish or pass on builds, including as workflow artifacts.
