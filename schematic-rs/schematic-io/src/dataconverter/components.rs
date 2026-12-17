//! The 1.20.5 item "components squash" — `ConverterItemStackToDataComponents`.
//!
//! Pre-1.20.5 items stored their extra data in a free-form `tag` compound; 1.20.5
//! replaced that with a typed `components` map (and any leftover `tag` becomes
//! `minecraft:custom_data`). This is a faithful port of the Java converter,
//! including the `TransientItemStack` working set (root / tag / components split)
//! and every per-item special case. It is the schematic-critical half of the
//! 1.20.5 transform: items inside containers, item frames, etc. survive the
//! version boundary instead of being dropped.

use crate::nbt::{NbtMap, NbtValue};
use nbt::{JavaString, JavaText};

use super::helpers::{correct_namespace, create_translatable_component, is_valid_json};
use super::loss::{LossKind, Severity, report_loss};
use super::types::{JavaNumber, MapExt, ObjectType, ValueExt};

const TOOLTIP_FLAG_HIDE_ENCHANTMENTS: i32 = 1 << 0;
const TOOLTIP_FLAG_HIDE_MODIFIERS: i32 = 1 << 1;
const TOOLTIP_FLAG_HIDE_UNBREAKABLE: i32 = 1 << 2;
const TOOLTIP_FLAG_HIDE_CAN_DESTROY: i32 = 1 << 3;
const TOOLTIP_FLAG_HIDE_CAN_PLACE: i32 = 1 << 4;
const TOOLTIP_FLAG_HIDE_ADDITIONAL: i32 = 1 << 5;
const TOOLTIP_FLAG_HIDE_DYE: i32 = 1 << 6;
const TOOLTIP_FLAG_HIDE_UPGRADES: i32 = 1 << 7;

const DEFAULT_LEATHER_COLOUR: i32 = (160 << 16) | (101 << 8) | 64;

const BANNER_COLOURS: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

/// `V3818.getBannerColour` — colour index -> name (default white).
pub fn banner_colour(id: i32) -> &'static str {
    if id >= 0 && (id as usize) < BANNER_COLOURS.len() {
        BANNER_COLOURS[id as usize]
    } else {
        BANNER_COLOURS[0]
    }
}

const BUCKETED_MOB_TAGS: [&str; 10] = [
    "NoAI",
    "Silent",
    "NoGravity",
    "Glowing",
    "Invulnerable",
    "Health",
    "Age",
    "Variant",
    "HuntingCooldown",
    "BucketVariantTag",
];

const BOOLEAN_BLOCK_STATE_PROPERTIES: [&str; 47] = [
    "attached",
    "bottom",
    "conditional",
    "disarmed",
    "drag",
    "enabled",
    "extended",
    "eye",
    "falling",
    "hanging",
    "has_bottle_0",
    "has_bottle_1",
    "has_bottle_2",
    "has_record",
    "has_book",
    "inverted",
    "in_wall",
    "lit",
    "locked",
    "occupied",
    "open",
    "persistent",
    "powered",
    "short",
    "signal_fire",
    "snowy",
    "triggered",
    "unstable",
    "waterlogged",
    "berries",
    "bloom",
    "shrieking",
    "can_summon",
    "up",
    "down",
    "north",
    "east",
    "south",
    "west",
    "slot_0_occupied",
    "slot_1_occupied",
    "slot_2_occupied",
    "slot_3_occupied",
    "slot_4_occupied",
    "slot_5_occupied",
    "cracked",
    "crafting",
];

const MAP_DECORATION_CONVERSION_TABLE: [&str; 34] = [
    "player",
    "frame",
    "red_marker",
    "blue_marker",
    "target_x",
    "target_point",
    "player_off_map",
    "player_off_limits",
    "mansion",
    "monument",
    "banner_white",
    "banner_orange",
    "banner_magenta",
    "banner_light_blue",
    "banner_yellow",
    "banner_lime",
    "banner_pink",
    "banner_gray",
    "banner_light_gray",
    "banner_cyan",
    "banner_purple",
    "banner_blue",
    "banner_brown",
    "banner_green",
    "banner_red",
    "banner_black",
    "red_x",
    "village_desert",
    "village_plains",
    "village_savanna",
    "village_snowy",
    "village_taiga",
    "jungle_temple",
    "swamp_hut",
];

fn convert_map_decoration_id(type_id: i32) -> &'static str {
    if type_id >= 0 && (type_id as usize) < MAP_DECORATION_CONVERSION_TABLE.len() {
        MAP_DECORATION_CONVERSION_TABLE[type_id as usize]
    } else {
        MAP_DECORATION_CONVERSION_TABLE[0]
    }
}

fn is_boolean_block_state_property(key: &str) -> bool {
    BOOLEAN_BLOCK_STATE_PROPERTIES.contains(&key)
}

/// `convertBlockStateProperties`: a numeric property value (`getGeneric` returning a boxed `Number`) becomes its
/// `Number.toString()` (`1.0f` stays `"1.0"`), and a known-boolean key becomes `Boolean.toString(byteValue() != 0)`.
fn convert_block_state_properties(properties: &mut NbtMap) {
    for key in properties.keys() {
        let Some(number) = properties.get_number(&key) else {
            continue;
        };
        if key.as_str().is_some_and(is_boolean_block_state_property) {
            properties.set_string(&key, (number.byte_value() != 0).to_string());
        } else {
            properties.set_string(&key, number.to_java_string());
        }
    }
}

/// Copy `src[src_key]` to `dst[dst_key]` if present.
fn copy(src: Option<&NbtMap>, src_key: &str, dst: &mut NbtMap, dst_key: &str) {
    if let Some(s) = src {
        if let Some(v) = s.get(src_key) {
            dst.set_generic(dst_key, v.clone());
        }
    }
}

fn is_valid_player_name(name: impl JavaText) -> bool {
    if name.utf16().count() > 16 {
        return false;
    }
    name.utf16().all(|c| {
        let v = c as u32;
        v > 0x20 && v < 0x7F
    })
}

/// `convertBlockStatePredicate`: parse a `name[props]{nbt}` predicate string.
pub fn convert_block_state_predicate(value: impl JavaText) -> NbtMap {
    // ASCII grammar boundaries are also canonical WTF-8 code-point boundaries.
    fn text(bytes: &[u8]) -> JavaString {
        JavaString::from_wtf8(bytes).expect("admitted Java text slice")
    }
    fn trim(mut bytes: &[u8]) -> &[u8] {
        while bytes.first().is_some_and(|c| *c <= 0x20) {
            bytes = &bytes[1..];
        }
        while bytes.last().is_some_and(|c| *c <= 0x20) {
            bytes = &bytes[..bytes.len() - 1];
        }
        bytes
    }
    let value = value.as_wtf8();
    let nbt_start = value.iter().position(|b| *b == b'{');
    // A list inside the NBT suffix is not a block-state property list.
    let property_start = value[..nbt_start.unwrap_or(value.len())]
        .iter()
        .position(|b| *b == b'[');
    let end = property_start
        .unwrap_or(value.len())
        .min(nbt_start.unwrap_or(value.len()));
    let mut ret = NbtMap::new();
    ret.set_string("blocks", text(trim(&value[..end])));
    if let Some(start) = property_start {
        if let Some(end) = predicate_suffix_end(value, start, b'[', b']') {
            let mut state = NbtMap::new();
            for property in value[start + 1..end].split(|b| *b == b',') {
                if let Some(separator) = property.iter().position(|b| *b == b'=') {
                    state.set_string(
                        text(trim(&property[..separator])),
                        text(&property[separator + 1..]),
                    );
                }
            }
            ret.set_map("state", state);
        }
    }
    if let Some(start) = nbt_start {
        if let Some(end) = predicate_suffix_end(value, start, b'{', b'}') {
            ret.set_string("nbt", text(&value[start..=end]));
        }
    }
    ret
}

