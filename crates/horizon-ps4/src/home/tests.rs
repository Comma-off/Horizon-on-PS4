use super::*;
use horizon_mod_package::Package;
use std::fs;

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("horizon-ps4-home-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("horizon-mods")).unwrap();
    dir
}

fn press(home: &mut Home, keys: &[Key]) -> Event {
    keys.iter().fold(Event::Stay, |_, key| home.press(*key))
}

fn lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path).unwrap().lines().map(str::to_owned).collect()
}

#[test]
fn a_mod_is_switched_in_the_games_own_list() {
    use Key::*;
    let dir = folder("mods");
    let manifest = r#"id = "ruby"
name = "Ruby"
version = "1.2.0"
api = "0.2"
capabilities = ["registries"]
"#;
    let file = Package::write_files(manifest, &[]).unwrap();
    fs::write(dir.join("horizon-mods/ruby.hmod"), file).unwrap();
    fs::write(dir.join("horizon-mods/broken.hmod"), "no package").unwrap();
    fs::write(dir.join("horizon-mods.txt"), "mod.other:true\nkey.other.go:key.keyboard.g\n").unwrap();

    let mut home = Home::new(&dir, None, false);
    // The damaged one is first, and can't be turned on.
    assert_eq!(press(&mut home, &[Down, Confirm, Confirm, Down, Confirm]), Event::Stay);
    let list = lines(&dir.join("horizon-mods.txt"));
    assert_eq!(list, ["mod.other:true", "mod.ruby:true", "key.other.go:key.keyboard.g"]);
    assert!(Home::new(&dir, None, false).mods[1].on);
    press(&mut home, &[Confirm]);
    assert!(!lines(&dir.join("horizon-mods.txt")).contains(&"mod.ruby:true".to_owned()));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_menu_leads_everywhere_and_back() {
    use Key::*;
    let dir = folder("menu");
    let mut home = Home::new(&dir, None, false);
    assert_eq!(press(&mut home, &[Back, Up, Confirm]), Event::Play);
    press(&mut home, &[Down, Down, Confirm]);
    assert_eq!((home.page, home.press(Confirm)), (Page::Account, Event::Stay), "no app ID");
    home.can_sign_in = true;
    assert_eq!(home.press(Confirm), Event::SignIn);
    home.set_account(Some("Steve".into()));
    assert_eq!(home.press(Confirm), Event::SignOut);
    assert_eq!(press(&mut home, &[Back, Down, Down, Confirm]), Event::Quit);
    // Every page draws, with nothing in it too.
    let mut canvas = Canvas::default();
    for page in [Page::Home, Page::Mods, Page::Account] {
        (home.page, home.row) = (page, 0);
        home.draw(&mut canvas);
    }
    fs::remove_dir_all(dir).unwrap();
}
