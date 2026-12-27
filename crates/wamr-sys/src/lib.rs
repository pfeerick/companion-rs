//! The part of WAMR's C API that the simulator host uses. See `wasm_export.h`.
#![allow(non_camel_case_types)]

use std::ffi::{c_char, c_int, c_void};

pub type wasm_module_t = *mut c_void;
pub type wasm_module_inst_t = *mut c_void;
pub type wasm_exec_env_t = *mut c_void;
pub type wasm_function_inst_t = *mut c_void;

#[repr(C)]
pub struct NativeSymbol {
    pub symbol: *const c_char,
    pub func_ptr: *mut c_void,
    pub signature: *const c_char,
    pub attachment: *mut c_void,
}

pub const WASM_LOG_LEVEL_WARNING: c_int = 2;

unsafe extern "C" {
    pub fn wasm_runtime_init() -> bool;
    pub fn wasm_runtime_destroy();
    pub fn wasm_runtime_set_log_level(level: c_int);
    pub fn wasm_runtime_register_natives(
        module_name: *const c_char,
        symbols: *mut NativeSymbol,
        count: u32,
    ) -> bool;
    pub fn wasm_runtime_load(
        buf: *mut u8,
        size: u32,
        error_buf: *mut c_char,
        error_buf_size: u32,
    ) -> wasm_module_t;
    pub fn wasm_runtime_unload(module: wasm_module_t);
    pub fn wasm_runtime_set_wasi_args(
        module: wasm_module_t,
        dir_list: *mut *const c_char,
        dir_count: u32,
        map_dir_list: *mut *const c_char,
        map_dir_count: u32,
        env: *mut *const c_char,
        env_count: u32,
        argv: *mut *mut c_char,
        argc: c_int,
    );
    pub fn wasm_runtime_instantiate(
        module: wasm_module_t,
        stack_size: u32,
        heap_size: u32,
        error_buf: *mut c_char,
        error_buf_size: u32,
    ) -> wasm_module_inst_t;
    pub fn wasm_runtime_deinstantiate(inst: wasm_module_inst_t);
    pub fn wasm_runtime_create_exec_env(
        inst: wasm_module_inst_t,
        stack_size: u32,
    ) -> wasm_exec_env_t;
    pub fn wasm_runtime_destroy_exec_env(env: wasm_exec_env_t);
    pub fn wasm_runtime_lookup_function(
        inst: wasm_module_inst_t,
        name: *const c_char,
    ) -> wasm_function_inst_t;
    pub fn wasm_runtime_call_wasm(
        env: wasm_exec_env_t,
        function: wasm_function_inst_t,
        argc: u32,
        argv: *mut u32,
    ) -> bool;
    pub fn wasm_runtime_get_exception(inst: wasm_module_inst_t) -> *const c_char;
    pub fn wasm_runtime_set_custom_data(inst: wasm_module_inst_t, data: *mut c_void);
    pub fn wasm_runtime_get_custom_data(inst: wasm_module_inst_t) -> *mut c_void;
    pub fn wasm_runtime_get_module_inst(env: wasm_exec_env_t) -> wasm_module_inst_t;
    pub fn wasm_runtime_addr_app_to_native(inst: wasm_module_inst_t, offset: u64) -> *mut c_void;
}