/// Locate a structured suffix without decoding or allocating its NBT tree.
/// Braces/brackets inside quoted strings cannot terminate the enclosing suffix.
fn predicate_suffix_end(value: &[u8], start: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    for (index, &byte) in value.iter().enumerate().skip(start) {
        if let Some(delimiter) = quote {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == delimiter {
                quote = None;
            }
        } else if matches!(byte, b'\'' | b'"') {
            quote = Some(byte);
        } else if byte == open {
            depth += 1;
        } else if byte == close {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

/// The transient working set for one item: the surviving `root` fields, the
/// legacy `tag`, and the new `components` (`ConverterItemStackToDataComponents`'s
/// inner class).
struct TransientItemStack {
    /// `root.getString("id")`: the exact Java string (`convertItem` admits any string id).
    id: JavaString,
    count: i32,
    components: NbtMap,
    tag: NbtMap,
    root: NbtMap,
}

impl TransientItemStack {
    fn new(mut root: NbtMap) -> Self {
        let id = root.get_java_string("id").cloned().unwrap_or_default();
        let count = root.get_int("Count").unwrap_or(0);

        let tag = match root.take("tag") {
            Some(NbtValue::Compound(m)) => m,
            _ => NbtMap::new(),
        };
        root.take("id");
        root.take("Count");

        Self {
            id,
            count,
            components: NbtMap::new(),
            tag,
            root,
        }
    }

    fn migrate_tag_to(&mut self, tag_key: &str, dst: &mut NbtMap, dst_key: &str) {
        if let Some(v) = self.tag.take(tag_key) {
            dst.set_generic(dst_key, v);
        }
    }

    fn tag_remove_string(&mut self, key: &str) -> Option<JavaString> {
        let r = self.tag.get_java_string(key).cloned();
        self.tag.take(key);
        r
    }

    fn tag_remove_list_unchecked(&mut self, key: &str) -> Option<Vec<NbtValue>> {
        match self.tag.take(key) {
            Some(NbtValue::List(l)) => Some(l.items),
            _ => None,
        }
    }

    /// `tagRemoveList(key, type)`: the list only when `getList(key, type)` admits it; the key is removed
    /// either way.
    fn tag_remove_list(&mut self, key: &str, element: ObjectType) -> Option<Vec<NbtValue>> {
        let admitted = self.tag.get_list_of(key, element).is_some();
        self.tag_remove_list_unchecked(key).filter(|_| admitted)
    }

    fn tag_remove_map(&mut self, key: &str) -> Option<NbtMap> {
        match self.tag.take(key) {
            Some(NbtValue::Compound(m)) => Some(m),
            _ => None,
        }
    }

    fn tag_remove_bool(&mut self, key: &str, dfl: bool) -> bool {
        let r = self.tag.get_boolean(key).unwrap_or(dfl);
        self.tag.take(key);
        r
    }

    fn tag_remove_int(&mut self, key: &str, dfl: i32) -> i32 {
        let r = self.tag.get_int(key).unwrap_or(dfl);
        self.tag.take(key);
        r
    }

    fn tag_remove_generic(&mut self, key: &str) -> Option<NbtValue> {
        self.tag.take(key)
    }

    fn tag_migrate_to_component(&mut self, tag_key: &str, component_key: &str) {
        if let Some(v) = self.tag.take(tag_key) {
            self.components.set_generic(component_key, v);
        }
    }

    fn tag_migrate_non_empty_list(&mut self, tag_key: &str, component_key: &str) {
        if let Some(v) = self.tag.take(tag_key) {
            let empty_list = matches!(&v, NbtValue::List(l) if l.is_empty());
            if !empty_list {
                self.components.set_generic(component_key, v);
            }
        }
    }

    fn tag_migrate_int(&mut self, tag_key: &str, component_key: &str, dfl: i32) {
        let value = self.tag.get_int(tag_key).unwrap_or(dfl);
        self.tag.take(tag_key);
        if value != dfl {
            self.components.set_i32(component_key, value);
        }
    }

    fn serialize(mut self) -> NbtMap {
        let mut ret = NbtMap::new();
        ret.set_string("id", self.id);
        ret.set_i32("count", self.count);

        if !self.tag.is_empty() {
            self.components.set_map("minecraft:custom_data", self.tag);
        }
        if !self.components.is_empty() {
            ret.set_map("components", self.components);
        }

        // Merge surviving root fields, ret entries take priority.
        for (key, value) in self.root {
            if !ret.has_key(&key) {
                ret.set_generic(key, value);
            }
        }

        ret
    }
}

fn convert_tile_entity(tile: &mut NbtMap, item: &mut TransientItemStack) {
    if let Some(lock) = tile.take("Lock") {
        item.components.set_generic("minecraft:lock", lock);
    }

    if let Some(loot_table) = tile.take("LootTable") {
        let mut container_loot = NbtMap::new();
        container_loot.set_generic("loot_table", loot_table);
        let seed = tile.get_long("LootTableSeed").unwrap_or(0);
        if seed != 0 {
            container_loot.set_i64("seed", seed);
        }
        tile.take("LootTableSeed");
        item.components
            .set_map("minecraft:container_loot", container_loot);
    }

    let id = correct_namespace(tile.get_java_string("id").and_then(nbt::JavaString::as_str).unwrap_or(""));
    match id.as_str() {
        "minecraft:skull" => {
            if let Some(v) = tile.take("note_block_sound") {
                item.components.set_generic("minecraft:note_block_sound", v);
            }
        }
        "minecraft:decorated_pot" => {
            if let Some(sherds) = tile.take("sherds") {
                item.components
                    .set_generic("minecraft:pot_decorations", sherds);
            }
            if let Some(item_val) = tile.take("item") {
                let mut wrapped = NbtMap::new();
                wrapped.set_i32("slot", 0);
                wrapped.set_generic("item", item_val);
                item.components
                    .set_list("minecraft:container", vec![NbtValue::Compound(wrapped)]);
            }
        }
        "minecraft:banner" => {
            if let Some(patterns) = tile.take("patterns") {
                item.components
                    .set_generic("minecraft:banner_patterns", patterns);
            }
            if let Some(base) = tile.get_number("Base") {
                tile.take("Base");
                item.components
                    .set_string("minecraft:base_color", banner_colour(base.int_value()));
            }
        }
        "minecraft:shulker_box"
        | "minecraft:chest"
        | "minecraft:trapped_chest"
        | "minecraft:furnace"
        | "minecraft:ender_chest"
        | "minecraft:dispenser"
        | "minecraft:dropper"
        | "minecraft:brewing_stand"
        | "minecraft:hopper"
        | "minecraft:barrel"
        | "minecraft:smoker"
        | "minecraft:blast_furnace"
        | "minecraft:campfire"
        | "minecraft:chiseled_bookshelf"
        | "minecraft:crafter" => {
            // `getList("Items", MAP)`: a list of anything but compounds is no container; `Items` is
            // removed either way.
            let admitted = tile.get_list_of("Items", ObjectType::Map).is_some();
            let items = tile.take("Items");
            if let (true, Some(NbtValue::List(items))) = (admitted, items) {
                if !items.is_empty() {
                    let mut wrapped_list = Vec::with_capacity(items.len());
                    for entry in items {
                        // getList(MAP) admitted only compounds.
                        let NbtValue::Compound(mut it) = entry else {
                            continue;
                        };
                        let slot = i32::from(it.get_byte("Slot").unwrap_or(0)) & 0xFF;
                        it.take("Slot");
                        let mut wrapped = NbtMap::new();
                        wrapped.set_i32("slot", slot);
                        wrapped.set_map("item", it);
                        wrapped_list.push(NbtValue::Compound(wrapped));
                    }
                    item.components
                        .set_list("minecraft:container", wrapped_list);
                }
            }
        }
        "minecraft:beehive" => {
            if let Some(bees) = tile.take("bees") {
                item.components.set_generic("minecraft:bees", bees);
            }
        }
        _ => {}
    }
}

fn convert_enchantments(
    item: &mut TransientItemStack,
    tag_key: &str,
    component_key: &str,
    hide_tooltip: bool,
) {
    let enchantments = item.tag_remove_list(tag_key, ObjectType::Map);
    let empty_or_none = enchantments.as_ref().map_or(true, |l| l.is_empty());

    if empty_or_none {
        if hide_tooltip {
            let mut new_enchants = NbtMap::new();
            new_enchants.set_map("levels", NbtMap::new());
            new_enchants.set_bool("show_in_tooltip", false);
            item.components.set_map(component_key, new_enchants);
        }
    } else {
        let mut new_levels = NbtMap::new();
        for e in enchantments.as_ref().unwrap() {
            let Some(em) = e.as_compound_ref() else {
                continue;
            };
            // `getString("id")` keyed verbatim; `getNumber("lvl").intValue()`.
            let (Some(id), Some(lvl)) = (em.get_java_string("id"), em.get_number("lvl")) else {
                continue;
            };
            let clamped = lvl.int_value().clamp(0, 0xFF);
            if clamped <= 0 {
                continue;
            }
            new_levels.set_i32(id, clamped);
        }

        if !new_levels.is_empty() || hide_tooltip {
            let mut new_enchants = NbtMap::new();
            new_enchants.set_map("levels", new_levels);
            if hide_tooltip {
                new_enchants.set_bool("show_in_tooltip", false);
            }
            item.components.set_map(component_key, new_enchants);
        }
    }

    if enchantments.as_ref().map_or(false, |l| l.is_empty()) {
        item.components
            .set_bool("minecraft:enchantment_glint_override", true);
    }
}

fn convert_display(item: &mut TransientItemStack, flags: i32) {
    let mut display: Option<NbtMap> = match item.tag.take("display") {
        Some(NbtValue::Compound(m)) => Some(m),
        Some(other) => {
            item.tag.set_generic("display", other);
            None
        }
        None => None,
    };

    if let Some(d) = display.as_mut() {
        let name = d.take("Name");
        if let Some(NbtValue::String(name)) = &name {
            if is_valid_json(name) {
                item.components
                    .set_string("minecraft:custom_name", name.clone());
            }
        }

        // `getList("Lore", STRING)`: a list of anything but strings is no lore.
        let admitted = d.get_list_of("Lore", ObjectType::String).is_some();
        if let (true, Some(NbtValue::List(lore_list))) = (admitted, d.take("Lore")) {
            let valid: Vec<NbtValue> = lore_list
                .into_iter()
                .filter(|entry| entry.as_java_string().is_some_and(is_valid_json))
                .collect();
            item.components.set_list("minecraft:lore", valid);
        }
    }

    // `getNumber("color").intValue()`: a floating colour truncates and saturates, a long wraps.
    let color = display.as_ref().and_then(|d| d.get_number("color"));
    let hide_dye = (flags & TOOLTIP_FLAG_HIDE_DYE) != 0;

    if hide_dye || color.is_some() {
        if color.is_some() {
            if let Some(d) = display.as_mut() {
                d.take("color");
            }
        }
        let mut dyed = NbtMap::new();
        dyed.set_i32(
            "rgb",
            color.map_or(DEFAULT_LEATHER_COLOUR, JavaNumber::int_value),
        );
        if hide_dye {
            dyed.set_bool("show_in_tooltip", false);
        }
        item.components.set_map("minecraft:dyed_color", dyed);
    }

    if let Some(NbtValue::String(loc_name)) = display.as_mut().and_then(|d| d.take("LocName")) {
        item.components.set_string(
            "minecraft:item_name",
            create_translatable_component(&loc_name),
        );
    }

    if item.id == "minecraft:filled_map" {
        if let Some(d) = display.as_mut() {
            if let Some(map_color) = d.take("MapColor") {
                item.components
                    .set_generic("minecraft:map_color", map_color);
            }
        }
    }

    // mirror fixSubTag: keep display only if it still holds anything.
    match display {
        Some(d) if !d.is_empty() => item.tag.set_map("display", d),
        _ => {}
    }
}

fn convert_block_state_predicates(
    item: &mut TransientItemStack,
    tag_key: &str,
    component_key: &str,
    hide_in_tooltip: bool,
) {
    let Some(blocks) = item.tag_remove_list_unchecked(tag_key) else {
        return;
    };

    let mut block_predicates = NbtMap::new();
    if hide_in_tooltip {
        block_predicates.set_bool("show_in_tooltip", false);
    }

    let mut predicates = Vec::with_capacity(blocks.len());
    for block in blocks {
        if let NbtValue::String(s) = &block {
            predicates.push(NbtValue::Compound(convert_block_state_predicate(s)));
        } else {
            predicates.push(block);
        }
    }
    block_predicates.set_list("predicates", predicates);
    item.components.set_map(component_key, block_predicates);
}

fn convert_adventure_mode(item: &mut TransientItemStack, flags: i32) {
    convert_block_state_predicates(
        item,
        "CanDestroy",
        "minecraft:can_break",
        (flags & TOOLTIP_FLAG_HIDE_CAN_DESTROY) != 0,
    );
    convert_block_state_predicates(
        item,
        "CanPlaceOn",
        "minecraft:can_place_on",
        (flags & TOOLTIP_FLAG_HIDE_CAN_PLACE) != 0,
    );
}

fn convert_attribute(input_generic: &NbtValue) -> NbtMap {
    let input = input_generic.as_compound_ref();

    let mut ret = NbtMap::new();
    ret.set_string("name", "");
    ret.set_f64("amount", 0.0);
    ret.set_string("operation", "add_value");

    copy(input, "AttributeName", &mut ret, "type");
    copy(input, "Slot", &mut ret, "slot");
    copy(input, "UUID", &mut ret, "uuid");
    copy(input, "Name", &mut ret, "name");
    copy(input, "Amount", &mut ret, "amount");

    if let Some(inp) = input {
        if inp.has_key("Operation") {
            let operation = match inp.get_int("Operation").unwrap_or(0) {
                1 => "add_multiplied_base",
                2 => "add_multiplied_total",
                _ => "add_value",
            };
            ret.set_string("operation", operation);
        }
    }

    ret
}

fn convert_attributes(item: &mut TransientItemStack, flags: i32) {
    let attributes = item.tag_remove_list_unchecked("AttributeModifiers");
    let mut new_attributes = Vec::new();
    if let Some(list) = attributes {
        for a in &list {
            new_attributes.push(NbtValue::Compound(convert_attribute(a)));
        }
    }

    if !new_attributes.is_empty() {
        let mut new_modifiers = NbtMap::new();
        new_modifiers.set_list("modifiers", new_attributes);
        if (flags & TOOLTIP_FLAG_HIDE_MODIFIERS) != 0 {
            new_modifiers.set_bool("show_in_tooltip", false);
        }
        item.components
            .set_map("minecraft:attribute_modifiers", new_modifiers);
    }
}

fn convert_map(item: &mut TransientItemStack) {
    item.tag_migrate_to_component("map", "minecraft:map_id");

    let Some(decorations) = item.tag_remove_list_unchecked("Decorations") else {
        return;
    };

    let mut new_decorations = NbtMap::new();
    for d in &decorations {
        let dm = d.as_compound_ref();
        // `getString("id", "")`: the marker name is an opaque Java string, kept exactly (it may hold isolated
        // surrogates); only an absent or non-string id defaults to empty.
        let id = dm
            .and_then(|m| m.get_java_string("id"))
            .cloned()
            .unwrap_or_default();
        if new_decorations.has_key(&id) {
            continue;
        }
        let type_id = dm.and_then(|m| m.get_int("type")).unwrap_or(0);
        let x = dm.and_then(|m| m.get_double("x")).unwrap_or(0.0);
        let z = dm.and_then(|m| m.get_double("z")).unwrap_or(0.0);
        let rot = dm.and_then(|m| m.get_double("rot")).unwrap_or(0.0) as f32;

        let mut nd = NbtMap::new();
        nd.set_string("type", convert_map_decoration_id(type_id));
        nd.set_f64("x", x);
        nd.set_f64("z", z);
        nd.set_f32("rotation", rot);
        new_decorations.set_map(&id, nd);
    }

    if !new_decorations.is_empty() {
        item.components
            .set_map("minecraft:map_decorations", new_decorations);
    }
}

fn convert_potion(item: &mut TransientItemStack) {
    let mut potion_contents = NbtMap::new();

    let potion = item.tag_remove_string("Potion");
    if let Some(p) = &potion {
        if p != "minecraft:empty" {
            potion_contents.set_string("potion", p);
        }
    }

    item.migrate_tag_to("CustomPotionColor", &mut potion_contents, "custom_color");
    item.migrate_tag_to(
        "custom_potion_effects",
        &mut potion_contents,
        "custom_effects",
    );

    if !potion_contents.is_empty() {
        item.components
            .set_map("minecraft:potion_contents", potion_contents);
    }
}

fn make_filtered_text(raw: &JavaString, filtered: Option<&JavaString>) -> NbtMap {
    let mut ret = NbtMap::new();
    ret.set_string("raw", raw);
    if let Some(f) = filtered {
        ret.set_string("filtered", f);
    }
    ret
}

fn convert_book_pages(item: &mut TransientItemStack) -> Option<Vec<NbtValue>> {
    let old_pages = item.tag_remove_list_unchecked("pages");
    let filtered_pages = item.tag_remove_map("filtered_pages");

    let old_pages = old_pages?;
    if old_pages.is_empty() {
        return None;
    }

    let mut ret = Vec::with_capacity(old_pages.len());
    for (i, page) in old_pages.iter().enumerate() {
        let page_str = page.as_java_string().cloned().unwrap_or_default();
        let key = i.to_string();
        let filtered = filtered_pages
            .as_ref()
            .and_then(|fp| fp.get_java_string(&key));
        ret.push(NbtValue::Compound(make_filtered_text(&page_str, filtered)));
    }

    Some(ret)
}

fn convert_writable_book(item: &mut TransientItemStack) {
    if let Some(pages) = convert_book_pages(item) {
        let mut book = NbtMap::new();
        book.set_list("pages", pages);
        item.components
            .set_map("minecraft:writable_book_content", book);
    }
}

fn convert_written_book(item: &mut TransientItemStack) {
    let pages = convert_book_pages(item);

    let mut book = NbtMap::new();
    if let Some(p) = pages {
        book.set_list("pages", p);
    }

    let title = item.tag_remove_string("title").unwrap_or_default();
    let filtered_title = item.tag_remove_string("filtered_title");
    book.set_map("title", make_filtered_text(&title, filtered_title.as_ref()));

    book.set_string(
        "author",
        item.tag_remove_string("author").unwrap_or_default(),
    );
    item.migrate_tag_to("resolved", &mut book, "resolved");
    item.migrate_tag_to("generation", &mut book, "generation");

    item.components
        .set_map("minecraft:written_book_content", book);
}

fn convert_mob_bucket(item: &mut TransientItemStack) {
    let mut bucket = NbtMap::new();
    for key in BUCKETED_MOB_TAGS {
        item.migrate_tag_to(key, &mut bucket, key);
    }
    if !bucket.is_empty() {
        item.components
            .set_map("minecraft:bucket_entity_data", bucket);
    }
}

fn convert_compass(item: &mut TransientItemStack) {
    let pos = item.tag_remove_generic("LodestonePos");
    let dim = item.tag_remove_generic("LodestoneDimension");

    if pos.is_none() && dim.is_none() {
        return;
    }

    let mut tracker = NbtMap::new();
    if let (Some(pos), Some(dim)) = (pos, dim) {
        let mut target = NbtMap::new();
        target.set_generic("pos", pos);
        target.set_generic("dimension", dim);
        tracker.set_map("target", target);
    }

    let tracked = item.tag_remove_bool("LodestoneTracked", true);
    if !tracked {
        tracker.set_bool("tracked", false);
    }

    item.components
        .set_map("minecraft:lodestone_tracker", tracker);
}

fn convert_firework_explosion(input: &mut NbtValue) {
    let Some(input) = input.as_compound_mut() else {
        return;
    };

    input.rename_key("Colors", "colors");
    input.rename_key("FadeColors", "fade_colors");
    input.rename_key("Trail", "has_trail");
    input.rename_key("Flicker", "has_twinkle");

    let type_id = input.get_int("Type").unwrap_or(0);
    input.take("Type");

    let shape = match type_id {
        1 => "large_ball",
        2 => "star",
        3 => "creeper",
        4 => "burst",
        _ => "small_ball",
    };
    input.set_string("shape", shape);
}

fn convert_firework_rocket(item: &mut TransientItemStack) {
    let Some(fireworks_generic) = item.tag.take("Fireworks") else {
        return;
    };

    match fireworks_generic {
        NbtValue::Compound(mut fireworks) => {
            let mut new_fireworks = NbtMap::new();
            let flight = fireworks.get_int("Flight").unwrap_or(0);
            new_fireworks.set_byte("flight_duration", flight as i8);

            let mut explosions = match fireworks.take("Explosions") {
                Some(NbtValue::List(l)) => l.items,
                _ => Vec::new(),
            };
            for ex in explosions.iter_mut() {
                convert_firework_explosion(ex);
            }
            new_fireworks.set_list("explosions", explosions);
            item.components
                .set_map("minecraft:fireworks", new_fireworks);

            fireworks.take("Flight");
            if !fireworks.is_empty() {
                item.tag.set_map("Fireworks", fireworks);
            }
        }
        other => {
            let mut new_fireworks = NbtMap::new();
            new_fireworks.set_list("explosions", Vec::new());
            new_fireworks.set_byte("flight_duration", 0);
            item.components
                .set_map("minecraft:fireworks", new_fireworks);
            // Java only read Fireworks (never removed); keep it.
            item.tag.set_generic("Fireworks", other);
        }
    }
}

fn convert_firework_star(item: &mut TransientItemStack) {
    let Some(explosion_generic) = item.tag.take("Explosion") else {
        return;
    };

    match explosion_generic {
        NbtValue::Compound(mut explosion) => {
            let mut copy_val = NbtValue::Compound(explosion.clone());
            convert_firework_explosion(&mut copy_val);
            item.components
                .set_generic("minecraft:firework_explosion", copy_val);

            explosion.take("Type");
            explosion.take("Colors");
            explosion.take("FadeColors");
            explosion.take("Trail");
            explosion.take("Flicker");
            if !explosion.is_empty() {
                item.tag.set_map("Explosion", explosion);
            }
        }
        other => {
            item.components
                .set_generic("minecraft:firework_explosion", other.clone());
            item.tag.set_generic("Explosion", other);
        }
    }
}

fn convert_properties(properties: &NbtMap) -> Vec<NbtValue> {
    let mut ret = Vec::new();
    for key in properties.keys() {
        let Some(values) = properties.get_list_unchecked(&key) else {
            continue;
        };
        for v in values {
            let pm = v.as_compound_ref();
            let value = pm
                .and_then(|m| m.get_java_string("Value"))
                .cloned()
                .unwrap_or_default();
            let signature = pm.and_then(|m| m.get_java_string("Signature")).cloned();

            let mut np = NbtMap::new();
            np.set_string("name", &key);
            np.set_string("value", value);
            if let Some(sig) = signature {
                np.set_string("signature", sig);
            }
            ret.push(NbtValue::Compound(np));
        }
    }
    ret
}

fn convert_profile(input_generic: &NbtValue) -> NbtMap {
    let mut ret = NbtMap::new();

    if let NbtValue::String(name) = input_generic {
        if is_valid_player_name(name) {
            ret.set_string("name", name);
        }
        return ret;
    }

    let input = input_generic.as_compound_ref();
    // `getString("Name", "")`: a present string that is no valid player name is dropped, never defaulted.
    let empty = JavaString::default();
    let name = input.and_then(|m| m.get_java_string("Name")).unwrap_or(&empty);
    if is_valid_player_name(name) {
        ret.set_string("name", name);
    }

    if let Some(id) = input.and_then(|m| m.get("Id")) {
        ret.set_generic("id", id.clone());
    }

    if let Some(props) = input.and_then(|m| m.get_map("Properties")) {
        if !props.is_empty() {
            ret.set_list("properties", convert_properties(props));
        }
    }

    ret
}

fn convert_skull(item: &mut TransientItemStack) {
    let Some(skull_owner) = item.tag_remove_generic("SkullOwner") else {
        return;
    };
    let profile = convert_profile(&skull_owner);
    item.components.set_map("minecraft:profile", profile);
}

/// `ConverterItemStackToDataComponents.convertItem` — the entry point. Returns a
/// new item compound in the 1.20.5 `{id, count, components}` shape.
pub fn convert_item(input: NbtMap) -> NbtMap {
    // `hasKey("id", STRING)` and `hasKey("Count", NUMBER)`: any Java string id is admitted.
    if input.get_java_string("id").is_none() || input.get_number("Count").is_none() {
        return input;
    }

    let mut item = TransientItemStack::new(input);

    item.tag_migrate_int("Damage", "minecraft:damage", 0);
    item.tag_migrate_int("RepairCost", "minecraft:repair_cost", 0);
    item.tag_migrate_to_component("CustomModelData", "minecraft:custom_model_data");

    if let Some(mut block_state_props) = item.tag_remove_map("BlockStateTag") {
        convert_block_state_properties(&mut block_state_props);
        item.components
            .set_map("minecraft:block_state", block_state_props);
    }

    item.tag_migrate_to_component("EntityTag", "minecraft:entity_data");

    if let Some(mut tile) = item.tag_remove_map("BlockEntityTag") {
        convert_tile_entity(&mut tile, &mut item);
        if tile.len() > 1 || (tile.len() == 1 && !tile.has_key("id")) {
            item.components.set_map("minecraft:block_entity_data", tile);
        }
    }

    let flags = item.tag_remove_int("HideFlags", 0);

    if item.tag_remove_int("Unbreakable", 0) != 0 {
        let mut unbreakable = NbtMap::new();
        if (flags & TOOLTIP_FLAG_HIDE_UNBREAKABLE) != 0 {
            unbreakable.set_bool("show_in_tooltip", false);
        }
        item.components
            .set_map("minecraft:unbreakable", unbreakable);
    }

    convert_enchantments(
        &mut item,
        "Enchantments",
        "minecraft:enchantments",
        (flags & TOOLTIP_FLAG_HIDE_ENCHANTMENTS) != 0,
    );

    convert_display(&mut item, flags);
    convert_adventure_mode(&mut item, flags);
    convert_attributes(&mut item, flags);

    if let Some(trim) = item.tag_remove_generic("Trim") {
        let trim = if (flags & TOOLTIP_FLAG_HIDE_UPGRADES) != 0 {
            match trim {
                NbtValue::Compound(mut m) => {
                    m.set_bool("show_in_tooltip", false);
                    NbtValue::Compound(m)
                }
                other => other,
            }
        } else {
            trim
        };
        item.components.set_generic("minecraft:trim", trim);
    }

    if (flags & TOOLTIP_FLAG_HIDE_ADDITIONAL) != 0 {
        item.components
            .set_map("minecraft:hide_additional_tooltip", NbtMap::new());
    }

    // A non-scalar id matches no item case.
    match item.id.as_str().unwrap_or_default() {
        "minecraft:enchanted_book" => convert_enchantments(
            &mut item,
            "StoredEnchantments",
            "minecraft:stored_enchantments",
            (flags & TOOLTIP_FLAG_HIDE_ADDITIONAL) != 0,
        ),
        "minecraft:crossbow" => {
            item.tag_remove_generic("Charged");
            item.tag_migrate_non_empty_list("ChargedProjectiles", "minecraft:charged_projectiles");
        }
        "minecraft:bundle" => item.tag_migrate_non_empty_list("Items", "minecraft:bundle_contents"),
        "minecraft:filled_map" => convert_map(&mut item),
        "minecraft:potion"
        | "minecraft:splash_potion"
        | "minecraft:lingering_potion"
        | "minecraft:tipped_arrow" => convert_potion(&mut item),
        "minecraft:writable_book" => convert_writable_book(&mut item),
        "minecraft:written_book" => convert_written_book(&mut item),
        "minecraft:suspicious_stew" => {
            item.tag_migrate_to_component("effects", "minecraft:suspicious_stew_effects")
        }
        "minecraft:debug_stick" => {
            item.tag_migrate_to_component("DebugProperty", "minecraft:debug_stick_state")
        }
        "minecraft:pufferfish_bucket"
        | "minecraft:salmon_bucket"
        | "minecraft:cod_bucket"
        | "minecraft:tropical_fish_bucket"
        | "minecraft:axolotl_bucket"
        | "minecraft:tadpole_bucket" => convert_mob_bucket(&mut item),
        "minecraft:goat_horn" => {
            item.tag_migrate_to_component("instrument", "minecraft:instrument")
        }
        "minecraft:knowledge_book" => item.tag_migrate_to_component("Recipes", "minecraft:recipes"),
        "minecraft:compass" => convert_compass(&mut item),
        "minecraft:firework_rocket" => convert_firework_rocket(&mut item),
        "minecraft:firework_star" => convert_firework_star(&mut item),
        "minecraft:player_head" => convert_skull(&mut item),
        _ => {}
    }

    item.serialize()
}

// ===========================================================================
// REVERSE: `unconvert_item` — modern `{id, count, components}` -> legacy
// `{id, Count, Damage?, tag}`. The inverse of `convert_item`.
// ===========================================================================

const V3818: i32 = 3818;

/// Reverse map-decoration name -> numeric `type` id (inverse of
/// `convert_map_decoration_id`). Unknown names default to 0 ("player").
fn unconvert_map_decoration_id(name: &str) -> i32 {
    MAP_DECORATION_CONVERSION_TABLE
        .iter()
        .position(|&n| n == name)
        .map(|p| p as i32)
        .unwrap_or(0)
}

/// Reverse banner colour name -> index (inverse of `banner_colour`). Unknown
/// names default to 0 ("white").
fn unconvert_banner_colour(name: &str) -> i32 {
    BANNER_COLOURS
        .iter()
        .position(|&n| n == name)
        .map(|p| p as i32)
        .unwrap_or(0)
}

/// Reverse firework shape name -> numeric `Type` (inverse of the shape switch
/// in `convert_firework_explosion`).
fn unconvert_firework_shape(shape: &str) -> i32 {
    match shape {
        "large_ball" => 1,
        "star" => 2,
        "creeper" => 3,
        "burst" => 4,
        // "small_ball" and anything unknown
        _ => 0,
    }
}

/// Reverse attribute operation name -> numeric (inverse of the operation switch
/// in `convert_attribute`).
fn unconvert_attribute_operation(op: &str) -> i32 {
    match op {
        "add_multiplied_base" => 1,
        "add_multiplied_total" => 2,
        // "add_value" and anything unknown
        _ => 0,
    }
}

/// `{"translate": key}` JSON -> the bare `key` (inverse of
/// `create_translatable_component`). Returns `None` if `input` is not a single
/// `translate` object.
fn extract_translate_key(input: impl nbt::JavaText) -> Option<nbt::JavaString> {
    let v: crate::json::Json = crate::json::parse_lenient(input).ok()?;
    let obj = v.as_object()?;
    match obj.get("translate") {
        Some(crate::json::Json::String(s)) => Some(s.clone()),
        _ => None,
    }
}

/// The working set for the reverse: pull `components` and rebuild `tag`.
struct ReverseItemStack {
    id: JavaString,
    count: i32,
    /// the modern components, drained as they are inverted
    components: NbtMap,
    /// the legacy tag under construction (seeded from `minecraft:custom_data`)
    tag: NbtMap,
    /// reconstructed HideFlags bitfield (0 if no bits set)
    hide_flags: i32,
    /// surviving root fields (everything except id/count/components)
    root: NbtMap,
}

impl ReverseItemStack {
    fn new(mut root: NbtMap) -> Self {
        let id = root.get_java_string("id").cloned().unwrap_or_default();
        // ItemStack.MAP_CODEC accepts omitted count as one, including bare
        // item IDs and component-bearing stacks authored by commands.
        let count = root.get_int("count").unwrap_or(1);

        let components = match root.take("components") {
            Some(NbtValue::Compound(m)) => m,
            _ => NbtMap::new(),
        };
        root.take("id");
        root.take("count");

        // The custom_data component is the escape hatch: its contents are the
        // base tag, restoring all leftover/unknown keys losslessly.
        let mut components = components;
        let tag = match components.take("minecraft:custom_data") {
            Some(NbtValue::Compound(m)) => m,
            _ => NbtMap::new(),
        };

        Self {
            id,
            count,
            components,
            tag,
            hide_flags: 0,
            root,
        }
    }

    /// Take a component, regardless of type.
    fn comp_take(&mut self, key: &str) -> Option<NbtValue> {
        self.components.take(key)
    }

    fn comp_take_map(&mut self, key: &str) -> Option<NbtMap> {
        match self.components.take(key) {
            Some(NbtValue::Compound(m)) => Some(m),
            other => {
                // put it back if it was a non-map, so it can be reported as
                // dropped later
                if let Some(v) = other {
                    self.components.set_generic(key, v);
                }
                None
            }
        }
    }

    fn comp_take_list(&mut self, key: &str) -> Option<Vec<NbtValue>> {
        match self.components.take(key) {
            Some(NbtValue::List(l)) => Some(l.items),
            other => {
                if let Some(v) = other {
                    self.components.set_generic(key, v);
                }
                None
            }
        }
    }

    fn set_hide_flag(&mut self, bit: i32) {
        self.hide_flags |= bit;
    }

    /// Move a component value directly into a legacy tag key.
    fn comp_migrate_to_tag(&mut self, component_key: &str, tag_key: &str) {
        if let Some(v) = self.components.take(component_key) {
            self.tag.set_generic(tag_key, v);
        }
    }

    fn serialize(mut self) -> NbtMap {
        // Anything left in components has no legacy representation: report+drop.
        for key in self.components.keys() {
            report_loss(
                V3818,
                LossKind::ComponentDropped,
                Severity::Loss,
                format!("{}: no legacy tag representation", key.diagnostic()),
            );
        }

        let mut ret = NbtMap::new();
        ret.set_string("id", self.id);
        ret.set_byte("Count", self.count as i8);

        // Re-emit HideFlags if any bit was reconstructed.
        if self.hide_flags != 0 {
            self.tag.set_i32("HideFlags", self.hide_flags);
        }

        if !self.tag.is_empty() {
            ret.set_map("tag", self.tag);
        }

        // Merge surviving root fields, ret entries take priority.
        for (key, value) in self.root {
            if !ret.has_key(&key) {
                ret.set_generic(key, value);
            }
        }

        ret
    }
}

fn report_unconverted_component_fields(component_key: &str, component: &NbtMap, handled: &[&str]) {
    for key in component.keys() {
        if handled.iter().any(|h| *h == key) {
            continue;
        }
        report_loss(
            V3818,
            LossKind::ComponentDropped,
            Severity::Loss,
            format!(
                "{component_key}.{}: no legacy tag representation",
                key.diagnostic()
            ),
        );
    }
}

/// Inverse of `convert_enchantments`: a `{levels:{id->lvl}, show_in_tooltip?}`
/// component back to a legacy list-of-`{id,lvl}` under `tag_key`, plus the hide
/// flag and the empty-glint override (handled by the caller).
fn unconvert_enchantments(
    item: &mut ReverseItemStack,
    component_key: &str,
    tag_key: &str,
    hide_flag: i32,
) {
    let Some(comp) = item.comp_take_map(component_key) else {
        return;
    };

    if comp.get_boolean("show_in_tooltip") == Some(false) {
        item.set_hide_flag(hide_flag);
    }

    if let Some(levels) = comp.get_map("levels") {
        let mut list = Vec::new();
        for key in levels.keys() {
            let lvl = levels.get_int(&key).unwrap_or(0);
            let mut e = NbtMap::new();
            e.set_string("id", &key);
            // Forward stored Enchantments lvl as int; legacy used short. Use
            // short to match vanilla pre-1.20.5 storage.
            e.set_short("lvl", lvl.clamp(i16::MIN as i32, i16::MAX as i32) as i16);
            list.push(NbtValue::Compound(e));
        }
        if !list.is_empty() {
            item.tag.set_list(tag_key, list);
        }
    }
    report_unconverted_component_fields(component_key, &comp, &["levels", "show_in_tooltip"]);
}

/// Inverse of `convert_display`: rebuild the legacy `display` compound from the
/// custom_name / item_name / lore / dyed_color components and the map color.
fn unconvert_display(item: &mut ReverseItemStack) {
    // Start from whatever `display` may already be in the tag (rare — forward
    // re-stores a display only if it still had leftover keys).
    let mut display = match item.tag.take("display") {
        Some(NbtValue::Compound(m)) => m,
        Some(other) => {
            item.tag.set_generic("display", other);
            NbtMap::new()
        }
        None => NbtMap::new(),
    };

    // custom_name -> display.Name (forward stored the raw JSON string).
    if let Some(NbtValue::String(name)) = item.comp_take("minecraft:custom_name") {
        display.set_string("Name", name);
    }

    // lore -> display.Lore (list of JSON strings).
    if let Some(lore) = item.comp_take_list("minecraft:lore") {
        display.set_list("Lore", lore);
    }

    // item_name -> display.LocName (forward applied createTranslatableComponent;
    // invert by extracting the translate key). If it is not a translate object,
    // it cannot be represented as a legacy LocName -> drop+report.
    if let Some(NbtValue::String(item_name)) = item.comp_take("minecraft:item_name") {
        if let Some(key) = extract_translate_key(&item_name) {
            display.set_string("LocName", key);
        } else {
            report_loss(
                V3818,
                LossKind::ComponentDropped,
                Severity::Loss,
                "minecraft:item_name: not a translatable component, no legacy LocName form",
            );
        }
    }

    // dyed_color -> display.color (+ hide-dye flag).
    if let Some(dyed) = item.comp_take_map("minecraft:dyed_color") {
        if dyed.get_boolean("show_in_tooltip") == Some(false) {
            item.set_hide_flag(TOOLTIP_FLAG_HIDE_DYE);
        }
        if let Some(rgb) = dyed.get_int("rgb") {
            display.set_i32("color", rgb);
        }
        report_unconverted_component_fields(
            "minecraft:dyed_color",
            &dyed,
            &["rgb", "show_in_tooltip"],
        );
    }

    // map_color -> display.MapColor (filled_map only on the forward path).
    if let Some(map_color) = item.comp_take("minecraft:map_color") {
        display.set_generic("MapColor", map_color);
    }

    if !display.is_empty() {
        item.tag.set_map("display", display);
    }
}

/// Inverse of `convert_block_state_predicate`: a `{blocks, state?, nbt?}` map
/// back to the `name[props]{nbt}` predicate string.
fn legacy_property_value(value: &NbtValue) -> Option<&JavaString> {
    match value {
        NbtValue::String(value) => Some(value),
        NbtValue::Compound(range) => {
            let min = range.get_java_string("min")?;
            (range.get_java_string("max") == Some(min)).then_some(min)
        }
        _ => None,
    }
}

fn unconvert_block_state_predicate(predicate: &NbtMap, block: &JavaString) -> JavaString {
    let mut out = nbt::JavaStringBuilder::new();
    out.push_str(block);
    if let Some(state) = predicate.get_map("state") {
        let mut first = true;
        for (key, value) in state.iter() {
            if let Some(value) = legacy_property_value(value) {
                out.push(if first { '[' } else { ',' });
                first = false;
                out.push_str(key);
                out.push('=');
                out.push_str(value);
            }
        }
        if !first {
            out.push(']');
        }
    }
    match predicate.get("nbt") {
        Some(NbtValue::String(nbt)) => out.push_str(nbt),
        Some(NbtValue::Compound(nbt)) => {
            out.push_str(&crate::nbt::snbt::compound_to_snbt(nbt));
        }
        _ => {}
    }
    out.finish()
}

fn append_legacy_block_predicate(predicate: &NbtMap, list: &mut Vec<NbtValue>) {
    if ["components", "predicates"].iter().any(|key| {
        predicate
            .get_map(*key)
            .is_some_and(|matcher| !matcher.is_empty())
    }) {
        report_loss(
            V3818,
            LossKind::UnsupportedInTarget,
            Severity::Loss,
            "block predicate component matchers have no legacy representation; omitted the rule",
        );
        return;
    }
    // A range cannot be represented by the old command's exact property matcher.
    // Dropping that constraint would silently grant use on additional blocks.
    if predicate.get_map("state").is_some_and(|state| {
        state
            .iter()
            .any(|(_, value)| legacy_property_value(value).is_none())
    }) {
        report_loss(
            V3818,
            LossKind::UnsupportedInTarget,
            Severity::Loss,
            "block predicate state ranges have no legacy exact-property representation; omitted the rule",
        );
        return;
    }
    let mut append = |block: &JavaString| {
        list.push(NbtValue::String(unconvert_block_state_predicate(
            predicate, block,
        )));
    };
    match predicate.get("blocks") {
        Some(NbtValue::String(block)) => append(block),
        Some(NbtValue::List(blocks)) => {
            for block in blocks {
                if let NbtValue::String(block) = block {
                    append(block);
                }
            }
        }
        _ => report_loss(
            V3818,
            LossKind::UnsupportedInTarget,
            Severity::Loss,
            "block predicate without a block selector has no legacy representation; omitted the rule",
        ),
    }
}

/// Inverse of `convert_block_state_predicates`: a `{predicates:[...],
/// show_in_tooltip?}` component back to the legacy list-of-strings under
/// `tag_key`, plus the hide flag.
fn unconvert_block_state_predicates(
    item: &mut ReverseItemStack,
    component_key: &str,
    tag_key: &str,
    hide_flag: i32,
) {
    let Some(comp) = item.comp_take_map(component_key) else {
        return;
    };

    if comp.get_boolean("show_in_tooltip") == Some(false) {
        item.set_hide_flag(hide_flag);
    }

    let mut list = Vec::new();
    if let Some(predicates) = comp.get_list_unchecked("predicates") {
        for p in predicates {
            if let NbtValue::Compound(pm) = p {
                append_legacy_block_predicate(pm, &mut list);
            } else {
                list.push(p.clone());
            }
        }
        report_unconverted_component_fields(
            component_key,
            &comp,
            &["predicates", "show_in_tooltip"],
        );
    } else {
        append_legacy_block_predicate(&comp, &mut list);
        report_unconverted_component_fields(
            component_key,
            &comp,
            &[
                "blocks",
                "state",
                "nbt",
                "components",
                "predicates",
                "show_in_tooltip",
            ],
        );
    }
    item.tag.set_list(tag_key, list);
}

/// Inverse of `convert_attribute`: a modern modifier back to the legacy form.
fn unconvert_attribute(input: &NbtValue) -> NbtMap {
    let inp = input.as_compound_ref();
    let mut ret = NbtMap::new();

    if let Some(m) = inp {
        if let Some(v) = m.get("type") {
            ret.set_generic("AttributeName", v.clone());
        }
        if let Some(v) = m.get("slot") {
            ret.set_generic("Slot", v.clone());
        }
        if let Some(v) = m.get("uuid") {
            ret.set_generic("UUID", v.clone());
        }
        if let Some(v) = m.get("name") {
            ret.set_generic("Name", v.clone());
        }
        if let Some(v) = m.get("amount") {
            ret.set_generic("Amount", v.clone());
        }
        if let Some(op) = m.get_java_string("operation").and_then(nbt::JavaString::as_str) {
            ret.set_i32("Operation", unconvert_attribute_operation(op));
        }
    }

    ret
}

/// Inverse of `convert_attributes`.
fn unconvert_attributes(item: &mut ReverseItemStack) {
    let Some(comp) = item.comp_take_map("minecraft:attribute_modifiers") else {
        return;
    };

    if comp.get_boolean("show_in_tooltip") == Some(false) {
        item.set_hide_flag(TOOLTIP_FLAG_HIDE_MODIFIERS);
    }

    if let Some(modifiers) = comp.get_list_unchecked("modifiers") {
        let mut list = Vec::with_capacity(modifiers.len());
        for m in modifiers {
            list.push(NbtValue::Compound(unconvert_attribute(m)));
        }
        item.tag.set_list("AttributeModifiers", list);
    }
    report_unconverted_component_fields(
        "minecraft:attribute_modifiers",
        &comp,
        &["modifiers", "show_in_tooltip"],
    );
}

/// Inverse of `convert_tile_entity` sub-components -> rebuild a `BlockEntityTag`.
/// `tile` is the base tag (from `minecraft:block_entity_data` if present, else
/// a fresh compound). Returns whether anything tile-entity-related was found.
fn unconvert_tile_entity(item: &mut ReverseItemStack, tile: &mut NbtMap) -> bool {
    let mut found = false;

    if let Some(lock) = item.comp_take("minecraft:lock") {
        tile.set_generic("Lock", lock);
        found = true;
    }

    if let Some(container_loot) = item.comp_take_map("minecraft:container_loot") {
        if let Some(loot_table) = container_loot.get("loot_table") {
            tile.set_generic("LootTable", loot_table.clone());
        }
        if let Some(seed) = container_loot.get_long("seed") {
            if seed != 0 {
                tile.set_i64("LootTableSeed", seed);
            }
        }
        found = true;
        report_unconverted_component_fields(
            "minecraft:container_loot",
            &container_loot,
            &["loot_table", "seed"],
        );
    }

    // note_block_sound (skull), pot_decorations/item (decorated_pot),
    // banner_patterns/base_color (banner), bees (beehive), container (chests &
    // decorated_pot). These are unambiguous keys, so we invert each regardless
    // of the recorded id.
    if let Some(v) = item.comp_take("minecraft:note_block_sound") {
        tile.set_generic("note_block_sound", v);
        found = true;
    }

    if let Some(v) = item.comp_take("minecraft:pot_decorations") {
        tile.set_generic("sherds", v);
        found = true;
    }

    if let Some(v) = item.comp_take("minecraft:banner_patterns") {
        tile.set_generic("patterns", v);
        found = true;
    }

    if let Some(NbtValue::String(base_color)) = item.comp_take("minecraft:base_color") {
        tile.set_i32(
            "Base",
            base_color
                .as_str()
                .map(unconvert_banner_colour)
                .unwrap_or(0),
        );
        found = true;
    }

    if let Some(v) = item.comp_take("minecraft:bees") {
        tile.set_generic("bees", v);
        found = true;
    }

    // container: list of {slot, item}. For a decorated_pot the forward used a
    // single {slot:0, item} -> tile.item; for chests/shulkers etc. -> tile.Items
    // with Slot restored. We disambiguate by id when present, else default to
    // the Items form (the common container case).
    if let Some(container) = item.comp_take_list("minecraft:container") {
        // The forward omits block_entity_data when only its id remains. The
        // parent item still owns the block identity needed to select the old
        // single-item pot schema instead of a normal container's Items list.
        let decorated_pot = tile
            .get_java_string("id")
            .unwrap_or(&item.id)
            .as_str()
            .is_some_and(|id| correct_namespace(id) == "minecraft:decorated_pot");
        if decorated_pot {
            // single item back to tile.item
            if let Some(first) = container.into_iter().next() {
                if let NbtValue::Compound(mut wrapped) = first {
                    if let Some(it) = wrapped.take("item") {
                        tile.set_generic("item", it);
                    }
                }
            }
        } else {
            let mut items = Vec::with_capacity(container.len());
            for entry in container {
                if let NbtValue::Compound(mut wrapped) = entry {
                    let slot = wrapped.get_int("slot").unwrap_or(0) & 0xFF;
                    match wrapped.take("item") {
                        Some(NbtValue::Compound(mut it)) => {
                            it.set_byte("Slot", slot as i8);
                            items.push(NbtValue::Compound(it));
                        }
                        Some(other) => items.push(other),
                        None => {}
                    }
                } else {
                    items.push(entry);
                }
            }
            if !items.is_empty() {
                tile.set_list("Items", items);
            }
        }
        found = true;
    }

    found
}

/// Inverse of `convert_map`: map_id + map_decorations -> tag.map + Decorations.
fn unconvert_map(item: &mut ReverseItemStack) {
    item.comp_migrate_to_tag("minecraft:map_id", "map");

    if let Some(decorations) = item.comp_take_map("minecraft:map_decorations") {
        let mut list = Vec::new();
        for id in decorations.keys() {
            let Some(d) = decorations.get_map(&id) else {
                continue;
            };
            let mut nd = NbtMap::new();
            nd.set_string("id", &id);
            let type_name = d.get_java_string("type").and_then(nbt::JavaString::as_str).unwrap_or("player");
            nd.set_i32("type", unconvert_map_decoration_id(type_name));
            nd.set_f64("x", d.get_double("x").unwrap_or(0.0));
            nd.set_f64("z", d.get_double("z").unwrap_or(0.0));
            // forward stored rotation as float; legacy used double "rot".
            nd.set_f64("rot", d.get_double("rotation").unwrap_or(0.0));
            list.push(NbtValue::Compound(nd));
        }
        if !list.is_empty() {
            item.tag.set_list("Decorations", list);
        }
        for id in decorations.keys() {
            if let Some(d) = decorations.get_map(&id) {
                report_unconverted_component_fields(
                    &format!("minecraft:map_decorations.{}", id.diagnostic()),
                    d,
                    &["type", "x", "z", "rotation"],
                );
            }
        }
    }
}

/// Inverse of `convert_potion`.
fn unconvert_potion(item: &mut ReverseItemStack) {
    let Some(contents) = item.comp_take_map("minecraft:potion_contents") else {
        return;
    };

    if let Some(potion) = contents.get_java_string("potion") {
        item.tag.set_string("Potion", potion);
    }
    if let Some(color) = contents.get("custom_color") {
        item.tag.set_generic("CustomPotionColor", color.clone());
    }
    if let Some(effects) = contents.get("custom_effects") {
        item.tag
            .set_generic("custom_potion_effects", effects.clone());
    }
    report_unconverted_component_fields(
        "minecraft:potion_contents",
        &contents,
        &["potion", "custom_color", "custom_effects"],
    );
}

/// Inverse of `make_filtered_text` -> (raw, filtered).
fn unmake_filtered_text(m: &NbtMap) -> (JavaString, Option<JavaString>) {
    let raw = m.get_java_string("raw").cloned().unwrap_or_default();
    let filtered = m.get_java_string("filtered").cloned();
    (raw, filtered)
}

/// Inverse of `convert_book_pages`: a list of `{raw, filtered?}` back to legacy
/// `pages` (list of strings) and `filtered_pages` (index->string map).
fn unconvert_book_pages(pages: &[NbtValue]) -> (Vec<NbtValue>, NbtMap) {
    let mut old_pages = Vec::with_capacity(pages.len());
    let mut filtered_pages = NbtMap::new();
    for (i, p) in pages.iter().enumerate() {
        if let NbtValue::Compound(m) = p {
            let (raw, filtered) = unmake_filtered_text(m);
            old_pages.push(NbtValue::String(raw));
            if let Some(f) = filtered {
                filtered_pages.set_string(&i.to_string(), f);
            }
        } else {
            old_pages.push(p.clone());
        }
    }
    (old_pages, filtered_pages)
}

/// Inverse of `convert_writable_book`.
fn unconvert_writable_book(item: &mut ReverseItemStack) {
    let Some(book) = item.comp_take_map("minecraft:writable_book_content") else {
        return;
    };
    if let Some(pages) = book.get_list_unchecked("pages") {
        let (old_pages, filtered) = unconvert_book_pages(pages);
        if !old_pages.is_empty() {
            item.tag.set_list("pages", old_pages);
        }
        if !filtered.is_empty() {
            item.tag.set_map("filtered_pages", filtered);
        }
    }
    report_unconverted_component_fields("minecraft:writable_book_content", &book, &["pages"]);
}

/// Inverse of `convert_written_book`.
fn unconvert_written_book(item: &mut ReverseItemStack) {
    let Some(book) = item.comp_take_map("minecraft:written_book_content") else {
        return;
    };

    if let Some(pages) = book.get_list_unchecked("pages") {
        let (old_pages, filtered) = unconvert_book_pages(pages);
        if !old_pages.is_empty() {
            item.tag.set_list("pages", old_pages);
        }
        if !filtered.is_empty() {
            item.tag.set_map("filtered_pages", filtered);
        }
    }

    if let Some(title) = book.get("title") {
        match title {
            NbtValue::Compound(title) => {
                let (raw, filtered) = unmake_filtered_text(title);
                item.tag.set_string("title", raw);
                if let Some(f) = filtered {
                    item.tag.set_string("filtered_title", f);
                }
            }
            NbtValue::String(title) => item.tag.set_string("title", title),
            _ => {}
        }
    }

    if let Some(author) = book.get_java_string("author") {
        item.tag.set_string("author", author);
    }
    if let Some(resolved) = book.get("resolved") {
        item.tag.set_generic("resolved", resolved.clone());
    }
    if let Some(generation) = book.get("generation") {
        item.tag.set_generic("generation", generation.clone());
    }
    report_unconverted_component_fields(
        "minecraft:written_book_content",
        &book,
        &["pages", "title", "author", "resolved", "generation"],
    );
}

/// Inverse of `convert_mob_bucket`.
fn unconvert_mob_bucket(item: &mut ReverseItemStack) {
    let Some(bucket) = item.comp_take_map("minecraft:bucket_entity_data") else {
        return;
    };
    for key in BUCKETED_MOB_TAGS {
        if let Some(v) = bucket.get(key) {
            item.tag.set_generic(key, v.clone());
        }
    }
    report_unconverted_component_fields(
        "minecraft:bucket_entity_data",
        &bucket,
        &BUCKETED_MOB_TAGS,
    );
}

/// Inverse of `convert_compass`.
fn unconvert_compass(item: &mut ReverseItemStack) {
    let Some(tracker) = item.comp_take_map("minecraft:lodestone_tracker") else {
        return;
    };

    if let Some(target) = tracker.get_map("target") {
        if let Some(pos) = target.get("pos") {
            item.tag.set_generic("LodestonePos", pos.clone());
        }
        if let Some(dim) = target.get("dimension") {
            item.tag.set_generic("LodestoneDimension", dim.clone());
        }
    }

    // forward only wrote tracked=false; the legacy default is true. So write
    // LodestoneTracked only if explicitly false.
    if tracker.get_boolean("tracked") == Some(false) {
        item.tag.set_bool("LodestoneTracked", false);
    }
    report_unconverted_component_fields(
        "minecraft:lodestone_tracker",
        &tracker,
        &["target", "tracked"],
    );
}

/// Inverse of `convert_firework_explosion`: rename keys + shape->Type, in place.
fn unconvert_firework_explosion(input: &mut NbtValue) {
    let Some(input) = input.as_compound_mut() else {
        return;
    };

    input.rename_key("colors", "Colors");
    input.rename_key("fade_colors", "FadeColors");
    input.rename_key("has_trail", "Trail");
    input.rename_key("has_twinkle", "Flicker");

    if let Some(shape) = input.get_java_string("shape").and_then(nbt::JavaString::as_str).map(str::to_string) {
        input.take("shape");
        input.set_i32("Type", unconvert_firework_shape(&shape));
    }
}

/// Inverse of `convert_firework_rocket`.
fn unconvert_firework_rocket(item: &mut ReverseItemStack) {
    let Some(fw) = item.comp_take_map("minecraft:fireworks") else {
        return;
    };

    // Merge into an existing Fireworks tag if the forward left one behind.
    let mut fireworks = match item.tag.take("Fireworks") {
        Some(NbtValue::Compound(m)) => m,
        Some(other) => {
            item.tag.set_generic("Fireworks", other);
            NbtMap::new()
        }
        None => NbtMap::new(),
    };

    if let Some(flight) = fw.get_int("flight_duration") {
        fireworks.set_i32("Flight", flight);
    }

    if let Some(explosions) = fw.get_list_unchecked("explosions") {
        let mut list = Vec::with_capacity(explosions.len());
        for ex in explosions {
            let mut ex = ex.clone();
            unconvert_firework_explosion(&mut ex);
            list.push(ex);
        }
        fireworks.set_list("Explosions", list);
    }
    report_unconverted_component_fields(
        "minecraft:fireworks",
        &fw,
        &["flight_duration", "explosions"],
    );

    if !fireworks.is_empty() {
        item.tag.set_map("Fireworks", fireworks);
    }
}

/// Inverse of `convert_firework_star`.
fn unconvert_firework_star(item: &mut ReverseItemStack) {
    let Some(explosion) = item.comp_take("minecraft:firework_explosion") else {
        return;
    };

    // Merge into an existing Explosion tag if the forward left one behind.
    let existing = match item.tag.take("Explosion") {
        Some(NbtValue::Compound(m)) => Some(m),
        Some(other) => {
            item.tag.set_generic("Explosion", other);
            None
        }
        None => None,
    };

    match explosion {
        NbtValue::Compound(m) => {
            let mut copy = NbtValue::Compound(m);
            unconvert_firework_explosion(&mut copy);
            if let NbtValue::Compound(mut new_explosion) = copy {
                if let Some(existing) = existing {
                    // keep any leftover keys the forward re-stored
                    for key in existing.keys() {
                        if !new_explosion.has_key(&key) {
                            if let Some(v) = existing.get(&key) {
                                new_explosion.set_generic(&key, v.clone());
                            }
                        }
                    }
                }
                item.tag.set_map("Explosion", new_explosion);
            }
        }
        other => {
            item.tag.set_generic("Explosion", other);
        }
    }
}

/// Inverse of `convert_properties`: list-of-`{name, value, signature?}` back to
/// a `{name -> [{Value, Signature?}]}` map.
fn unconvert_properties(properties: &[NbtValue]) -> NbtMap {
    let mut ret = NbtMap::new();
    for p in properties {
        let Some(pm) = p.as_compound_ref() else {
            continue;
        };
        let name = pm.get_java_string("name").cloned().unwrap_or_default();
        let value = pm.get_java_string("value").cloned().unwrap_or_default();
        let signature = pm.get_java_string("signature").cloned();

        let mut entry = NbtMap::new();
        entry.set_string("Value", value);
        if let Some(sig) = signature {
            entry.set_string("Signature", sig);
        }

        match ret.get_list_unchecked_mut(&name) {
            Some(list) => list.push(NbtValue::Compound(entry)),
            None => ret.set_list(&name, vec![NbtValue::Compound(entry)]),
        }
    }
    ret
}

/// Inverse of `convert_profile` -> a legacy `SkullOwner` value (string or
/// compound).
fn unconvert_profile(profile: &NbtMap) -> NbtValue {
    let has_id = profile.has_key("id");
    let has_props = profile.get_map("properties").is_some()
        || matches!(profile.get("properties"), Some(NbtValue::List(_)));

    // forward emitted a bare {name} when the source was a string; restore the
    // string form when only a name is present.
    if !has_id && !has_props {
        if let Some(name) = profile.get_java_string("name") {
            return NbtValue::String(name.into());
        }
        // empty profile -> empty compound
        return NbtValue::Compound(NbtMap::new());
    }

    let mut ret = NbtMap::new();
    if let Some(name) = profile.get_java_string("name") {
        ret.set_string("Name", name);
    }
    if let Some(id) = profile.get("id") {
        ret.set_generic("Id", id.clone());
    }
    if let Some(props) = profile.get_list_unchecked("properties") {
        ret.set_map("Properties", unconvert_properties(props));
    }
    NbtValue::Compound(ret)
}

/// Inverse of `convert_skull`.
fn unconvert_skull(item: &mut ReverseItemStack) {
    let Some(profile) = item.comp_take_map("minecraft:profile") else {
        return;
    };
    item.tag
        .set_generic("SkullOwner", unconvert_profile(&profile));
    report_unconverted_component_fields(
        "minecraft:profile",
        &profile,
        &["name", "id", "properties"],
    );
}

/// Inverse of `convert_item`: modern `{id, count, components}` -> legacy
/// `{id, Count, Damage?, tag}`. The `minecraft:custom_data` component is the
/// escape hatch — its contents become the base `tag`, then each known component
/// is un-squashed back to its legacy `tag` key. Components with no legacy
/// representation are dropped and reported via report_loss.
pub fn unconvert_item(input: NbtMap) -> NbtMap {
    // Empty optional stacks stay empty. A modern stack may contain only `id`:
    // its codec defaults the omitted `count` to one. Distinguish that accepted
    // shape from an already-legacy stack by its explicit `Count` field.
    if !input.has_key("count")
        && !input.has_key("components")
        && (input.has_key("Count") || !input.has_key("id"))
    {
        return input;
    }

    let mut item = ReverseItemStack::new(input);

    // V3818 moved durability from tag.Damage to a component. Restore only
    // that field here; the pre-flattening root Damage short belongs to V1451.
    item.comp_migrate_to_tag("minecraft:damage", "Damage");
    item.comp_migrate_to_tag("minecraft:repair_cost", "RepairCost");
    item.comp_migrate_to_tag("minecraft:custom_model_data", "CustomModelData");

    // block_state -> BlockStateTag. The forward stringified numeric/boolean
    // values; we cannot recover their original numeric types, so the round-trip
    // is exact only for already-string values. Report as approximated.
    if let Some(bs) = item.comp_take_map("minecraft:block_state") {
        report_loss(
            V3818,
            LossKind::ComponentDropped,
            Severity::Approximated,
            "minecraft:block_state: restored BlockStateTag with stringified property values",
        );
        item.tag.set_map("BlockStateTag", bs);
    }

    item.comp_migrate_to_tag("minecraft:entity_data", "EntityTag");

    // --- block entity data + its sub-components -> BlockEntityTag ---
    let mut tile = match item.comp_take_map("minecraft:block_entity_data") {
        Some(m) => m,
        None => NbtMap::new(),
    };
    let tile_found = unconvert_tile_entity(&mut item, &mut tile);
    if !tile.is_empty() && (tile.len() > 1 || tile_found || !tile.has_key("id")) {
        item.tag.set_map("BlockEntityTag", tile);
    }

    // --- unbreakable ---
    if let Some(unbreakable) = item.comp_take_map("minecraft:unbreakable") {
        item.tag.set_i32("Unbreakable", 1);
        if unbreakable.get_boolean("show_in_tooltip") == Some(false) {
            item.set_hide_flag(TOOLTIP_FLAG_HIDE_UNBREAKABLE);
        }
    }

    // --- enchantments / glint ---
    unconvert_enchantments(
        &mut item,
        "minecraft:enchantments",
        "Enchantments",
        TOOLTIP_FLAG_HIDE_ENCHANTMENTS,
    );
    // enchantment_glint_override(true) was the forward's signal for an empty
    // Enchantments list; there is no legacy tag for it. Drop+report if present.
    if item
        .comp_take("minecraft:enchantment_glint_override")
        .is_some()
    {
        report_loss(
            V3818,
            LossKind::ComponentDropped,
            Severity::Loss,
            "minecraft:enchantment_glint_override: no legacy tag representation",
        );
    }

    unconvert_display(&mut item);
    unconvert_block_state_predicates(
        &mut item,
        "minecraft:can_break",
        "CanDestroy",
        TOOLTIP_FLAG_HIDE_CAN_DESTROY,
    );
    unconvert_block_state_predicates(
        &mut item,
        "minecraft:can_place_on",
        "CanPlaceOn",
        TOOLTIP_FLAG_HIDE_CAN_PLACE,
    );
    unconvert_attributes(&mut item);

    // trim -> tag.Trim (+ hide-upgrades flag if show_in_tooltip=false).
    if let Some(mut trim) = item.comp_take("minecraft:trim") {
        if let NbtValue::Compound(m) = &mut trim {
            if m.get_boolean("show_in_tooltip") == Some(false) {
                item.set_hide_flag(TOOLTIP_FLAG_HIDE_UPGRADES);
                m.take("show_in_tooltip");
            }
        }
        item.tag.set_generic("Trim", trim);
    }

    // hide_additional_tooltip -> HideFlags bit (no other legacy form).
    if item
        .comp_take("minecraft:hide_additional_tooltip")
        .is_some()
    {
        item.set_hide_flag(TOOLTIP_FLAG_HIDE_ADDITIONAL);
    }

    // --- per-item handlers, mirroring the forward switch ---
    match item.id.as_str().unwrap_or_default() {
        "minecraft:enchanted_book" => unconvert_enchantments(
            &mut item,
            "minecraft:stored_enchantments",
            "StoredEnchantments",
            TOOLTIP_FLAG_HIDE_ADDITIONAL,
        ),
        "minecraft:crossbow" => {
            // forward dropped Charged and moved ChargedProjectiles.
            item.comp_migrate_to_tag("minecraft:charged_projectiles", "ChargedProjectiles");
        }
        "minecraft:bundle" => {
            item.comp_migrate_to_tag("minecraft:bundle_contents", "Items");
        }
        "minecraft:filled_map" => unconvert_map(&mut item),
        "minecraft:potion"
        | "minecraft:splash_potion"
        | "minecraft:lingering_potion"
        | "minecraft:tipped_arrow" => unconvert_potion(&mut item),
        "minecraft:writable_book" => unconvert_writable_book(&mut item),
        "minecraft:written_book" => unconvert_written_book(&mut item),
        "minecraft:suspicious_stew" => {
            item.comp_migrate_to_tag("minecraft:suspicious_stew_effects", "effects");
        }
        "minecraft:debug_stick" => {
            item.comp_migrate_to_tag("minecraft:debug_stick_state", "DebugProperty");
        }
        "minecraft:pufferfish_bucket"
        | "minecraft:salmon_bucket"
        | "minecraft:cod_bucket"
        | "minecraft:tropical_fish_bucket"
        | "minecraft:axolotl_bucket"
        | "minecraft:tadpole_bucket" => unconvert_mob_bucket(&mut item),
        "minecraft:goat_horn" => {
            item.comp_migrate_to_tag("minecraft:instrument", "instrument");
        }
        "minecraft:knowledge_book" => {
            item.comp_migrate_to_tag("minecraft:recipes", "Recipes");
        }
        "minecraft:compass" => unconvert_compass(&mut item),
        "minecraft:firework_rocket" => unconvert_firework_rocket(&mut item),
        "minecraft:firework_star" => unconvert_firework_star(&mut item),
        "minecraft:player_head" => unconvert_skull(&mut item),
        _ => {}
    }

    item.serialize()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_block_state_booleans_use_boxed_byte_narrowing() {
        for (value, expected) in [
            (NbtValue::Double(2_147_483_648.0), "true"),
            (NbtValue::Double(-2_147_483_649.0), "false"),
            (NbtValue::Float(2_147_483_648.0), "true"),
            (NbtValue::Double(-0.5), "false"),
            (NbtValue::Long(256), "false"),
        ] {
            let mut properties = NbtMap::new();
            properties.set_generic("powered", value.clone());
            let mut tag = NbtMap::new();
            tag.set_map("BlockStateTag", properties);
            let mut stack = item("minecraft:lever", 1);
            stack.set_map("tag", tag);
            let converted = convert_item(stack);
            assert_eq!(
                converted
                    .get_map("components")
                    .unwrap()
                    .get_map("minecraft:block_state")
                    .unwrap()
                    .get_java_string("powered").and_then(nbt::JavaString::as_str),
                Some(expected),
                "{value:?}",
            );
        }
    }

    fn item(id: &str, count: i8) -> NbtMap {
        let mut m = NbtMap::new();
        m.set_string("id", id);
        m.set_byte("Count", count);
        m
    }

    #[test]
    fn damage_and_repair_migrate_to_components() {
        let mut it = item("minecraft:diamond_sword", 1);
        let mut tag = NbtMap::new();
        tag.set_i32("Damage", 5);
        tag.set_i32("RepairCost", 3);
        it.set_map("tag", tag);

        let out = convert_item(it.clone());
        assert_eq!(out.get_java_string("id").and_then(nbt::JavaString::as_str), Some("minecraft:diamond_sword"));
        assert_eq!(out.get_long("count"), Some(1));
        let comps = out.get_map("components").expect("components");
        assert_eq!(comps.get_long("minecraft:damage"), Some(5));
        assert_eq!(comps.get_long("minecraft:repair_cost"), Some(3));
        assert!(out.get_map("tag").is_none());
    }

    #[test]
    fn enchantments_become_levels_map() {
        let mut it = item("minecraft:diamond_sword", 1);
        let mut tag = NbtMap::new();
        let mut ench = NbtMap::new();
        ench.set_string("id", "minecraft:sharpness");
        ench.set_short("lvl", 5);
        tag.set_list("Enchantments", vec![NbtValue::Compound(ench)]);
        it.set_map("tag", tag);

        let out = convert_item(it.clone());
        let comps = out.get_map("components").unwrap();
        let levels = comps
            .get_map("minecraft:enchantments")
            .unwrap()
            .get_map("levels")
            .unwrap();
        assert_eq!(levels.get_long("minecraft:sharpness"), Some(5));
    }

    #[test]
    fn block_entity_chest_items_become_container() {
        // a shulker box item carrying a chest's worth of items in BlockEntityTag
        let mut inner_item = NbtMap::new();
        inner_item.set_string("id", "minecraft:stone");
        inner_item.set_byte("Count", 1);
        inner_item.set_byte("Slot", 2);

        let mut be = NbtMap::new();
        be.set_string("id", "minecraft:shulker_box");
        be.set_list("Items", vec![NbtValue::Compound(inner_item)]);

        let mut it = item("minecraft:shulker_box", 1);
        let mut tag = NbtMap::new();
        tag.set_map("BlockEntityTag", be);
        it.set_map("tag", tag);

        let out = convert_item(it.clone());
        let comps = out.get_map("components").unwrap();
        let container = comps.get_list_unchecked("minecraft:container").unwrap();
        let slot0 = container[0].as_compound_ref().unwrap();
        assert_eq!(slot0.get_long("slot"), Some(2));
        assert_eq!(
            slot0.get_map("item").unwrap().get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:stone")
        );
        // Slot key stripped from the inner item
        assert!(slot0.get_map("item").unwrap().get("Slot").is_none());
    }

    #[test]
    fn leftover_tag_becomes_custom_data() {
        let mut it = item("minecraft:stone", 1);
        let mut tag = NbtMap::new();
        tag.set_string("MyCustomKey", "hello");
        it.set_map("tag", tag);

        let out = convert_item(it.clone());
        let comps = out.get_map("components").unwrap();
        let custom = comps.get_map("minecraft:custom_data").unwrap();
        assert_eq!(custom.get_java_string("MyCustomKey").and_then(nbt::JavaString::as_str), Some("hello"));
    }

    #[test]
    fn no_tag_no_components() {
        let it = item("minecraft:stone", 1);
        let out = convert_item(it.clone());
        assert!(out.get_map("components").is_none());
        assert_eq!(out.get_long("count"), Some(1));
    }

    // ===================================================================
    // REVERSE round-trip tests: unconvert_item(convert_item(x)) == x
    // ===================================================================

    /// Convenience: forward then reverse.
    fn round_trip(it: &NbtMap) -> NbtMap {
        unconvert_item(convert_item(it.clone()))
    }

    #[test]
    fn rt_damage_and_repair() {
        let mut it = item("minecraft:diamond_sword", 1);
        let mut tag = NbtMap::new();
        tag.set_i32("Damage", 5);
        tag.set_i32("RepairCost", 3);
        it.set_map("tag", tag);

        let back = round_trip(&it);
        assert_eq!(back.get_java_string("id").and_then(nbt::JavaString::as_str), Some("minecraft:diamond_sword"));
        assert_eq!(back.get_long("Count"), Some(1));
        let tag = back.get_map("tag").expect("tag");
        assert_eq!(tag.get_long("Damage"), Some(5));
        assert_eq!(tag.get_long("RepairCost"), Some(3));
        assert!(!back.has_key("Damage"));
        assert_eq!(back, it);
        // no leftover components since both were inverted.
        assert!(back.get_map("components").is_none());
    }

    #[test]
    fn rt_enchantments_levels_map() {
        let mut it = item("minecraft:diamond_sword", 1);
        let mut tag = NbtMap::new();
        let mut ench = NbtMap::new();
        ench.set_string("id", "minecraft:sharpness");
        ench.set_short("lvl", 5);
        tag.set_list("Enchantments", vec![NbtValue::Compound(ench)]);
        it.set_map("tag", tag);

        let back = round_trip(&it);
        let tag = back.get_map("tag").expect("tag");
        let ench_list = tag.get_list_unchecked("Enchantments").expect("Enchantments");
        assert_eq!(ench_list.len(), 1);
        let e = ench_list[0].as_compound_ref().unwrap();
        assert_eq!(e.get_java_string("id").and_then(nbt::JavaString::as_str), Some("minecraft:sharpness"));
        assert_eq!(e.get_long("lvl"), Some(5));
    }

    #[test]
    fn rt_display_name_and_lore() {
        let mut it = item("minecraft:stone", 1);
        let mut tag = NbtMap::new();
        let mut display = NbtMap::new();
        // forward only keeps valid-JSON Name/Lore entries.
        display.set_string("Name", "{\"text\":\"Cool Rock\"}");
        display.set_list(
            "Lore",
            vec![
                NbtValue::String("{\"text\":\"line one\"}".into()),
                NbtValue::String("{\"text\":\"line two\"}".into()),
            ],
        );
        tag.set_map("display", display);
        it.set_map("tag", tag);

        let back = round_trip(&it);
        let display = back
            .get_map("tag")
            .expect("tag")
            .get_map("display")
            .expect("display");
        assert_eq!(display.get_java_string("Name").and_then(nbt::JavaString::as_str), Some("{\"text\":\"Cool Rock\"}"));
        let lore = display.get_list_unchecked("Lore").expect("Lore");
        assert_eq!(lore.len(), 2);
        assert_eq!(lore[0].as_string(), Some("{\"text\":\"line one\"}"));
        assert_eq!(lore[1].as_string(), Some("{\"text\":\"line two\"}"));
    }

    #[test]
    fn rt_chest_container_items() {
        let mut inner_item = NbtMap::new();
        inner_item.set_string("id", "minecraft:stone");
        inner_item.set_byte("Count", 1);
        inner_item.set_byte("Slot", 2);

        let mut be = NbtMap::new();
        be.set_string("id", "minecraft:shulker_box");
        be.set_list("Items", vec![NbtValue::Compound(inner_item)]);

        let mut it = item("minecraft:shulker_box", 1);
        let mut tag = NbtMap::new();
        tag.set_map("BlockEntityTag", be);
        it.set_map("tag", tag);

        let back = round_trip(&it);
        // Note: the BlockEntityTag `id` is NOT recoverable here — the forward
        // converter, after extracting Items into `minecraft:container`, drops a
        // tile that is left with only `{id}` (it stores block_entity_data only
        // when more than the id remains). So the inverse reconstructs Items via
        // the container component but cannot restore the original `id`.
        let be = back
            .get_map("tag")
            .expect("tag")
            .get_map("BlockEntityTag")
            .expect("BlockEntityTag");
        let items = be.get_list_unchecked("Items").expect("Items");
        assert_eq!(items.len(), 1);
        let it0 = items[0].as_compound_ref().unwrap();
        assert_eq!(it0.get_java_string("id").and_then(nbt::JavaString::as_str), Some("minecraft:stone"));
        assert_eq!(it0.get_long("Slot"), Some(2));
    }

    #[test]
    fn rt_leftover_unknown_tag_via_custom_data() {
        let mut it = item("minecraft:stone", 1);
        let mut tag = NbtMap::new();
        tag.set_string("MyCustomKey", "hello");
        tag.set_i32("AnotherKey", 42);
        it.set_map("tag", tag);

        let back = round_trip(&it);
        let tag = back.get_map("tag").expect("tag");
        assert_eq!(tag.get_java_string("MyCustomKey").and_then(nbt::JavaString::as_str), Some("hello"));
        assert_eq!(tag.get_long("AnotherKey"), Some(42));
        assert!(back.get_map("components").is_none());
    }

    #[test]
    fn rt_no_tag_no_components() {
        let it = item("minecraft:stone", 1);
        let back = round_trip(&it);
        assert_eq!(back.get_java_string("id").and_then(nbt::JavaString::as_str), Some("minecraft:stone"));
        assert_eq!(back.get_long("Count"), Some(1));
        assert!(back.get_map("tag").is_none());
        assert!(back.get_map("components").is_none());
    }

    #[test]
    fn unconvert_drops_modern_only_component_with_report() {
        // an item with a modern-only component and nothing legacy.
        let mut comps = NbtMap::new();
        comps.set_string("minecraft:rarity", "epic");
        let mut modern = NbtMap::new();
        modern.set_string("id", "minecraft:stone");
        modern.set_i32("count", 1);
        modern.set_map("components", comps);

        let (back, report) = super::super::loss::run_reverse(|| unconvert_item(modern.clone()));
        // rarity has no legacy form -> dropped, tag empty.
        assert!(back.get_map("tag").is_none());
        assert_eq!(report.loss_count(), 1);
        assert!(report.summary().contains("minecraft:rarity"));
    }

    #[test]
    fn unconvert_reports_unknown_fields_inside_known_component() {
        let mut potion_contents = NbtMap::new();
        potion_contents.set_string("potion", "minecraft:strong_healing");
        potion_contents.set_string("future_key", "future_value");

        let mut comps = NbtMap::new();
        comps.set_map("minecraft:potion_contents", potion_contents);

        let mut modern = NbtMap::new();
        modern.set_string("id", "minecraft:potion");
        modern.set_i32("count", 1);
        modern.set_map("components", comps);

        let (back, report) = super::super::loss::run_reverse(|| unconvert_item(modern.clone()));
        assert_eq!(
            back.get_map("tag").and_then(|tag| tag.get_java_string("Potion").and_then(nbt::JavaString::as_str)),
            Some("minecraft:strong_healing")
        );
        assert_eq!(report.loss_count(), 1);
        assert!(
            report
                .summary()
                .contains("minecraft:potion_contents.future_key")
        );
    }

    #[test]
    fn unconvert_block_state_reports_stringified_property_approximation() {
        let mut block_state = NbtMap::new();
        block_state.set_string("powered", "true");

        let mut comps = NbtMap::new();
        comps.set_map("minecraft:block_state", block_state);

        let mut modern = NbtMap::new();
        modern.set_string("id", "minecraft:stone");
        modern.set_i32("count", 1);
        modern.set_map("components", comps);

        let (back, report) = super::super::loss::run_reverse(|| unconvert_item(modern.clone()));
        assert!(
            back.get_map("tag")
                .and_then(|tag| tag.get_map("BlockStateTag"))
                .is_some()
        );
        assert_eq!(report.loss_count(), 0);
        assert_eq!(report.len(), 1);
        assert!(report.summary().contains("minecraft:block_state"));
    }

    #[test]
    fn decorated_pot_container_round_trip_moves_nested_opaque_payload() {
        use crate::dataconverter::registry::{convert_item_stack, convert_item_stack_reverse};
        let payload = vec![7; 8192];
        let original_ptr = payload.as_ptr();
        let mut inner_tag = NbtMap::new();
        inner_tag.set_generic("opaque", NbtValue::ByteArray(payload));
        let mut inner = item("minecraft:stone", 1);
        inner.set_map("tag", inner_tag);
        let mut tile = NbtMap::new();
        tile.set_string("id", "minecraft:decorated_pot");
        tile.set_map("item", inner);
        let mut tag = NbtMap::new();
        tag.set_map("BlockEntityTag", tile);
        let mut pot = item("minecraft:decorated_pot", 1);
        pot.set_map("tag", tag);
        // Root fields outside the item schema must also move unchanged.
        pot.set_generic("root_opaque", NbtValue::ByteArray(vec![3; 1024]));
        let root_ptr = match pot.get("root_opaque").unwrap() {
            NbtValue::ByteArray(values) => values.as_ptr(),
            _ => unreachable!(),
        };
        convert_item_stack(&mut pot, 3817, 3818);
        let components = pot.get_map("components").unwrap();
        assert!(!components.has_key("minecraft:block_entity_data"));
        let inner = components.get_list_unchecked("minecraft:container").unwrap()[0]
            .as_compound_ref()
            .unwrap()
            .get_map("item")
            .unwrap();
        let nested_data = inner
            .get_map("components")
            .unwrap()
            .get_map("minecraft:custom_data")
            .unwrap();
        let NbtValue::ByteArray(values) = nested_data.get("opaque").unwrap() else {
            panic!("opaque payload")
        };
        assert_eq!(values.as_ptr(), original_ptr);
        let report = convert_item_stack_reverse(&mut pot, 3818, 3817);
        assert!(report.is_empty());
        let tile = pot
            .get_map("tag")
            .unwrap()
            .get_map("BlockEntityTag")
            .unwrap();
        assert!(!tile.has_key("Items"));
        let inner = tile.get_map("item").unwrap();
        assert_eq!(inner.get_int("Count"), Some(1));
        let NbtValue::ByteArray(values) = inner.get_map("tag").unwrap().get("opaque").unwrap()
        else {
            panic!("opaque payload")
        };
        assert_eq!(values.as_ptr(), original_ptr);
        assert_eq!(values.as_slice(), &[7; 8192]);
        let NbtValue::ByteArray(values) = pot.get("root_opaque").unwrap() else {
            panic!("opaque root")
        };
        assert_eq!(values.as_ptr(), root_ptr);
    }

    #[test]
    fn reverse_implicit_item_count_defaults_to_one() {
        use crate::dataconverter::registry::convert_item_stack_reverse;
        for with_components in [false, true] {
            let mut modern = NbtMap::new();
            modern.set_string("id", "minecraft:stone");
            if with_components {
                let mut components = NbtMap::new();
                components.set_i32("minecraft:damage", 3);
                modern.set_map("components", components);
            }
            let report = convert_item_stack_reverse(&mut modern, 3818, 3817);
            assert_eq!(modern.get_int("Count"), Some(1));
            assert!(!modern.has_key("count"));
            assert!(!modern.has_key("components"));
            if with_components {
                assert_eq!(modern.get_map("tag").unwrap().get_int("Damage"), Some(3));
            }
            assert!(report.is_empty());
        }
    }

    #[test]
    fn nested_nbt_predicate_suffix_does_not_become_a_state_list_or_get_truncated() {
        use crate::dataconverter::registry::{convert_item_stack, convert_item_stack_reverse};
        let suffix =
            r#"{Items:[{Slot:0b,id:"minecraft:stone",Count:1b}],CustomName:'{"text":"[crate]}"}'}"#;
        for state in ["", "[facing=north]"] {
            let command = format!("minecraft:chest{state}{suffix}");
            let mut tag = NbtMap::new();
            tag.set_list("CanDestroy", vec![NbtValue::String(command.clone().into())]);
            let mut stack = item("minecraft:diamond_pickaxe", 1);
            stack.set_map("tag", tag);
            convert_item_stack(&mut stack, 3817, 3818);
            let predicate = stack
                .get_map("components")
                .unwrap()
                .get_map("minecraft:can_break")
                .unwrap()
                .get_list_unchecked("predicates")
                .unwrap()[0]
                .as_compound_ref()
                .unwrap();
            assert_eq!(predicate.get_java_string("nbt").and_then(nbt::JavaString::as_str), Some(suffix));
            if state.is_empty() {
                assert!(!predicate.has_key("state"));
            } else {
                assert_eq!(
                    predicate.get_map("state").unwrap().get_java_string("facing").and_then(nbt::JavaString::as_str),
                    Some("north")
                );
            }
            assert!(convert_item_stack_reverse(&mut stack, 3818, 3817).is_empty());
            assert_eq!(
                stack
                    .get_map("tag")
                    .unwrap()
                    .get_list_unchecked("CanDestroy")
                    .unwrap()[0]
                    .as_string(),
                Some(command.as_str())
            );
        }
    }

    #[test]
    fn reverse_compact_adventure_predicates_expand_every_block_selector() {
        use crate::dataconverter::registry::convert_item_stack_reverse;
        for source in [3818, 4307] {
            for (component, tag) in [
                ("minecraft:can_break", "CanDestroy"),
                ("minecraft:can_place_on", "CanPlaceOn"),
            ] {
                let mut predicate = NbtMap::new();
                predicate.set_list(
                    "blocks",
                    vec![
                        NbtValue::String("minecraft:stone".into()),
                        NbtValue::String("minecraft:dirt".into()),
                    ],
                );
                let mut state = NbtMap::new();
                state.set_string("snowy", "false");
                predicate.set_map("state", state);
                let mut components = NbtMap::new();
                components.set_map(component, predicate);
                let mut stack = NbtMap::new();
                stack.set_string("id", "minecraft:stick");
                stack.set_i32("count", 1);
                stack.set_map("components", components);
                assert!(convert_item_stack_reverse(&mut stack, source, 3817).is_empty());
                let rules = stack.get_map("tag").unwrap().get_list_unchecked(tag).unwrap();
                assert_eq!(rules.len(), 2, "{component} at {source}");
                assert_eq!(rules[0].as_string(), Some("minecraft:stone[snowy=false]"));
                assert_eq!(rules[1].as_string(), Some("minecraft:dirt[snowy=false]"));
            }
        }
    }

    #[test]
    fn reverse_adventure_predicates_report_ranges_instead_of_widening_permissions() {
        use crate::dataconverter::registry::convert_item_stack_reverse;
        let mut range = NbtMap::new();
        range.set_string("min", "1");
        range.set_string("max", "3");
        let mut state = NbtMap::new();
        state.set_map("age", range);
        let mut predicate = NbtMap::new();
        predicate.set_string("blocks", "minecraft:wheat");
        predicate.set_map("state", state);
        let mut exact = predicate.clone();
        exact
            .get_map_mut("state")
            .unwrap()
            .get_map_mut("age")
            .unwrap()
            .set_string("max", "1");
        let mut comp = NbtMap::new();
        comp.set_list(
            "predicates",
            vec![
                NbtValue::Compound(predicate),
                NbtValue::Compound(NbtMap::new()),
                NbtValue::Compound(exact),
            ],
        );
        let mut components = NbtMap::new();
        components.set_map("minecraft:can_break", comp);
        let mut stack = NbtMap::new();
        stack.set_string("id", "minecraft:stick");
        stack.set_i32("count", 1);
        stack.set_map("components", components);
        let report = convert_item_stack_reverse(&mut stack, 3818, 3817);
        assert_eq!(report.loss_count(), 2);
        assert_eq!(
            stack
                .get_map("tag")
                .unwrap()
                .get_list_unchecked("CanDestroy")
                .unwrap(),
            &[NbtValue::String("minecraft:wheat[age=1]".into())]
        );
        assert!(report.summary().contains("state ranges"));
        assert!(report.summary().contains("without a block selector"));
    }

    #[test]
    fn reverse_modern_adventure_predicates_keep_compound_nbt_constraints() {
        use crate::dataconverter::registry::convert_item_stack_reverse;
        let mut nbt = NbtMap::new();
        let mut nested = NbtMap::new();
        nested.set_i32("x", 2);
        nbt.set_map("nested", nested);
        let expected = JavaString::concat(&[
            &"minecraft:chest",
            &crate::nbt::snbt::compound_to_snbt(&nbt),
        ]);
        let mut predicate = NbtMap::new();
        predicate.set_string("blocks", "minecraft:chest");
        predicate.set_map("nbt", nbt);
        let mut components = NbtMap::new();
        components.set_map("minecraft:can_break", predicate);
        let mut stack = NbtMap::new();
        stack.set_string("id", "minecraft:stick");
        stack.set_i32("count", 1);
        stack.set_map("components", components);
        assert!(convert_item_stack_reverse(&mut stack, 5023, 3817).is_empty());
        let rules = stack
            .get_map("tag")
            .unwrap()
            .get_list_unchecked("CanDestroy")
            .unwrap();
        assert_eq!(rules, &[NbtValue::String(expected)]);
    }

    #[test]
    fn reverse_modern_component_matchers_are_reported_instead_of_discarded() {
        use crate::dataconverter::registry::convert_item_stack_reverse;
        for field in ["components", "predicates"] {
            let mut matcher = NbtMap::new();
            matcher.set_string("minecraft:custom_name", "selected");
            let mut predicate = NbtMap::new();
            predicate.set_string("blocks", "minecraft:chest");
            predicate.set_map(field, matcher);
            let mut components = NbtMap::new();
            components.set_map("minecraft:can_break", predicate);
            let mut stack = NbtMap::new();
            stack.set_string("id", "minecraft:stick");
            stack.set_i32("count", 1);
            stack.set_map("components", components);
            let report = convert_item_stack_reverse(&mut stack, 5023, 3817);
            assert_eq!(report.loss_count(), 1);
            assert!(report.summary().contains("component matchers"));
            assert!(
                stack
                    .get_map("tag")
                    .unwrap()
                    .get_list_unchecked("CanDestroy")
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[test]
    fn reverse_written_book_accepts_simple_filterable_title_and_pages() {
        use crate::dataconverter::registry::convert_item_stack_reverse;
        let title = JavaString::from_utf16(&[0x41, 0xd800]);
        let mut book = NbtMap::new();
        book.set_string("title", &title);
        book.set_string("author", "Writer");
        book.set_list("pages", vec![NbtValue::String(r#"{"text":"Page"}"#.into())]);
        let mut components = NbtMap::new();
        components.set_map("minecraft:written_book_content", book);
        let mut item = NbtMap::new();
        item.set_string("id", "minecraft:written_book");
        item.set_i32("count", 1);
        item.set_map("components", components);
        let report = convert_item_stack_reverse(&mut item, 3818, 3817);
        let tag = item.get_map("tag").unwrap();
        assert_eq!(tag.get_java_string("title"), Some(&title));
        assert_eq!(tag.get_java_string("author").and_then(nbt::JavaString::as_str), Some("Writer"));
        assert_eq!(
            tag.get_list_unchecked("pages").unwrap()[0].as_string(),
            Some(r#"{"text":"Page"}"#)
        );
        assert!(report.is_empty());
    }

    #[test]
    fn reverse_damage_respects_the_target_item_schema() {
        use crate::dataconverter::registry::convert_item_stack_reverse;
        for target in [3817, 1343] {
            let mut modern = NbtMap::new();
            modern.set_string("id", "minecraft:diamond_sword");
            modern.set_i32("count", 1);
            let mut components = NbtMap::new();
            components.set_i32("minecraft:damage", 7);
            modern.set_map("components", components);
            convert_item_stack_reverse(&mut modern, 3818, target);
            if target >= 1451 {
                assert!(!modern.has_key("Damage"));
                assert_eq!(modern.get_map("tag").unwrap().get_int("Damage"), Some(7));
            } else {
                assert_eq!(modern.get_int("Damage"), Some(7));
                assert!(
                    !modern
                        .get_map("tag")
                        .is_some_and(|tag| tag.has_key("Damage"))
                );
            }
        }
    }

    #[test]
    fn reverse_empty_optional_item_stack_stays_empty() {
        use crate::dataconverter::registry::convert_item_stack_reverse;
        let mut empty = NbtMap::new();
        let report = convert_item_stack_reverse(&mut empty, 3818, 3817);
        assert!(empty.is_empty());
        assert!(report.is_empty());
    }

    #[test]
    fn unconvert_input_passthrough_when_not_squashed() {
        // An explicit legacy `Count` distinguishes this from modern implicit count.
        let it = item("minecraft:stone", 1); // has Count(byte) but no count(int)
        let back = unconvert_item(it.clone());
        assert_eq!(back, it);
    }
}

#[cfg(test)]
mod java_predicate_tests {
    use super::*;

    #[test]
    fn block_predicate_grammar_preserves_opaque_keys_values_and_nbt() {
        let text = JavaString::from_utf16(&[0x61, 0xd800, 0x62, 0xdc00]);
        let input = JavaString::concat(&[
            &"minecraft:stone[",
            &text,
            &"=",
            &text,
            &"]{name:",
            &text,
            &"}",
        ]);
        let predicate = convert_block_state_predicate(&input);
        assert_eq!(
            predicate.get_map("state").unwrap().get_java_string(&text),
            Some(&text)
        );
        assert_eq!(
            unconvert_block_state_predicate(
                &predicate,
                predicate.get_java_string("blocks").unwrap()
            ),
            input
        );
    }
}

/// Release audit 2026-11-09 regressions: the converter performs the reference's kind of access.
#[cfg(test)]
mod reference_access_tests {
    use super::*;

    fn legacy_item(id: &str, tag: NbtMap) -> NbtMap {
        let mut item = NbtMap::new();
        item.set_string("id", id);
        item.set_byte("Count", 1);
        item.set_map("tag", tag);
        item
    }

    fn component<'a>(item: &'a NbtMap, key: &str) -> Option<&'a NbtValue> {
        item.get_map("components").and_then(|components| components.get(key))
    }

    /// WC-006: `display.getNumber("color").intValue()` saturates a floating colour instead of wrapping a long.
    #[test]
    fn dyed_color_narrows_the_boxed_number_directly() {
        for (color, rgb) in [
            (NbtValue::Double(4294967296.0), i32::MAX),
            (NbtValue::Double(-0.5), 0),
            (NbtValue::Long(4294967296 + 5), 5),
            (NbtValue::Int(0x123456), 0x123456),
        ] {
            let mut display = NbtMap::new();
            display.set_generic("color", color.clone());
            let mut tag = NbtMap::new();
            tag.set_map("display", display);
            let out = convert_item(legacy_item("minecraft:leather_chestplate", tag));
            let dyed = component(&out, "minecraft:dyed_color").and_then(ValueExt::as_compound_ref);
            assert_eq!(dyed.and_then(|m| m.get_int("rgb")), Some(rgb), "{color:?}");
        }
    }

    /// WC-008: a numeric non-boolean property keeps `Number.toString()`'s spelling.
    #[test]
    fn numeric_block_state_properties_use_java_number_to_string() {
        for (age, text) in [
            (NbtValue::Float(1.0), "1.0"),
            (NbtValue::Double(-0.0), "-0.0"),
            (NbtValue::Double(1.0e10), "1.0E10"),
            (NbtValue::Int(1), "1"),
            (NbtValue::Long(-7), "-7"),
        ] {
            let mut state = NbtMap::new();
            state.set_generic("age", age.clone());
            let mut tag = NbtMap::new();
            tag.set_map("BlockStateTag", state);
            let out = convert_item(legacy_item("minecraft:wheat", tag));
            let state = component(&out, "minecraft:block_state").and_then(ValueExt::as_compound_ref);
            assert_eq!(
                state.and_then(|m| m.get_java_string("age")),
                Some(&JavaString::from(text)),
                "{age:?}"
            );
        }
    }

    /// WC-009: map marker names are opaque Java strings; distinct surrogate names stay distinct, an exact
    /// duplicate keeps the first marker, and an absent id is the empty name.
    #[test]
    fn map_decoration_ids_keep_exact_java_strings() {
        let marker = |id: Option<JavaString>, x: f64| {
            let mut marker = NbtMap::new();
            if let Some(id) = id {
                marker.set_string("id", id);
            }
            marker.set_i32("type", 0);
            marker.set_f64("x", x);
            marker.set_f64("z", 0.0);
            marker.set_f64("rot", 0.0);
            NbtValue::Compound(marker)
        };
        let first = JavaString::from_utf16(&[0xd800]);
        let second = JavaString::from_utf16(&[0xd801]);
        let mut tag = NbtMap::new();
        tag.set_list(
            "Decorations",
            vec![
                marker(Some(first.clone()), 1.0),
                marker(Some(second.clone()), 2.0),
                marker(Some(first.clone()), 3.0),
                marker(Some("home".into()), 4.0),
                marker(None, 5.0),
            ],
        );
        let out = convert_item(legacy_item("minecraft:filled_map", tag));
        let decorations = component(&out, "minecraft:map_decorations")
            .and_then(ValueExt::as_compound_ref)
            .unwrap();
        assert_eq!(decorations.len(), 4);
        let x = |key: &JavaString| decorations.get_map(key).and_then(|m| m.get_double("x"));
        assert_eq!(x(&first), Some(1.0));
        assert_eq!(x(&second), Some(2.0));
        assert_eq!(x(&JavaString::from("home")), Some(4.0));
        assert_eq!(x(&JavaString::default()), Some(5.0));
    }

    /// WC-012: `getList("Items", MAP)` refuses a list of numbers, so no container component is emitted.
    #[test]
    fn block_entity_items_need_a_compound_list() {
        let with_items = |items: Vec<NbtValue>| {
            let mut tile = NbtMap::new();
            tile.set_string("id", "minecraft:chest");
            tile.set_list("Items", items);
            let mut tag = NbtMap::new();
            tag.set_map("BlockEntityTag", tile);
            convert_item(legacy_item("minecraft:chest", tag))
        };
        let numbers = with_items(vec![NbtValue::Int(1), NbtValue::Int(2)]);
        assert!(component(&numbers, "minecraft:container").is_none());
        assert!(component(&numbers, "minecraft:block_entity_data").is_none());

        let mut stone = NbtMap::new();
        stone.set_string("id", "minecraft:stone");
        stone.set_byte("Count", 1);
        stone.set_byte("Slot", 3);
        let control = with_items(vec![NbtValue::Compound(stone)]);
        let container = component(&control, "minecraft:container")
            .and_then(ValueExt::as_list_ref)
            .unwrap();
        assert_eq!(container.len(), 1);
        assert_eq!(container[0].as_compound_ref().and_then(|m| m.get_int("slot")), Some(3));
    }

    /// `getList(key, MAP)` for enchantments: a numeric list is no enchantment list.
    #[test]
    fn enchantments_need_a_compound_list() {
        let mut tag = NbtMap::new();
        tag.set_list("Enchantments", vec![NbtValue::Int(1)]);
        tag.set_i32("HideFlags", TOOLTIP_FLAG_HIDE_ENCHANTMENTS);
        let out = convert_item(legacy_item("minecraft:diamond_sword", tag));
        let enchantments = component(&out, "minecraft:enchantments")
            .and_then(ValueExt::as_compound_ref)
            .unwrap();
        assert!(enchantments.get_map("levels").unwrap().is_empty());
        assert!(component(&out, "minecraft:enchantment_glint_override").is_none());
    }
}
