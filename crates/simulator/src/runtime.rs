//! The host thread: owns the WAMR runtime and makes every call into the module.

use std::{
    ffi::{CStr, CString, c_char},
    path::Path,
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};

use wamr_sys::*;

use crate::{
    Command, Error,
    host::{self, Shared},
};

const STACK_SIZE: u32 = 256 * 1024;
const HEAP_SIZE: u32 = 16 * 1024 * 1024;
const MAX_CHANNELS: u32 = 32;
const OUTPUT_INTERVAL: Duration = Duration::from_millis(50);

/// WAMR's runtime state is global, so only one simulator can run at a time.
static IN_USE: AtomicBool = AtomicBool::new(false);

struct Runtime {
    _natives: Vec<NativeSymbol>,
}

impl Runtime {
    fn new() -> Result<Self, Error> {
        if IN_USE.swap(true, Ordering::AcqRel) {
            return Err(Error::AlreadyRunning);
        }
        let mut natives = host::natives();
        unsafe {
            if !wasm_runtime_init() {
                IN_USE.store(false, Ordering::Release);
                return Err(Error::Runtime("WAMR did not initialise".into()));
            }
            wasm_runtime_set_log_level(WASM_LOG_LEVEL_WARNING);
            wasm_runtime_register_natives(
                c"env".as_ptr(),
                natives.as_mut_ptr(),
                natives.len() as u32,
            );
        }
        Ok(Self { _natives: natives })
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe { wasm_runtime_destroy() };
        IN_USE.store(false, Ordering::Release);
    }
}

/// A loaded module. Fields are raw because each depends on the one before;
/// `Drop` releases them in reverse.
struct Module<'a> {
    module: wasm_module_t,
    inst: wasm_module_inst_t,
    env: wasm_exec_env_t,
    // WAMR modifies the binary in place and refers to it until unload.
    _binary: Vec<u8>,
    _shared: &'a Shared,
    _runtime: &'a Runtime,
}

impl<'a> Module<'a> {
    fn load(
        runtime: &'a Runtime,
        shared: &'a Shared,
        mut binary: Vec<u8>,
        sd_card: &str,
    ) -> Result<Self, Error> {
        let mut message = [0 as c_char; 128];
        let size = message.len() as u32;
        let module = unsafe {
            wasm_runtime_load(
                binary.as_mut_ptr(),
                binary.len() as u32,
                message.as_mut_ptr(),
                size,
            )
        };
        if module.is_null() {
            return Err(failure("load", message.as_ptr()));
        }
        let mut this = Self {
            module,
            inst: ptr::null_mut(),
            env: ptr::null_mut(),
            _binary: binary,
            _shared: shared,
            _runtime: runtime,
        };

        // The firmware may only reach the folders listed here. WAMR stores the
        // pointers and reads them while instantiating.
        let dir = CString::new(sd_card).map_err(|e| Error::Runtime(e.to_string()))?;
        let mut dirs = [dir.as_ptr()];
        unsafe {
            wasm_runtime_set_wasi_args(
                module,
                dirs.as_mut_ptr(),
                1,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                0,
            );
            this.inst =
                wasm_runtime_instantiate(module, STACK_SIZE, HEAP_SIZE, message.as_mut_ptr(), size);
            if this.inst.is_null() {
                return Err(failure("instantiate", message.as_ptr()));
            }
            wasm_runtime_set_custom_data(this.inst, ptr::from_ref(shared).cast_mut().cast());
            this.env = wasm_runtime_create_exec_env(this.inst, STACK_SIZE);
        }
        if this.env.is_null() {
            return Err(Error::Runtime("no execution environment".into()));
        }
        Ok(this)
    }

    /// Calls an export that takes and returns 32-bit integers.
    fn call(&self, name: &CStr, args: &[u32]) -> Result<u32, Error> {
        let mut argv = [0u32; 4];
        argv[..args.len()].copy_from_slice(args);
        unsafe {
            let function = wasm_runtime_lookup_function(self.inst, name.as_ptr());
            if function.is_null() {
                return Err(Error::Runtime(format!("the module has no {name:?}")));
            }
            if !wasm_runtime_call_wasm(self.env, function, args.len() as u32, argv.as_mut_ptr()) {
                return Err(failure(
                    &name.to_string_lossy(),
                    wasm_runtime_get_exception(self.inst),
                ));
            }
        }
        Ok(argv[0])
    }

    fn alloc(&self, len: u32) -> Result<u32, Error> {
        match self.call(c"malloc", &[len])? {
            0 => Err(Error::Runtime("the module is out of memory".into())),
            address => Ok(address),
        }
    }

    /// `address..address + len` must be a block from `alloc`.
    fn read(&self, address: u32, len: u32) -> Vec<u8> {
        let mut bytes = vec![0; len as usize];
        unsafe {
            let from = wasm_runtime_addr_app_to_native(self.inst, address.into());
            if !from.is_null() {
                ptr::copy_nonoverlapping(from.cast(), bytes.as_mut_ptr(), bytes.len());
            }
        }
        bytes
    }

    fn alloc_str(&self, text: &str) -> Result<u32, Error> {
        let bytes = CString::new(text).map_err(|e| Error::Runtime(e.to_string()))?;
        let bytes = bytes.as_bytes_with_nul();
        let address = self.alloc(bytes.len() as u32)?;
        unsafe {
            let to = wasm_runtime_addr_app_to_native(self.inst, address.into());
            if !to.is_null() {
                ptr::copy_nonoverlapping(bytes.as_ptr(), to.cast(), bytes.len());
            }
        }
        Ok(address)
    }
}

