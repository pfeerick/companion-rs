# companion-rs

An experiment: EdgeTX Companion's interface in Rust with
[GPUI](https://gpui.rs), without Qt.

> [!WARNING]
> **Don't share builds of this app.** You can build and run it yourself, but a
> build combines GPLv2 code from EdgeTX with Apache 2.0 crates such as GPUI. The
> FSF considers those licences incompatible. See [Licence](#licence).

The app runs the real TX16S firmware in a simulator, next to a table of the
selected model's mixes. **Send to radio** saves your edits to the simulated SD
card and restarts the radio with them. Mixes changed on the radio show up in the
table.

Only mixes can be edited so far. The simulator has the radio's sticks, switches,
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

The simulated SD card is kept in `companion-rs/tx16s` in the system's temporary
folder. Set `COMPANION_SD_CARD` to use another folder. The firmware writes to
it, so never point it at your only backup.

## Builds

Nothing builds automatically. To check a change, run it on your own computer:

    cargo test --release
    cargo run --release

The **Build** workflow covers all six targets when started by hand from the
Actions tab. It only tests: it doesn't package or upload the app, because
[builds can't be shared](#licence).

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
