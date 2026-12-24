use std::{env, fs, path::PathBuf};

use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::{imageops::FilterType, ExtendedColorType};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    const LOGO: &str = "../../assets/logo.png";
    println!("cargo:rerun-if-changed={LOGO}");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let logo = image::open(LOGO)?;
    assert_eq!(logo.width(), logo.height(), "Expected a square logo");

    // Generate all Windows DPI variants and the in-app textures from one master.
    let mut frames = Vec::new();
    for size in [16, 20, 24, 32, 40, 48, 64, 96, 128, 256] {
        let pixels = logo
            .resize_exact(size, size, FilterType::Lanczos3)
            .into_rgba8()
            .into_raw();
        if matches!(size, 32 | 64) {
            fs::write(out.join(format!("logo-{size}.rgba")), &pixels)?;
        }
        frames.push(IcoFrame::as_png(&pixels, size, size, ExtendedColorType::Rgba8)?);
    }
    let icon = out.join("DualAudioSync.ico");
    IcoEncoder::new(fs::File::create(&icon)?).encode_images(&frames)?;
    for (binary, description) in [
        ("dual-audio-sync", "DualAudio Sync"),
        ("dual-audio-cli", "DualAudio Sync CLI"),
    ] {
        winresource::WindowsResource::new()
            .set_icon(&icon.to_string_lossy().replace('\\', "/"))
            .set("ProductName", "DualAudio Sync")
            .set("FileDescription", description)
            .set("OriginalFilename", &format!("{binary}.exe"))
            .compile_for(binary)?;
    }
    Ok(())
}
