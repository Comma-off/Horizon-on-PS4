//! Not Enough Tooltips by Marmarek (MIT, see LICENSE) on Horizon's mod API: after the held item
//! changes, a popup over the hotbar tells about it in place of vanilla's item name. Written from
//! the Java mod's source: <https://github.com/Comma-off/Not-Enough-Tooltips>.

#![forbid(unsafe_code)]

mod potions;
mod rules;

use mod_api::{
    ClientHost, ClientSetupEvent, ClientTickPostEvent, ComponentId, Flow, GuiDraw, GuiLayer,
    GuiLayerDrawEvent, GuiLayerPlacement, GuiLayerPreEvent, Hand, Hooks, ItemRarity, ItemResource,
    ItemStack, ModEntry, RegisterGuiLayersEvent, RegistrationContext, Side, Tag, Text,
};
use rules::{Attributes, Effect, Held, Identity, Line, text};
use std::sync::{Mutex, MutexGuard, PoisonError};

pub const ID: &str = "notenoughtooltips";
pub const MANIFEST_TOML: &str = include_str!("../horizon-mod.toml");
pub const BUILT: mod_api::__private::native::BuiltMod =
    mod_api::__private::native::BuiltMod { id: ID, version: "1.1.0", side: Side::Client };
const LAYER: &str = "notenoughtooltips:held_item_popup";
/// The original's translations.
const LANGUAGES: [(&str, &str); 2] =
    [("en_us", include_str!("../lang/en_us.json")), ("ru_ru", include_str!("../lang/ru_ru.json"))];

pub fn entry() -> ModEntry {
    ModEntry::new(ID, Box::new(NotEnoughTooltips::default()))
}

#[derive(Default)]
pub struct NotEnoughTooltips(Mutex<State>);

#[derive(Default)]
struct State {
    /// The main hand's stack at the last tick, and what told it from the one before.
    last: Option<(ItemStack, Identity)>,
    ticks_left: u32,
    /// The lines for a stack, kept while they show.
    popup: Option<Popup>,
}

struct Popup {
    stack: ItemStack,
    lines: Vec<Line>,
    widest: i32,
}

impl NotEnoughTooltips {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[mod_api::horizon_mod]
impl Hooks for NotEnoughTooltips {
    fn client_setup(&self, host: &mut dyn ClientHost, _: &mut ClientSetupEvent) {
        for (code, file) in LANGUAGES {
            host.set_translations(code, &translations(file));
        }
    }

    fn register_gui_layers(&self, _: &RegistrationContext, event: &mut RegisterGuiLayersEvent<'_>) {
        let placement = GuiLayerPlacement::Above("minecraft:hotbar".into());
        event.layers.push(GuiLayer { id: LAYER.into(), placement });
    }

    fn client_tick_post(&self, host: &mut dyn ClientHost, _: &mut ClientTickPostEvent) {
        if host.local_player().is_none() {
            return;
        }
        let stack = host.local_held_stack(Hand::Main);
        let mut state = self.state();
        let same = match (&stack, &state.last) {
            (Some(stack), Some((last, _))) => same(stack, last),
            (None, None) => true,
            _ => false,
        };
        // Mostly the very same stack, which needs no closer look.
        if !same {
            let now = stack.map(|stack| {
                let identity = identity(host, &stack);
                (stack, identity)
            });
            if now.as_ref().map(|n| &n.1) != state.last.as_ref().map(|l| &l.1) {
                state.ticks_left = rules::SHOWN_TICKS;
            }
            state.last = now;
        }
        state.ticks_left = state.ticks_left.saturating_sub(1);
        if state.ticks_left == 0 {
            state.popup = None;
        }
    }

    /// The popup stands in for vanilla's name of the held item.
    fn gui_layer_pre(&self, _: &dyn ClientHost, event: &mut GuiLayerPreEvent<'_>) -> Flow {
        if event.layer == "minecraft:selected_item_name" && self.state().ticks_left > 0 {
            return Flow::Cancel;
        }
        Flow::Continue
    }

