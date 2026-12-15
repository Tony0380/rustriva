fn main() {
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows::embed_icon().expect("could not embed the Windows application icon");
    }
}

#[cfg(windows)]
mod windows {
    use image::{
        ExtendedColorType, ImageBuffer, Rgba, RgbaImage,
        codecs::ico::{IcoEncoder, IcoFrame},
        imageops::{FilterType, resize},
    };
    use std::{env, error::Error, fs, path::PathBuf, process::Command};

    const ARTWORK: &str = "../../assets/rustriva.png";
    const SIZES: [u32; 14] = [16, 20, 24, 28, 32, 36, 40, 44, 48, 56, 64, 96, 128, 256];
    const ALPHA_FLOOR: u8 = 8;

    pub fn embed_icon() -> Result<(), Box<dyn Error>> {
        println!("cargo:rerun-if-changed=build.rs");
        println!("cargo:rerun-if-changed={ARTWORK}");

        let output = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing OUT_DIR")?);
        let artwork = image::open(ARTWORK)?.into_rgba8();
        let master = icon_master(&artwork).ok_or("application icon has no visible pixels")?;
        let frames = SIZES
            .into_iter()
            .map(|size| {
                let canvas = icon_frame(&master, size);
                IcoFrame::as_png(canvas.as_raw(), size, size, ExtendedColorType::Rgba8)
            })
            .collect::<Result<Vec<_>, _>>()?;
        IcoEncoder::new(fs::File::create(output.join("rustriva.ico"))?).encode_images(&frames)?;
        fs::write(output.join("rustriva.rc"), "1 ICON \"rustriva.ico\"\n")?;

        let arch = env::var("CARGO_CFG_TARGET_ARCH")?;
        let sdk = find_msvc_tools::find_windows_sdk(&arch).ok_or("Windows SDK is required")?;
        let rc = sdk
            .path()
            .map(|dir| dir.join("rc.exe"))
            .find(|path| path.is_file())
            .ok_or("Windows SDK resource compiler is required")?;
        let status = Command::new(rc)
            .current_dir(&output)
            .args(["/nologo", "/fo", "rustriva.res", "rustriva.rc"])
            .status()?;
        if !status.success() {
            return Err("Windows resource compiler failed".into());
        }
        println!(
            "cargo:rustc-link-arg-bin=rustriva={}",
            output.join("rustriva.res").display()
        );
        Ok(())
    }

    type PremultipliedImage = ImageBuffer<Rgba<f32>, Vec<f32>>;

    fn icon_master(artwork: &RgbaImage) -> Option<PremultipliedImage> {
        let (mut left, mut top) = artwork.dimensions();
        let (mut right, mut bottom) = (0, 0);
        for (x, y, pixel) in artwork.enumerate_pixels() {
            if pixel[3] >= ALPHA_FLOOR {
                left = left.min(x);
                top = top.min(y);
                right = right.max(x + 1);
                bottom = bottom.max(y + 1);
            }
        }
        if left >= right || top >= bottom {
            return None;
        }
        let width = right - left;
        let height = bottom - top;
        // Keep the relative inset constant, including subpixel padding at 16 px.
        let side = (width.max(height) * 100).div_ceil(96);
        let (x_offset, y_offset) = ((side - width) / 2, (side - height) / 2);
        let mut master = PremultipliedImage::new(side, side);
        for y in 0..height {
            for x in 0..width {
                let [r, g, b, a] = artwork.get_pixel(left + x, top + y).0;
                if a >= ALPHA_FLOOR {
                    let alpha = f32::from(a) / 255.0;
                    let [r, g, b] = [r, g, b].map(|channel| f32::from(channel) / 255.0 * alpha);
                    master.put_pixel(x + x_offset, y + y_offset, Rgba([r, g, b, alpha]));
                }
            }
        }
        Some(master)
    }

    fn icon_frame(artwork: &PremultipliedImage, size: u32) -> RgbaImage {
        // Premultiplication prevents the color of transparent pixels from tinting the edges.
        let scaled = resize(artwork, size, size, FilterType::Lanczos3);
        RgbaImage::from_fn(size, size, |x, y| {
            let Rgba([r, g, b, alpha]) = *scaled.get_pixel(x, y);
            let byte = |channel: f32| (channel.clamp(0.0, 1.0) * 255.0).round() as u8;
            let a = byte(alpha);
            if a == 0 {
                Rgba([0, 0, 0, 0])
            } else {
                let [r, g, b] = [r, g, b].map(|channel| byte(channel / alpha));
                Rgba([r, g, b, a])
            }
        })
    }
}
