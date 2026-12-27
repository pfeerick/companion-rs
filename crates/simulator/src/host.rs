//! The functions the firmware imports from its host. They run on the
//! firmware's threads and must not call back into the module.

use std::{
    ffi::{CStr, c_char, c_void},
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicI16, Ordering},
        mpsc,
    },
};

use wamr_sys::*;

use crate::{Command, Frame};

const MAX_ANALOGS: usize = 32;
/// The middle of the firmware's 12-bit analog range.
const ANALOG_CENTRE: i16 = 2048;
const MAX_TRACE: usize = 64 * 1024;

pub(crate) struct Shared {
    analogs: [AtomicI16; MAX_ANALOGS],
    lcd_pending: AtomicBool,
    commands: Mutex<mpsc::Sender<Command>>,
    frame: Mutex<Option<Frame>>,
    channels: Mutex<Vec<i16>>,
    trace: Mutex<String>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub fn new(commands: mpsc::Sender<Command>) -> Self {
        Self {
            analogs: std::array::from_fn(|_| AtomicI16::new(ANALOG_CENTRE)),
            lcd_pending: AtomicBool::new(false),
            commands: Mutex::new(commands),
            frame: Mutex::new(None),
            channels: Mutex::new(Vec::new()),
            trace: Mutex::new(String::new()),
        }
    }

    pub fn set_analog(&self, index: usize, value: i16) {
        if let Some(analog) = self.analogs.get(index) {
            let raw = ANALOG_CENTRE + value.clamp(-1024, 1024) * 2;
            analog.store(raw, Ordering::Relaxed);
        }
    }

    pub fn frame_after(&self, after: u64) -> Option<Frame> {
        lock(&self.frame)
            .as_ref()
            .filter(|f| f.sequence > after)
            .cloned()
    }

    pub fn publish_frame(&self, width: u32, height: u32, pixels: Vec<u16>) {
        let mut frame = lock(&self.frame);
        let sequence = frame.as_ref().map_or(1, |f| f.sequence + 1);
        *frame = Some(Frame {
            width,
            height,
            pixels,
            sequence,
        });
    }

    pub fn channels(&self) -> Vec<i16> {
        lock(&self.channels).clone()
    }

    pub fn publish_channels(&self, values: Vec<i16>) {
        *lock(&self.channels) = values;
    }

    pub fn take_trace(&self) -> String {
        std::mem::take(&mut lock(&self.trace))
    }

    /// Call before reading the screen, so that a change made while reading
    /// asks for another read.
    pub fn lcd_taken(&self) {
        self.lcd_pending.store(false, Ordering::Release);
    }

    fn lcd_ready(&self) {
        if !self.lcd_pending.swap(true, Ordering::AcqRel) {
            let _ = lock(&self.commands).send(Command::LcdReady);
        }
    }

    pub fn push_trace(&self, text: &str) {
        let mut trace = lock(&self.trace);
        if trace.len() + text.len() > MAX_TRACE {
            trace.clear();
        }
        trace.push_str(text);
    }
}

/// # Safety
/// `env` comes from WAMR, and the instance's custom data is null or a
/// `Shared` that outlives the instance (see `runtime::Module`).
unsafe fn shared<'a>(env: wasm_exec_env_t) -> Option<&'a Shared> {
    unsafe {
        let data = wasm_runtime_get_custom_data(wasm_runtime_get_module_inst(env));
        data.cast::<Shared>().as_ref()
    }
}

unsafe extern "C" fn get_analog(env: wasm_exec_env_t, index: i32) -> i32 {
    unsafe { shared(env) }
        .and_then(|s| s.analogs.get(index as usize))
        .map_or(0, |a| a.load(Ordering::Relaxed).into())
}

unsafe extern "C" fn trace(env: wasm_exec_env_t, text: *const c_char) {
    if let (Some(shared), false) = (unsafe { shared(env) }, text.is_null()) {
        shared.push_trace(&unsafe { CStr::from_ptr(text) }.to_string_lossy());
    }
}

unsafe extern "C" fn lcd_notify(env: wasm_exec_env_t) {
    if let Some(shared) = unsafe { shared(env) } {
        shared.lcd_ready();
    }
}

// Sound and the auxiliary serial ports are not connected yet.
unsafe extern "C" fn queue_audio(_: wasm_exec_env_t, _: *const u8, _: u32) {}
unsafe extern "C" fn serial_start(_: wasm_exec_env_t, _: u32, _: u32, _: u32) {}
unsafe extern "C" fn serial_stop(_: wasm_exec_env_t, _: u32) {}
unsafe extern "C" fn serial_baudrate(_: wasm_exec_env_t, _: u32, _: u32) {}
unsafe extern "C" fn serial_send(_: wasm_exec_env_t, _: u32, _: *const u8, _: u32) {}

/// The import table. WAMR keeps a pointer to it, so it must stay allocated
/// while the runtime is initialised.
pub(crate) fn natives() -> Vec<NativeSymbol> {
    let entry =
        |symbol: &'static CStr, func_ptr: *mut c_void, signature: &'static CStr| NativeSymbol {
            symbol: symbol.as_ptr(),
            func_ptr,
            signature: signature.as_ptr(),
            attachment: std::ptr::null_mut(),
        };
    vec![
        entry(c"simuGetAnalog", get_analog as *mut c_void, c"(i)i"),
        entry(c"simuQueueAudio", queue_audio as *mut c_void, c"(*~)"),
        entry(c"simuTrace", trace as *mut c_void, c"($)"),
        entry(c"simuLcdNotify", lcd_notify as *mut c_void, c"()"),
        entry(c"simuAuxSerialStart", serial_start as *mut c_void, c"(iii)"),
        entry(c"simuAuxSerialStop", serial_stop as *mut c_void, c"(i)"),
        entry(
            c"simuAuxSerialSetBaudrate",
            serial_baudrate as *mut c_void,
            c"(ii)",
        ),
        entry(
            c"simuAuxSerialSendBuffer",
            serial_send as *mut c_void,
            c"(i*~)",
        ),
    ]
}
