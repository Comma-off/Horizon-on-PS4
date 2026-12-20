//! What the popup says, when it shows and how it looks, as `NotEnoughTooltips.java` has it.
//! Nothing here asks the game for anything.

use mod_api::{Tag, Text};

/// How long the popup stays after the held item changes; it fades all the way.
pub const SHOWN_TICKS: u32 = 60;
const OPACITY: f32 = 0.93;
const PADDING: i32 = 6;
/// `Font.lineHeight`.
const LINE: i32 = 9;
/// From the bottom of the screen to the popup, whose frame is 2 more: right over the armour, which
/// starts at 49. The Java mod has 80.
const ABOVE_HOTBAR: i32 = 52;
const SHULKER_ROWS: usize = 10;

const AQUA: u32 = 0x55FFFF;
const EFFECT: u32 = 0xAAFFAA;
const DAMAGE: u32 = 0xFFFF55;
const DEFENSE: u32 = 0x55AAFF;
const TOUGHNESS: u32 = 0x00AAAA;
const KNOCKBACK: u32 = 0x55AA55;

/// A line of the popup and its RGB colour.
pub type Line = (Text, u32);

/// What makes the held item another one, so the popup shows again. Wear doesn't.
#[derive(Clone, Debug, PartialEq)]
pub struct Identity {
    pub item: String,
    pub name: String,
    /// In any order.
    pub enchantments: Vec<(String, i64)>,
    pub modifiers: Option<Tag>,
}

impl Identity {
    /// The enchantments are compared as a set.
    pub fn new(item: String, name: String, enchantments: &[(String, i64)], modifiers: Option<Tag>) -> Self {
        let mut enchantments = enchantments.to_vec();
        enchantments.sort();
        Self { item, name, enchantments, modifiers }
    }
}

/// The sums of the item's flat attribute modifiers.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Attributes {
    pub damage: f64,
    pub speed: f64,
    pub armor: f64,
    pub toughness: f64,
    pub knockback: f64,
}

impl Attributes {
    /// Of a `minecraft:attribute_modifiers` component.
    pub fn of(component: Option<&Tag>) -> Self {
        let mut sums = Self::default();
        let Some(Tag::List(modifiers)) = component else { return sums };
        for modifier in modifiers {
            if text(modifier.get("operation")).as_deref() != Some("add_value") {
                continue;
            }
            let attribute = text(modifier.get("type")).unwrap_or_default();
            let sum = match attribute.strip_prefix("minecraft:").unwrap_or(&attribute) {
                "attack_damage" => &mut sums.damage,
                "attack_speed" => &mut sums.speed,
                "armor" => &mut sums.armor,
                "armor_toughness" => &mut sums.toughness,
                "knockback_resistance" => &mut sums.knockback,
                _ => continue,
            };
            *sum += modifier.get("amount").and_then(number).unwrap_or(0.0);
        }
        sums
    }
}

/// An effect of a potion.
#[derive(Clone, Debug, PartialEq)]
pub struct Effect {
    pub id: String,
    pub ticks: i32,
    pub amplifier: u8,
    pub instant: bool,
}

/// The held item, as far as the popup tells.
pub struct Held {
    pub title: Line,
    /// The stacks in a shulker box by name and count, none for any other item.
    pub shulker: Option<Vec<(Text, u32)>>,
    /// The effects in a potion, none for an item that is no potion.
    pub potion: Option<Vec<Effect>>,
    /// By ID, description and level.
    pub enchantments: Vec<(String, Text, i64)>,
    /// Damage and maximum damage.
    pub wear: Option<(i32, i32)>,
    pub attributes: Attributes,
}

