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
    assert_eq!(press(&mut home, &[Down, Confirm, Down, Down, Confirm, Down, Confirm]), Event::Stay);
    let list = lines(&dir.join("horizon-mods.txt"));
    assert_eq!(list, ["mod.other:true", "mod.ruby:true", "key.other.go:key.keyboard.g"]);
    assert!(Home::new(&dir, None, false).mods[1].on);
    press(&mut home, &[Confirm]);
    assert!(!lines(&dir.join("horizon-mods.txt")).contains(&"mod.ruby:true".to_owned()));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_mod_built_in_is_off_until_it_is_switched() {
    let dir = folder("built-in");
    let built_in = r#"id = "tips"
name = "Tips"
version = "1.0.0"
description = "Shows tips."
api = "0.2"
builtin = true
capabilities = ["registries"]
default_enabled = false
"#;
    let only = || {
        let [tips] = mods::installed_with(&dir, &[built_in]).try_into().unwrap();
        tips
    };
    let tips: Mod = only();
    assert_eq!((tips.name.as_str(), tips.detail.as_str()), ("Tips", "Comes with the game. Shows tips."));
    assert!(!tips.on);
    mods::switch(&dir, "tips", true).unwrap();
    assert!(only().on);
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
    for page in [Page::Home, Page::Mods, Page::Browse, Page::Offer, Page::Account] {
        (home.page, home.row) = (page, 0);
        home.draw(&mut canvas);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_mod_is_installed_updated_and_removed_from_its_page() {
    use Key::*;
    let dir = folder("offers");
    let offer = |id: &str, installed: Option<&str>| Offer {
        id: id.into(),
        version: "1.1".into(),
        installed: installed.map(Into::into),
        ..Offer::default()
    };
    let mut home = Home::new(&dir, None, false);
    assert_eq!(press(&mut home, &[Down, Confirm, Down, Confirm]), Event::Browse);
    assert_eq!(home.source, 1);
    home.offered(Err("No connection".into()));
    assert_eq!(home.page, Page::Mods, "nothing to show");
    home.offered(Ok(vec![offer("ores", None), offer("star", None), offer("old", Some("1.0"))]));

    // The second one, which brings the first along.
    assert_eq!(press(&mut home, &[Down, Confirm]), Event::Stay);
    assert_eq!(home.chosen().unwrap().id, "star");
    assert_eq!(home.press(Confirm), Event::Install);
    home.was_installed(Ok(vec!["ores".into(), "star".into()]));
    assert_eq!(home.press(Confirm), Event::Remove);
    home.was_removed(Ok(()));
    assert_eq!(home.press(Confirm), Event::Install, "it can be had again");

    // Back keeps the place in the list.
    assert_eq!(press(&mut home, &[Back, Down, Confirm, Confirm]), Event::Install, "an update");
    assert_eq!(press(&mut home, &[Down, Confirm]), Event::Remove);
    home.was_installed(Err("The connection was lost.".into()));
    assert!(home.chosen().unwrap().has_update());
    press(&mut home, &[Back, Back, Back]);
    assert_eq!(home.page, Page::Home);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_description_reads_as_plain_text() {
    let text = "# Ores\n**Ten** metals, see [the page](https://a.b/c).\nAnd more.\n\n\
                ![shot](https://a.b/d.png)\n- `tin`\n- lead\n| a | b |\n[open";
    let want = ["Ores", "Ten metals, see the page. And more.", "• tin", "• lead", "[open"];
    assert_eq!(store::plain(text), want);
    assert_eq!([store::size(1), store::size(84_200), store::size(4_580_000)], ["1 KB", "85 KB", "4.6 MB"]);
}

#[test]
fn a_data_pack_is_switched_by_moving_it() {
    let dir = std::env::temp_dir().join(format!("horizon-ps4-packs-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join(mods::PACKS)).unwrap();
    let file = dir.join(mods::PACKS).join("Terralith.zip");
    fs::write(&file, "pack").unwrap();
    let only = || {
        let [pack] = mods::installed(&dir).try_into().unwrap();
        pack
    };
    let pack: mods::Mod = only();
    assert_eq!((pack.name.as_str(), pack.on), ("Terralith", true));
    let id = pack.id.unwrap();
    mods::switch(&dir, &id, false).unwrap();
    assert!(!file.exists() && !only().on);
    assert!(mods::pack_file(&dir, &id).is_some());
    mods::switch(&dir, &id, true).unwrap();
    assert!(file.exists() && only().on);
    fs::remove_dir_all(&dir).unwrap();
}
