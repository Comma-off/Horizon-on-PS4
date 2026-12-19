//! Draws the launcher's pages as PNGs: `home_preview <game folder> <output folder>`.

use horizon_ps4::home::{Home, canvas, draw_page};
use horizon_ps4::setup::first_start::Key::{self, Back, Confirm, Down};
use std::path::{Path, PathBuf};

fn main() {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let (game, out) = (args.next().expect("game folder"), args.next().expect("output folder"));
    let mut c = canvas::Canvas::default();
    let mut home = Home::new(&game, None, true);
    let steps: [(&str, &[Key]); 3] = [
        ("home", &[]),
        ("mods", &[Down, Confirm]),
        ("account", &[Back, Down, Confirm]),
    ];
    for (name, keys) in steps {
        for key in keys {
            home.press(*key);
        }
        home.draw(&mut c);
        save(&out.join(format!("{name}.png")), &c);
    }
    let code = [
        "1. On your phone or PC, open this page:",
        "      microsoft.com/link",
        "",
        "2. Type this code:",
        "      ABCD1234",
        "",
        "3. Sign in with the account that owns Minecraft: Java Edition.",
        "",
        "Circle: stay signed out",
    ];
    draw_page(&mut c, "Sign in with Microsoft", &code);
    save(&out.join("code.png"), &c);
}

fn save(path: &Path, c: &canvas::Canvas) {
    let file = std::fs::File::create(path).expect("output file");
    let mut png = png::Encoder::new(file, canvas::WIDTH as u32, canvas::HEIGHT as u32);
    png.set_color(png::ColorType::Rgb);
    let rgb: Vec<u8> = c.pixels.iter().flat_map(|p| p.to_be_bytes()[1..].to_vec()).collect();
    png.write_header().and_then(|mut w| w.write_image_data(&rgb)).expect("PNG");
}