    fn gui_layer_draw(&self, host: &dyn ClientHost, event: &mut GuiLayerDrawEvent<'_>) {
        if event.layer != LAYER {
            return;
        }
        let mut state = self.state();
        if state.ticks_left == 0 {
            return;
        }
        let Some(stack) = host.local_held_stack(Hand::Main) else { return };
        if !state.popup.as_ref().is_some_and(|popup| same(&stack, &popup.stack)) {
            let Some(lines) = rules::lines(&held(host, &stack)) else {
                state.ticks_left = 0;
                return;
            };
            let widths = lines.iter().map(|(line, _)| host.text_width(line).unwrap_or(0));
            state.popup = Some(Popup { widest: widths.max().unwrap_or(0), stack, lines });
        }
        let Some(popup) = &state.popup else { return };
        let alpha = rules::alpha(state.ticks_left);
        let place = rules::place(event.draw.size().map(|side| side as i32), popup.widest, popup.lines.len());
        let [x, y, w, h] = place;
        let fill = |by: i32, rgb: u32| GuiDraw::Fill {
            x0: x - by,
            y0: y - by,
            x1: x + w + by,
            y1: y + h + by,
            color: alpha | rgb,
        };
        let mut draws = vec![fill(2, 0x000000), fill(0, 0x111111)];
        draws.extend(popup.lines.iter().enumerate().map(|(i, (text, rgb))| {
            let [x, y] = rules::line_at(place, i);
            GuiDraw::Text { text: text.clone(), x, y, color: alpha | rgb, shadow: true }
        }));
        // Refused only for text nested deeper than the game draws, which then shows no popup.
        let _ = event.draw.gui_paint(&draws);
    }
}

fn same(a: &ItemStack, b: &ItemStack) -> bool {
    a.same_item(b) && a.same_components(b)
}

fn identity(host: &dyn ClientHost, stack: &ItemStack) -> Identity {
    let resource = ItemResource::of(stack);
    Identity::new(
        stack.item().id(host),
        host.hover_name(stack),
        &enchantments(host, &resource),
        component(host, &resource, "minecraft:attribute_modifiers"),
    )
}

fn held(host: &dyn ClientHost, stack: &ItemStack) -> Held {
    let resource = ItemResource::of(stack);
    let is_shulker = stack.item().id(host).ends_with("shulker_box");
    let enchantments = enchantments(host, &resource);
    let known = if enchantments.is_empty() { Vec::new() } else { host.enchantments() };
    let named = enchantments.into_iter().map(|(id, level)| {
        let found = known.iter().find(|e| e.id == id);
        let description = found.map_or_else(|| Text::literal(&*id), |e| e.description.clone());
        (id, description, level)
    });
    let max = component(host, &resource, "minecraft:max_damage").as_ref().and_then(rules::number);
    let max = max.filter(|_| resource.damageable(host)).map(|max| max as i32);
    Held {
        title: title(host, stack, &resource),
        shulker: is_shulker.then(|| {
            let items = stack.contained_stacks(host);
            items.iter().map(|item| (name(host, item), item.count())).collect()
        }),
        potion: component(host, &resource, "minecraft:potion_contents").map(|p| effects(&p)),
        enchantments: named.collect(),
        wear: max.map(|max| ((stack.damage().min(i32::MAX as u32) as i32).min(max), max)),
        attributes: Attributes::of(component(host, &resource, "minecraft:attribute_modifiers").as_ref()),
    }
}

fn component(host: &dyn ClientHost, resource: &ItemResource, id: &str) -> Option<Tag> {
    resource.value(host, &ComponentId::new(id)?)
}

fn enchantments(host: &dyn ClientHost, resource: &ItemResource) -> Vec<(String, i64)> {
    let Some(Tag::Compound(levels)) = component(host, resource, "minecraft:enchantments") else {
        return Vec::new();
    };
    levels
        .iter()
        .filter_map(|(id, level)| Some((id.to_string_lossy(), rules::number(level)? as i64)))
        .collect()
}

fn name(host: &dyn ClientHost, stack: &ItemStack) -> Text {
    host.hover_name_text(stack).unwrap_or_else(|_| Text::literal(host.hover_name(stack)))
}

/// `ItemStack.getStyledHoverName`: in the rarity's colour, and slanted when a player named it.
fn title(host: &dyn ClientHost, stack: &ItemStack, resource: &ItemResource) -> Line {
    let (colour, rgb) = match resource.rarity(host) {
        ItemRarity::Uncommon => ("yellow", 0xFFFF55),
        ItemRarity::Rare => ("aqua", 0x55FFFF),
        ItemRarity::Epic => ("light_purple", 0xFF55FF),
        _ => ("white", 0xFFFFFF),
    };
    let mut title = Text::literal("").append(name(host, stack));
    title.style.color = Some(colour.into());
    title.style.italic = component(host, resource, "minecraft:custom_name").map(|_| true);
    (title, rgb)
}

/// `PotionContents.getAllEffects`: the potion's own, then the added ones.
fn effects(contents: &Tag) -> Vec<Effect> {
    // A potion alone may be written as its ID.
    let potion = text(Some(contents)).or_else(|| text(contents.get("potion")));
    let own = potions::effects(potion.as_deref().unwrap_or_default());
    let mut effects: Vec<Effect> = own
        .iter()
        .map(|&(id, ticks, amplifier)| Effect { id: id.into(), ticks, amplifier, instant: potions::instant(id) })
        .collect();
    if let Some(Tag::List(added)) = contents.get("custom_effects") {
        effects.extend(added.iter().filter_map(|effect| {
            let id = text(effect.get("id"))?;
            let id = if id.contains(':') { id } else { format!("minecraft:{id}") };
            let number = |key| effect.get(key).and_then(rules::number).unwrap_or(0.0) as i32;
            // The amplifier is saved as an unsigned byte.
            let amplifier = number("amplifier") as u8;
            Some(Effect { instant: potions::instant(&id), ticks: number("duration"), amplifier, id })
        }));
    }
    effects
}

fn translations(file: &str) -> Vec<(String, String)> {
    serde_json::from_str::<std::collections::BTreeMap<String, String>>(file)
        .map_or_else(|_| Vec::new(), |entries| entries.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_languages_have_every_text() {
        let [english, russian] = LANGUAGES.map(|(_, file)| translations(file));
        let keys = |entries: &[(String, String)]| -> Vec<String> {
            entries.iter().map(|(key, _)| key.clone()).collect()
        };
        assert_eq!(english.len(), 12);
        assert_eq!(keys(&english), keys(&russian));
    }
}
