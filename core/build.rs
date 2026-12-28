// SPDX-License-Identifier: MIT
//! Prepare the notification icon from the same artwork used by Tauri.
//! Neither the terminal nor the background service needs a runtime PNG decoder.
use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=../desktop/icons/icon.png");
    let image = include_bytes!("../desktop/icons/icon.png");
    let mut png = png::Decoder::new(image.as_slice()).read_info().unwrap();
    let mut pixels = vec![0; png.output_buffer_size()];
    let info = png.next_frame(&mut pixels).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgba);
    assert_eq!(info.bit_depth, png::BitDepth::Eight);
    assert_eq!((info.width, info.height), (256, 256));
    let mut rgba = Vec::with_capacity(64 * 64 * 4);
    // Average premultiplied colors to preserve the transparent rounded edges,
    // then return straight alpha for the freedesktop (iiibiiay) representation.
    for y in (0..256).step_by(4) {
        for x in (0..256).step_by(4) {
            let mut rgb = [0u32; 3];
            let mut sum = 0;
            for row in y..y + 4 {
                for col in x..x + 4 {
                    let index = 4 * (row * 256 + col);
                    let alpha = u32::from(pixels[index + 3]);
                    sum += alpha;
                    for c in 0..3 {
                        rgb[c] += u32::from(pixels[index + c]) * alpha;
                    }
                }
            }
            rgba.extend(rgb.map(|v| ((v + sum / 2) / sum.max(1)) as u8));
            rgba.push(((sum + 8) / 16) as u8);
        }
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("notification.rgba"), rgba).unwrap();
    println!("cargo:rerun-if-changed=../locales/en.json");
    let catalog: std::collections::BTreeMap<String, String> =
        serde_json::from_str(include_str!("../locales/en.json")).unwrap();
    let mut lookup = String::from("fn lookup(s:&str)->Option<&'static str>{match s{\n");
    let mut format = String::from("#[macro_export] macro_rules! trf {\n");
    for (key, english) in catalog {
        assert!(!english.is_empty());
        lookup.push_str(&format!("{key:?}=>Some({english:?}),\n"));
        // Rust format strings are checked at compile time in both languages.
        if key.contains('{') && !key.contains("{0}") {
            format.push_str(&format!("({key:?} $($args:tt)*)=>{{if $crate::i18n::english(){{format!({english:?} $($args)*)}}else{{format!({key:?} $($args)*)}}}};\n"));
        }
    }
    lookup.push_str("_=>None}}");
    format.push('}');
    fs::write(out.join("catalog.rs"), lookup + &format).unwrap();
}