/// The popup's lines; none for an item it has nothing to tell about, such as a block or food.
pub fn lines(held: &Held) -> Option<Vec<Line>> {
    let a = held.attributes;
    let mut lines = vec![held.title.clone()];
    if let Some(items) = &held.shulker {
        if items.is_empty() {
            lines.push((say("shulker.empty", []), AQUA));
        }
        for (name, count) in items.iter().take(SHULKER_ROWS) {
            lines.push((say("shulker.item", [name.clone(), literal(count)]), AQUA));
        }
        if items.len() > SHULKER_ROWS {
            lines.push((say("shulker.more", [literal(items.len() - SHULKER_ROWS)]), AQUA));
        }
        return Some(lines);
    }
    let tells = a.damage > 0.0 || a.speed != 0.0 || a.armor > 0.0 || a.toughness > 0.0;
    if held.potion.is_none() && held.wear.is_none() && !tells {
        return None;
    }
    for effect in held.potion.iter().flatten() {
        let (space, path) = effect.id.split_once(':').unwrap_or(("minecraft", &effect.id));
        let name = Text::translate(format!("effect.{space}.{}", path.replace('/', ".")), vec![]);
        let time = match effect.ticks {
            _ if effect.instant => say("duration.instant", []),
            ..0 => say("duration.infinite", []),
            ticks => literal(format!("{}:{:02}", ticks / 1200, ticks / 20 % 60)),
        };
        let level = literal(roman(u32::from(effect.amplifier) + 1));
        lines.push((say("effect", [name, level, time]), EFFECT));
    }
    for (_, description, level) in &held.enchantments {
        let line = Text::literal("").append(description.clone()).append(literal(format!(" {level}")));
        lines.push((line, AQUA));
    }
    if let Some((damage, max)) = held.wear {
        let left = max - damage;
        let percent = if max <= 0 { 0 } else { round(f64::from(left) * 100.0 / f64::from(max)) };
        let colour = match percent {
            51.. => 0x55FF55,
            25.. => 0xFFAA00,
            1.. => 0xFF5555,
            _ => 0x888888,
        };
        lines.push((say("durability", [literal(left), literal(max), literal(percent)]), colour));
    }
    if a.damage > 0.0 {
        let sharpness = held.enchantments.iter().find(|e| e.0 == "minecraft:sharpness");
        let bonus = sharpness.map_or(0.0, |e| 1.0 + 0.5 * (e.2 - 1) as f64);
        let total = decimal(1.0 + a.damage + bonus);
        let line = match bonus > 0.0 {
            true => say("damage.sharpness", [total, decimal(bonus)]),
            false => say("damage", [total]),
        };
        lines.push((line, DAMAGE));
    }
    if a.armor > 0.0 {
        lines.push((say("defense", [decimal(a.armor), decimal(a.armor / 2.0)]), DEFENSE));
    }
    if a.toughness > 0.0 {
        lines.push((say("toughness", [decimal(a.toughness)]), TOUGHNESS));
    }
    if a.knockback > 0.0 {
        lines.push((say("knockback_res", [literal(round(a.knockback * 100.0))]), KNOCKBACK));
    }
    Some(lines)
}

/// The popup's inner box on a screen: left, top, width and height.
pub fn place(screen: [i32; 2], widest: i32, lines: usize) -> [i32; 4] {
    let (w, h) = (widest + 2 * PADDING, lines as i32 * LINE + 2 * PADDING);
    [screen[0] / 2 - w / 2, (screen[1] - h - ABOVE_HOTBAR).max(5), w, h]
}

/// Where line `i` goes in the box.
pub fn line_at(place: [i32; 4], i: usize) -> [i32; 2] {
    [place[0] + PADDING, place[1] + PADDING + i as i32 * LINE]
}

/// The popup's alpha, as ARGB's highest byte, with `left` of its ticks to go.
pub fn alpha(left: u32) -> u32 {
    let alpha = 255.0 * (left as f32 / SHOWN_TICKS as f32) * OPACITY;
    (alpha as u32) << 24
}

/// One of the mod's own texts.
fn say<const N: usize>(key: &str, with: [Text; N]) -> Text {
    Text::translate(format!("tooltip.notenoughtooltips.{key}"), with.into())
}
fn literal(value: impl ToString) -> Text {
    Text::literal(value.to_string())
}
/// Java's `%.1f`, which rounds halves up.
fn decimal(value: f64) -> Text {
    literal(format!("{:.1}", (value * 10.0 + 0.5).floor() / 10.0))
}
/// `Math.round`.
fn round(value: f64) -> i64 {
    (value + 0.5).floor() as i64
}
fn roman(level: u32) -> String {
    const ROMAN: [&str; 10] = ["I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X"];
    ROMAN.get(level as usize - 1).map_or_else(|| level.to_string(), |r| (*r).into())
}

pub fn text(tag: Option<&Tag>) -> Option<String> {
    match tag? {
        Tag::String(text) => Some(text.to_string_lossy()),
        _ => None,
    }
}
pub fn number(tag: &Tag) -> Option<f64> {
    Some(match tag {
        Tag::Byte(v) => f64::from(*v),
        Tag::Short(v) => f64::from(*v),
        Tag::Int(v) => f64::from(*v),
        Tag::Long(v) => *v as f64,
        Tag::Float(bits) => f64::from(f32::from_bits(*bits)),
        Tag::Double(bits) => f64::from_bits(*bits),
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
