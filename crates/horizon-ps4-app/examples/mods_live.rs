//! The home screen's mod downloads against the real servers, without a console:
//! `mods_live <scratch game folder> <output folder> horizon|modrinth <mod ID>...` lists the mods,
//! installs those given (removes one given as `-<mod ID>`), and draws the pages as PNGs.

use horizon_game::mod_store::{ModStore, modrinth::Modrinth};
use horizon_ps4::home::{Home, canvas, store::Store};
use horizon_ps4::setup::first_start::Key::{Confirm, Down};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let game = PathBuf::from(args.next().ok_or("game folder")?);
    let out = PathBuf::from(args.next().ok_or("output folder")?);
    let source = usize::from(args.next().ok_or("horizon or modrinth")? == "modrinth");
    let store: &dyn Store = match source {
        0 => &ModStore::new(&game, horizon_ps4_app::refresh),
        _ => &Modrinth::new(&game),
    };
    let (cancel, started) = (AtomicBool::new(false), std::time::Instant::now());
    let offers = store.list(&cancel, &|_| {})?;
    println!("{} mods in {:.1} s", offers.len(), started.elapsed().as_secs_f32());
    for o in &offers {
        println!("{:24} {:>9} B {} needs {:?}", o.id, o.size, o.version, o.needs);
    }
    let mut home = Home::new(&game, None, true);
    let mut c = canvas::Canvas::default();
    for key in [Down, Confirm] {
        home.press(key);
    }
    for _ in 0..source {
        home.press(Down);
    }
    home.press(Confirm);
    home.offered(Ok(offers.clone()));
    draw(&home, &mut c, &out.join("browse.png"));
    for id in args {
        if let Some(id) = id.strip_prefix('-') {
            println!("{id} removed: {:?}", store.remove(id));
            continue;
        }
        let at = offers.iter().position(|o| o.id == id).ok_or(format!("{id} isn't offered"))?;
        home.offered(store.list(&cancel, &|_| {}));
        for _ in 0..at {
            home.press(Down);
        }
        home.press(Confirm);
        draw(&home, &mut c, &out.join(format!("{id}.png")));
        let started = std::time::Instant::now();
        let done = store.install(&id, &cancel, &|_| {});
        println!("{:.1} s", started.elapsed().as_secs_f32());
        println!("{id}: {done:?}");
        home.was_installed(done);
        draw(&home, &mut c, &out.join(format!("{id}-installed.png")));
    }
    home.offered(store.list(&cancel, &|_| {}));
    draw(&home, &mut c, &out.join("browse-after.png"));
    home = Home::new(&game, None, true);
    for key in [Down, Confirm] {
        home.press(key);
    }
    draw(&home, &mut c, &out.join("mods.png"));
    Ok(())
}

fn draw(home: &Home, c: &mut canvas::Canvas, path: &Path) {
    home.draw(c);
    let file = std::fs::File::create(path).expect("output file");
    let mut png = png::Encoder::new(file, canvas::WIDTH as u32, canvas::HEIGHT as u32);
    png.set_color(png::ColorType::Rgb);
    let rgb: Vec<u8> = c.pixels.iter().flat_map(|p| p.to_be_bytes()[1..].to_vec()).collect();
    png.write_header().and_then(|mut w| w.write_image_data(&rgb)).expect("PNG");
}
