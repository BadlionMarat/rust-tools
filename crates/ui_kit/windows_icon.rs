//! Shared build script for the Windows executables. No sidecar files at runtime.
use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::{ExtendedColorType, RgbaImage, imageops};
use std::{env, fs, path::PathBuf, process::Command};
use ui_kit::Product;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=../ui_kit/windows_icon.rs");
    if env::var("CARGO_CFG_TARGET_OS")? != "windows" {
        return Ok(());
    }
    let name = env::var("CARGO_PKG_NAME")?;
    let product = match name.as_str() {
        "clippress" => Product::ClipPress,
        "ultrapack" => Product::UltraPack,
        _ => unreachable!(),
    };
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let icon = product.rasterize(256);
    let source = RgbaImage::from_raw(icon.width, icon.height, icon.rgba).unwrap();
    let mut frames = Vec::new();
    for size in [16, 20, 24, 32, 40, 48, 64, 96, 128, 256] {
        let pixels = imageops::resize(&source, size, size, imageops::FilterType::Lanczos3);
        frames.push(IcoFrame::as_png(
            &pixels,
            size,
            size,
            ExtendedColorType::Rgba8,
        )?);
    }
    IcoEncoder::new(fs::File::create(dir.join("app.ico"))?).encode_images(&frames)?;
    fs::write(dir.join("app.rc"), "1 ICON \"app.ico\"\n")?;

    let compiled = compile_rc(&dir, "llvm-rc", &["/no-preprocess", "/FO", "app.res", "app.rc"])
        .or_else(|| compile_rc(&dir, "rc.exe", &["/nologo", "/fo", "app.res", "app.rc"]));

    match compiled {
        Some(Ok(())) => {
            println!(
                "cargo:rustc-link-arg-bin={name}={}",
                dir.join("app.res").display()
            );
        }
        Some(Err(err)) => return Err(err.into()),
        None => {
            println!(
                "cargo:warning=Neither llvm-rc nor rc.exe found in PATH; skipping embedded .exe icon for {name}"
            );
        }
    }
    Ok(())
}

fn compile_rc(dir: &PathBuf, tool: &str, args: &[&str]) -> Option<Result<(), String>> {
    match Command::new(tool).current_dir(dir).args(args).status() {
        Ok(status) if status.success() => Some(Ok(())),
        Ok(status) => Some(Err(format!("{tool} failed: {status}"))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => Some(Err(format!("failed to invoke {tool}: {err}"))),
    }
}
