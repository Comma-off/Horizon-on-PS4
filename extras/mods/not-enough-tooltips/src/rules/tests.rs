//! The expected lines are worked out by hand from `NotEnoughTooltips.java`.
use super::*;
use mod_api::text::TextContent;

fn held() -> Held {
    Held {
        title: (Text::literal("Thing"), 0xFFFFFF),
        shulker: None,
        potion: None,
        enchantments: Vec::new(),
        wear: None,
        attributes: Attributes::default(),
    }
}

/// `text` with its translations filled in; a text of the game's own stays its key.
fn say(text: &Text, english: &std::collections::HashMap<String, String>) -> String {
    let mut said = match &text.content {
        TextContent::Literal(text) => text.clone(),
        TextContent::Translatable { key, arguments, .. } => {
            let template = english.get(key).unwrap_or(key).replace("%%", "\0");
            let filled = arguments.iter().fold(template, |t, a| t.replacen("%s", &say(a, english), 1));
            filled.replace('\0', "%")
        }
        other => panic!("{other:?}"),
    };
    said.extend(text.children.iter().map(|child| say(child, english)));
    said
}

/// The lines after the title, as English.
fn told(held: &Held) -> Vec<(String, u32)> {
    let english: std::collections::HashMap<String, String> =
        serde_json::from_str(include_str!("../../lang/en_us.json")).unwrap();
    let lines = lines(held).expect("it has something to tell");
    lines[1..].iter().map(|(line, colour)| (say(line, &english), *colour)).collect()
}

#[test]
fn a_worn_netherite_sword_with_sharpness() {
    let sharp = ("minecraft:sharpness".to_owned(), Text::literal("Sharpness"), 5);
    let attributes = Attributes { damage: 7.0, speed: -2.4, ..Attributes::default() };
    let sword = Held { wear: Some((1010, 2031)), enchantments: vec![sharp], attributes, ..held() };
    let want = [
        ("Sharpness 5", 0x55FFFF),
        // 50.27 rounds to 50, so it is orange already.
        ("Durability: 1021/2031 (50%)", 0xFFAA00),
        ("DMG: 11.0 (Sharpness +3.0)", 0xFFFF55),
    ];
    assert_eq!(told(&sword), want.map(|(line, colour)| (line.to_owned(), colour)));
}

#[test]
fn armour_tells_its_points_toughness_and_knockback() {
    let attributes =
        Attributes { armor: 3.0, toughness: 3.0, knockback: f64::from(0.1_f32), ..Attributes::default() };
    let helmet = Held { wear: Some((407, 407)), attributes, ..held() };
    let want = [
        ("Durability: 0/407 (0%)", 0x888888),
        ("Defense: 3.0 points (1.5 icons)", 0x55AAFF),
        ("Toughness: 3.0", 0x00AAAA),
        ("Knockback Res: 10%", 0x55AA55),
    ];
    assert_eq!(told(&helmet), want.map(|(line, colour)| (line.to_owned(), colour)));
}

#[test]
fn potions_tell_their_effects() {
    let effect = |id: &str, ticks, amplifier, instant| Effect { id: id.into(), ticks, amplifier, instant };
    let effects = vec![
        effect("minecraft:speed", 1800, 1, false),
        effect("minecraft:instant_health", 1, 0, true),
        effect("mod:a/b", -1, 11, false),
    ];
    let want = [
        "Effect: effect.minecraft.speed II (1:30)",
        "Effect: effect.minecraft.instant_health I (Instant)",
        "Effect: effect.mod.a.b 12 (Infinite)",
    ];
    assert_eq!(told(&Held { potion: Some(effects), ..held() }), want.map(|line| (line.to_owned(), 0xAAFFAA)));
    // Water shows its name alone.
    assert_eq!(told(&Held { potion: Some(Vec::new()), ..held() }), []);
}

#[test]
fn a_shulker_box_lists_ten_stacks() {
    let boxed = |n: usize| Held { shulker: Some(vec![(Text::literal("Dirt"), 64); n]), ..held() };
    assert_eq!(told(&boxed(0)), [("(empty)".to_owned(), 0x55FFFF)]);
    assert_eq!(told(&boxed(10)), vec![("Dirt x64".to_owned(), 0x55FFFF); 10]);
    assert_eq!(told(&boxed(13)).last().unwrap().0, "+3 more items");
}

#[test]
fn a_block_tells_nothing() {
    assert!(lines(&held()).is_none());
}

#[test]
fn another_order_of_enchantments_is_the_same_item() {
    let item = |name: &str, enchantments: &[(&str, i64)]| {
        let enchantments: Vec<_> = enchantments.iter().map(|(id, level)| ((*id).to_owned(), *level)).collect();
        Identity::new("minecraft:bow".into(), name.into(), &enchantments, None)
    };
    let bow = item("Bow", &[("power", 1), ("flame", 1)]);
    assert_eq!(bow, item("Bow", &[("flame", 1), ("power", 1)]));
    assert_ne!(bow, item("Bow", &[("flame", 1), ("power", 2)]));
    assert_ne!(bow, item("Longbow", &[("flame", 1), ("power", 1)]));
}

#[test]
fn it_stands_over_the_hotbar_and_fades() {
    // 100 wide and three lines on a 480x270 screen.
    assert_eq!(place([480, 270], 100, 3), [184, 151, 112, 39]);
    assert_eq!(place([480, 100], 100, 3)[1], 5, "never off the top");
    assert_eq!(line_at([184, 151, 112, 39], 2), [190, 175]);
    // 255 * 0.93 is 237.15.
    assert_eq!([alpha(60), alpha(30), alpha(0)], [237 << 24, 118 << 24, 0]);
}
