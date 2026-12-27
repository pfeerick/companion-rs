# Builds WAMR as a static library with the options the EdgeTX simulator
# modules need. Keep these in step with cmake/FetchWamr.cmake in EdgeTX.
cmake_minimum_required(VERSION 3.14)
project(wamr_companion LANGUAGES C CXX)

if(NOT DEFINED WAMR_SOURCE_DIR)
  message(FATAL_ERROR "WAMR_SOURCE_DIR is required")
endif()

set(WAMR_BUILD_INTERP 1)
set(WAMR_BUILD_FAST_INTERP 0)
set(WAMR_BUILD_AOT 0)
set(WAMR_BUILD_JIT 0)
set(WAMR_BUILD_LIBC_BUILTIN 1)
set(WAMR_BUILD_LIBC_WASI 1)
set(WAMR_BUILD_LIB_WASI_THREADS 1)
set(WAMR_BUILD_SHARED_MEMORY 1)
set(WAMR_BUILD_BULK_MEMORY 1)
set(WAMR_BUILD_REF_TYPES 1)
set(WAMR_BUILD_SIMD 0)
set(WAMR_BUILD_EXCE_HANDLING 1)
set(WAMR_DISABLE_HW_BOUND_CHECK 1)

set(BUILD_SHARED_LIBS OFF)
set(WAMR_BUILD_SHARED OFF)
set(WAMR_BUILD_STATIC ON)

add_subdirectory(${WAMR_SOURCE_DIR} wamr)

if(WIN32)
  # WAMR's headers default to dllimport/dllexport; we link statically.
  target_compile_definitions(vmlib PUBLIC
    WASM_RUNTIME_API_EXTERN=
    WASM_API_EXTERN=
  )
endif()

set_target_properties(vmlib PROPERTIES
  ARCHIVE_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/out"
  ARCHIVE_OUTPUT_DIRECTORY_RELEASE "${CMAKE_BINARY_DIR}/out"
  ARCHIVE_OUTPUT_DIRECTORY_RELWITHDEBINFO "${CMAKE_BINARY_DIR}/out"
  ARCHIVE_OUTPUT_DIRECTORY_DEBUG "${CMAKE_BINARY_DIR}/out"
)
