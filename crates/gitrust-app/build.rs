//! Embeds the application icon into the Windows PE binary when targeting Windows.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/gitrust-256.png");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let Ok(out_dir) = env::var("OUT_DIR").map(PathBuf::from) else {
        return;
    };
    let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR").map(PathBuf::from) else {
        return;
    };

    let png_path = manifest_dir.join("assets").join("gitrust-256.png");
    let Ok(png) = fs::read(&png_path) else {
        println!(
            "cargo:warning=Could not read {} for Windows icon embedding",
            png_path.display()
        );
        return;
    };

    let ico_path = out_dir.join("gitrust.ico");
    let Ok(ico_bytes) = encode_png_as_ico(&png) else {
        println!("cargo:warning=Icon PNG exceeded u32 size limit");
        return;
    };
    if let Err(err) = fs::write(&ico_path, ico_bytes) {
        println!("cargo:warning=Could not write Windows icon: {err}");
        return;
    }

    let rc_path = out_dir.join("gitrust.rc");
    if let Err(err) = fs::write(&rc_path, "1 ICON \"gitrust.ico\"\n") {
        println!("cargo:warning=Could not write Windows resource script: {err}");
        return;
    }

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let compiled = if target_env == "msvc" {
        compile_msvc_resource(&rc_path, &out_dir)
    } else {
        compile_gnu_resource(&rc_path, &out_dir)
    };

    if let Some(res_path) = compiled {
        println!("cargo:rustc-link-arg-bin=gitrust={}", res_path.display());
    }
}

fn encode_png_as_ico(png: &[u8]) -> Result<Vec<u8>, std::num::TryFromIntError> {
    let size = u32::try_from(png.len())?;
    let mut ico = Vec::with_capacity(22 + png.len());
    // ICONDIR: reserved (0), type (1 = ICO), count (1).
    ico.extend_from_slice(&0u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    // ICONDIRENTRY: 256x256 (0, 0), 0 colors, reserved (0), 1 plane, 32 bpp, size, offset (22).
    ico.extend_from_slice(&[0, 0, 0, 0]);
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&32u16.to_le_bytes());
    ico.extend_from_slice(&size.to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes());
    ico.extend_from_slice(png);
    Ok(ico)
}

fn compile_msvc_resource(rc_path: &Path, out_dir: &Path) -> Option<PathBuf> {
    let rc_exe = find_windows_rc()?;
    let res_path = out_dir.join("gitrust.res");
    let status = Command::new(&rc_exe)
        .current_dir(out_dir)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_path)
        .arg(rc_path)
        .status()
        .ok()?;
    if status.success() && res_path.is_file() {
        Some(res_path)
    } else {
        println!(
            "cargo:warning=Windows resource compiler {} exited with {status}",
            rc_exe.display()
        );
        None
    }
}

fn compile_gnu_resource(rc_path: &Path, out_dir: &Path) -> Option<PathBuf> {
    let obj_path = out_dir.join("gitrust-rc.o");
    let status = Command::new("windres")
        .current_dir(out_dir)
        .arg("-O")
        .arg("coff")
        .arg("-i")
        .arg(rc_path)
        .arg("-o")
        .arg(&obj_path)
        .status()
        .ok()?;
    if status.success() && obj_path.is_file() {
        Some(obj_path)
    } else {
        None
    }
}

fn find_windows_rc() -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }

    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86") => "x86",
        _ => "x64",
    };

    let program_files_x86 = env::var_os("ProgramFiles(x86)")
        .map_or_else(|| PathBuf::from(r"C:\Program Files (x86)"), PathBuf::from);
    let kits_bin = program_files_x86
        .join("Windows Kits")
        .join("10")
        .join("bin");

    let mut versions: Vec<PathBuf> = fs::read_dir(&kits_bin)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    versions.sort();

    for version_dir in versions.into_iter().rev() {
        let candidate = version_dir.join(arch).join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    let fallback = kits_bin.join(arch).join("rc.exe");
    fallback.is_file().then_some(fallback)
}
