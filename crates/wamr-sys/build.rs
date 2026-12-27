use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// The Windows fixes EdgeTX carries, plus our own, are applied to a copy,
/// so that the submodule stays clean.
fn patched_source(source: &Path, patches: &Path, out: &Path, arch: &str) -> PathBuf {
    let copy = out.join("wamr-src");
    if copy.exists() {
        fs::remove_dir_all(&copy).expect("remove the old WAMR copy");
    }
    for dir in ["core", "build-scripts"] {
        copy_dir(&source.join(dir), &copy.join(dir)).expect("copy the WAMR source");
    }
    for file in ["CMakeLists.txt", "LICENSE"] {
        fs::copy(source.join(file), copy.join(file)).expect("copy a WAMR file");
    }
    let mut names = vec![
        "wamr-fix-win-backslash-comments.patch",
        "wamr-fix-win-handle-filepath-drive.patch",
        // File reads and writes could call a null completion routine, or free
        // memory that Windows still wrote to. Both crashed it on arm64.
        "wamr-fix-win-file-io.patch",
    ];
    if arch == "aarch64" {
        // Assembles invokeNative with clang rather than MASM, and passes native
        // call arguments the way the Arm calling convention expects.
        names.push("wamr-fix-win-arm64.patch");
    }
    for patch in names {
        // Without its own repository, git would resolve paths against the
        // enclosing checkout and silently skip the patch.
        let status = Command::new("git")
            .args(["apply", "--ignore-whitespace"])
            .arg(patches.join(patch))
            .env("GIT_CEILING_DIRECTORIES", out)
            .current_dir(&copy)
            .status()
            .expect("run git apply");
        assert!(status.success(), "{patch} did not apply");
    }
    copy
}

/// WAMR's WASI sources don't compile with MSVC's `cl`, so build them with clang
/// and Ninja as EdgeTX does. The copies that ship with Visual Studio come first:
/// its C++ headers refuse a clang older than the one it was released with.
fn use_clang(config: &mut cmake::Config, target: &str) {
    let visual_studio = cc::windows_registry::find_tool(target, "cl.exe").and_then(|cl| {
        cl.path()
            .ancestors()
            .find(|dir| dir.ends_with("VC"))
            .and_then(Path::parent)
            .map(Path::to_path_buf)
    });
    let llvm = if env::var("HOST").unwrap().starts_with("aarch64") {
        "VC/Tools/Llvm/ARM64/bin"
    } else {
        "VC/Tools/Llvm/x64/bin"
    };
    let tool = |dir: &str, name: &str| {
        visual_studio
            .as_ref()
            .map(|root| root.join(dir).join(format!("{name}.exe")))
            .filter(|path| path.exists())
            .map_or_else(
                || name.to_owned(),
                // CMake reads a backslash as an escape.
                |path| path.display().to_string().replace('\\', "/"),
            )
    };
    let ninja = "Common7/IDE/CommonExtensions/Microsoft/CMake/Ninja";
    config
        .generator("Ninja")
        .define("CMAKE_MAKE_PROGRAM", tool(ninja, "ninja"));
    for (language, compiler) in [("C", "clang"), ("CXX", "clang++"), ("ASM", "clang")] {
        config
            .define(format!("CMAKE_{language}_COMPILER"), tool(llvm, compiler))
            .define(format!("CMAKE_{language}_COMPILER_TARGET"), target)
            // Otherwise the cmake crate passes flags meant for `cl`.
            .define(format!("CMAKE_{language}_FLAGS"), "");
    }
}

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    let source = manifest.join("../../third_party/wamr");
    assert!(
        source.join("CMakeLists.txt").exists(),
        "WAMR is missing: run `git submodule update --init`"
    );
    println!("cargo:rerun-if-changed=cmake");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../third_party/wamr/core/version.h");

    let source = if os == "windows" {
        patched_source(&source, &manifest.join("cmake/patches"), &out, &arch)
    } else {
        source.canonicalize().unwrap()
    };

    let target = match arch.as_str() {
        "x86_64" => "X86_64",
        "aarch64" => "AARCH64",
        other => panic!("unsupported architecture {other}"),
    };
    let mut config = cmake::Config::new("cmake");
    config
        .define("WAMR_SOURCE_DIR", &source)
        .define("WAMR_BUILD_TARGET", target)
        // An unoptimised interpreter is too slow to run the firmware.
        .profile("Release")
        .build_target("vmlib");
    if os == "windows" {
        use_clang(&mut config, &env::var("TARGET").unwrap());
    }
    if os == "macos" {
        config.define(
            "CMAKE_OSX_ARCHITECTURES",
            if arch == "aarch64" { "arm64" } else { "x86_64" },
        );
    }
    let built = config.build();

    println!(
        "cargo:rustc-link-search=native={}",
        built.join("build/out").display()
    );
    println!("cargo:rustc-link-lib=static=iwasm");
    if os == "windows" {
        for lib in ["ws2_32", "ntdll", "bcrypt", "advapi32"] {
            println!("cargo:rustc-link-lib={lib}");
        }
    }
}
