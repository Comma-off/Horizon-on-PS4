//! Vanilla's potions (`Potions`): the mod API gives an item's potion by its ID only.

/// An effect's ID, its ticks and its amplifier.
pub type Effect = (&'static str, i32, u8);

/// The effects of a potion, none for one without any or a mod's.
pub fn effects(potion: &str) -> &'static [Effect] {
    let potion = potion.strip_prefix("minecraft:").unwrap_or(potion);
    POTIONS.iter().find(|(id, _)| *id == potion).map_or(&[], |(_, effects)| effects)
}

/// `MobEffect.isInstantenous`, of vanilla's effects.
pub fn instant(effect: &str) -> bool {
    ["minecraft:instant_health", "minecraft:instant_damage", "minecraft:saturation"].contains(&effect)
}

#[rustfmt::skip]
const POTIONS: &[(&str, &[Effect])] = &[
    ("night_vision", &[("minecraft:night_vision", 3600, 0)]),
    ("long_night_vision", &[("minecraft:night_vision", 9600, 0)]),
    ("invisibility", &[("minecraft:invisibility", 3600, 0)]),
    ("long_invisibility", &[("minecraft:invisibility", 9600, 0)]),
    ("leaping", &[("minecraft:jump_boost", 3600, 0)]),
    ("long_leaping", &[("minecraft:jump_boost", 9600, 0)]),
    ("strong_leaping", &[("minecraft:jump_boost", 1800, 1)]),
    ("fire_resistance", &[("minecraft:fire_resistance", 3600, 0)]),
    ("long_fire_resistance", &[("minecraft:fire_resistance", 9600, 0)]),
    ("swiftness", &[("minecraft:speed", 3600, 0)]),
    ("long_swiftness", &[("minecraft:speed", 9600, 0)]),
    ("strong_swiftness", &[("minecraft:speed", 1800, 1)]),
    ("slowness", &[("minecraft:slowness", 1800, 0)]),
    ("long_slowness", &[("minecraft:slowness", 4800, 0)]),
    ("strong_slowness", &[("minecraft:slowness", 400, 3)]),
    ("turtle_master", &[("minecraft:slowness", 400, 3), ("minecraft:resistance", 400, 2)]),
    ("long_turtle_master", &[("minecraft:slowness", 800, 3), ("minecraft:resistance", 800, 2)]),
    ("strong_turtle_master", &[("minecraft:slowness", 400, 5), ("minecraft:resistance", 400, 3)]),
    ("water_breathing", &[("minecraft:water_breathing", 3600, 0)]),
    ("long_water_breathing", &[("minecraft:water_breathing", 9600, 0)]),
    ("healing", &[("minecraft:instant_health", 1, 0)]),
    ("strong_healing", &[("minecraft:instant_health", 1, 1)]),
    ("harming", &[("minecraft:instant_damage", 1, 0)]),
    ("strong_harming", &[("minecraft:instant_damage", 1, 1)]),
    ("poison", &[("minecraft:poison", 900, 0)]),
    ("long_poison", &[("minecraft:poison", 1800, 0)]),
    ("strong_poison", &[("minecraft:poison", 432, 1)]),
    ("regeneration", &[("minecraft:regeneration", 900, 0)]),
    ("long_regeneration", &[("minecraft:regeneration", 1800, 0)]),
    ("strong_regeneration", &[("minecraft:regeneration", 450, 1)]),
    ("strength", &[("minecraft:strength", 3600, 0)]),
    ("long_strength", &[("minecraft:strength", 9600, 0)]),
    ("strong_strength", &[("minecraft:strength", 1800, 1)]),
    ("weakness", &[("minecraft:weakness", 1800, 0)]),
    ("long_weakness", &[("minecraft:weakness", 4800, 0)]),
    ("luck", &[("minecraft:luck", 6000, 0)]),
    ("slow_falling", &[("minecraft:slow_falling", 1800, 0)]),
    ("long_slow_falling", &[("minecraft:slow_falling", 4800, 0)]),
    ("wind_charged", &[("minecraft:wind_charged", 3600, 0)]),
    ("weaving", &[("minecraft:weaving", 3600, 0)]),
    ("oozing", &[("minecraft:oozing", 3600, 0)]),
    ("infested", &[("minecraft:infested", 3600, 0)]),
];