impl Drop for Module<'_> {
    fn drop(&mut self) {
        unsafe {
            if !self.env.is_null() {
                wasm_runtime_destroy_exec_env(self.env);
            }
            if !self.inst.is_null() {
                wasm_runtime_deinstantiate(self.inst);
            }
            wasm_runtime_unload(self.module);
        }
    }
}

fn failure(action: &str, message: *const c_char) -> Error {
    let message = if message.is_null() {
        "unknown error".into()
    } else {
        unsafe { CStr::from_ptr(message) }.to_string_lossy()
    };
    Error::Runtime(format!("{action}: {message}"))
}

struct Radio<'a> {
    module: Module<'a>,
    shared: &'a Shared,
    width: u32,
    height: u32,
    lcd: u32,
    channels: u32,
}

impl<'a> Radio<'a> {
    fn boot(module: Module<'a>, shared: &'a Shared, sd_card: &str) -> Result<Self, Error> {
        module.call(c"simuInit", &[])?;
        let width = module.call(c"simuLcdGetWidth", &[])?;
        let height = module.call(c"simuLcdGetHeight", &[])?;
        let depth = module.call(c"simuLcdGetDepth", &[])?;
        if depth != 16 {
            return Err(Error::Runtime(format!(
                "only colour screens are supported so far, not {depth}-bit"
            )));
        }
        let lcd = module.alloc(width * height * 2)?;
        let channels = module.alloc(MAX_CHANNELS * 2)?;

        let path = module.alloc_str(sd_card)?;
        module.call(c"simuFatfsSetPaths", &[path, path])?;
        module.call(c"free", &[path])?;
        if !Path::new(sd_card).join("RADIO/radio.yml").exists() {
            // An empty card would otherwise stop at a "bad radio data" alert.
            module.call(c"simuCreateDefaults", &[])?;
        }
        // Skip the splash screen and start-up checks; the clock runs in UTC.
        module.call(c"simuStart", &[0, 0])?;
        Ok(Self {
            module,
            shared,
            width,
            height,
            lcd,
            channels,
        })
    }

    fn handle(&self, command: Command) -> Result<(), Error> {
        let module = &self.module;
        match command {
            Command::Key(key, down) => {
                module.call(c"simuSetKey", &[key as u32, down.into()])?;
            }
            Command::Switch(index, position) => {
                module.call(c"simuSetSwitch", &[index.into(), position as i32 as u32])?;
            }
            Command::TouchDown(x, y) => {
                module.call(c"simuTouchDown", &[x as i32 as u32, y as i32 as u32])?;
            }
            Command::TouchUp => {
                module.call(c"simuTouchUp", &[])?;
            }
            Command::Rotary(steps) => {
                module.call(c"simuRotaryEncoderEvent", &[steps as u32])?;
            }
            Command::LcdReady => {
                self.shared.lcd_taken();
                let size = self.width * self.height * 2;
                module.call(c"simuLcdCopy", &[self.lcd, size])?;
                let pixels = to_u16(&module.read(self.lcd, size));
                // The firmware waits for this before it draws again.
                module.call(c"simuLcdFlushed", &[])?;
                self.shared.publish_frame(self.width, self.height, pixels);
            }
            Command::Stop => {}
        }
        Ok(())
    }

    fn update_channels(&self) -> Result<(), Error> {
        let count = self
            .module
            .call(c"simuCopyChannelOutputs", &[self.channels, MAX_CHANNELS])?
            .min(MAX_CHANNELS);
        let bytes = self.module.read(self.channels, count * 2);
        self.shared
            .publish_channels(to_u16(&bytes).into_iter().map(|v| v as i16).collect());
        Ok(())
    }

    fn run(&self, commands: &Receiver<Command>) -> Result<(), Error> {
        let mut next_update = Instant::now();
        loop {
            match commands.recv_timeout(next_update.saturating_duration_since(Instant::now())) {
                Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Ok(command) => self.handle(command)?,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if Instant::now() >= next_update {
                self.update_channels()?;
                next_update = Instant::now() + OUTPUT_INTERVAL;
            }
        }
    }
}

/// WebAssembly memory is little-endian.
fn to_u16(bytes: &[u8]) -> Vec<u16> {
    let (pairs, _) = bytes.as_chunks::<2>();
    pairs.iter().map(|&pair| u16::from_le_bytes(pair)).collect()
}

pub(crate) fn run(
    binary: Vec<u8>,
    sd_card: &Path,
    shared: &Shared,
    commands: Receiver<Command>,
    started: Sender<Result<(), Error>>,
) {
    let result = (|| {
        let sd_card = sd_card
            .to_str()
            .ok_or_else(|| Error::Runtime("the SD card path is not valid Unicode".into()))?;
        let runtime = Runtime::new()?;
        let module = Module::load(&runtime, shared, binary, sd_card)?;
        let radio = Radio::boot(module, shared, sd_card)?;
        let _ = started.send(Ok(()));
        let result = radio.run(&commands);
        // Joins the firmware's threads, which must end before the module goes.
        let stopped = radio.module.call(c"simuStop", &[]).map(drop);
        if let Err(error) = result.and(stopped) {
            shared.push_trace(&format!("simulator stopped: {error}\n"));
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = started.send(Err(error));
    }
}
