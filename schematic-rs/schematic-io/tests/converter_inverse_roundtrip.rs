//! Every hand-written inverse of a text converter is a preimage under its forward converter: for each reversible
//! text converter, `forward(inverse(x)) == x` over a corpus of components the forward can produce (WC-013).
//!
//! Also the version-boundary edges inverses depend on: identifier discriminators, additive-field inverses, the
//! schema edges 26.3 adds, and the particle inverse's option codecs.

use schematic_io::dataconverter::types::{MapExt, ValueExt};
use schematic_io::dataconverter::{convert_value, ConversionType};
use schematic_io::json::{self, Json};
use schematic_io::nbt::{JavaString, NbtMap, NbtValue};

/// Components as the forward converter emits them (stable JSON), including texts the legacy lenient reader would
/// reinterpret if written raw.
fn corpus() -> Vec<JavaString> {
    let text = |value: JavaString| json::to_string(&Json::object([("text", Json::String(value))])).into();
    let mut components: Vec<JavaString> = [
        "hello",
        "",
        "null",
        "\"quoted\"",
        "{\"text\":\"different\"}",
        "[\"array\"]",
        "{not json",
        "[unbalanced",
        " padded ",
    ]
    .into_iter()
    .map(|value| text(value.into()))
    .collect();
    components.push(text(JavaString::from_utf16(&[u16::from(b'a'), 0xd800, u16::from(b'b')])));
    components.push(json::to_string(&Json::object([("translate", Json::String("key.jump".into()))])).into());
    components.push(
        json::to_string(&Json::object([
            ("text", Json::String("bold".into())),
            ("bold", Json::Bool(true)),
        ]))
        .into(),
    );
    components
}

fn round_trip(kind: ConversionType, data: NbtMap, new: i32, old: i32) -> NbtMap {
    let mut value = NbtValue::Compound(data);
    convert_value(kind, &mut value, new, old).expect("downgrade");
    convert_value(kind, &mut value, old, new).expect("upgrade");
    match value {
        NbtValue::Compound(map) => map,
        other => panic!("the root changed shape: {other:?}"),
    }
}

#[test]
fn v165_book_pages_round_trip_through_their_legacy_preimage() {
    for component in corpus() {
        let mut tag = NbtMap::new();
        tag.set_list("pages", vec![NbtValue::String(component.clone())]);
        let mut book = NbtMap::new();
        book.set_string("id", "minecraft:written_book");
        book.set_byte("Count", 1);
        book.set_map("tag", tag);
        let restored = round_trip(ConversionType::ItemStack, book, 165, 164);
        let page = restored.get_map("tag").and_then(|tag| tag.get_list_unchecked("pages")).and_then(|pages| pages.first());
        assert_eq!(page.and_then(ValueExt::as_java_string), Some(&component), "{}", component.diagnostic());
    }
}

#[test]
fn v101_sign_lines_round_trip_through_their_legacy_preimage() {
    for component in corpus() {
        let mut sign = NbtMap::new();
        sign.set_string("id", "Sign");
        for line in ["Text1", "Text2", "Text3", "Text4"] {
            sign.set_string(line, component.clone());
        }
        let restored = round_trip(ConversionType::TileEntity, sign, 101, 100);
        for line in ["Text1", "Text2", "Text3", "Text4"] {
            assert_eq!(restored.get_java_string(line), Some(&component), "{line}: {}", component.diagnostic());
        }
    }
}

#[test]
fn an_ordinary_text_component_still_unwraps_to_raw_legacy_text() {
    let mut sign = NbtMap::new();
    sign.set_string("id", "Sign");
    sign.set_string("Text1", "{\"text\":\"hello\"}");
    let mut value = NbtValue::Compound(sign);
    convert_value(ConversionType::TileEntity, &mut value, 101, 100).unwrap();
    let legacy = value.as_compound_ref().unwrap();
    assert_eq!(legacy.get_java_string("Text1"), Some(&JavaString::from("hello")));
    let mut literal_null = NbtMap::new();
    literal_null.set_string("id", "Sign");
    literal_null.set_string("Text1", "{\"text\":\"null\"}");
    let mut value = NbtValue::Compound(literal_null);
    convert_value(ConversionType::TileEntity, &mut value, 101, 100).unwrap();
    assert_eq!(
        value.as_compound_ref().unwrap().get_java_string("Text1"),
        Some(&JavaString::from("{\"text\":\"null\"}")),
        "a raw `null` would read back as the empty component, so the JSON is kept"
    );
}

// --- Version-boundary edges and additive inverses (audit lane D) ------------------------------------------------

use schematic_io::dataconverter::{LossKind, LossReport, convert_data};

fn losses(report: &LossReport, version: i32, kind: LossKind) -> usize {
    report.entries.iter().filter(|entry| entry.version == version && entry.kind == kind).count()
}

fn compound(entries: &[(&str, NbtValue)]) -> NbtMap {
    let mut map = NbtMap::new();
    for (key, value) in entries {
        map.set_generic(*key, value.clone());
    }
    map
}

fn string(text: &str) -> NbtValue {
    NbtValue::String(text.into())
}

fn stack(id: &str) -> NbtMap {
    compound(&[("id", string(id)), ("count", NbtValue::Int(1))])
}

fn id_of(map: &NbtMap) -> Option<&str> {
    map.get_java_string("id").and_then(JavaString::as_str)
}

/// DC-001: the V5008 explorer-map split and the V4306 thrown-potion split read identifiers, so every spelling of
/// the item and of the decoration type is one identifier; another namespace is a different one.
#[test]
fn identifier_discriminators_accept_every_spelling_of_the_identifier() {
    for (item, decoration, expected) in [
        ("minecraft:filled_map", "mansion", "minecraft:woodland_explorer_map"),
        ("filled_map", ":mansion", "minecraft:woodland_explorer_map"),
        (":filled_map", "minecraft:monument", "minecraft:ocean_explorer_map"),
        ("minecraft:filled_map", "other:mansion", "minecraft:filled_map"),
        ("other:filled_map", "mansion", "other:filled_map"),
    ] {
        let marker = compound(&[("type", string(decoration)), ("x", NbtValue::Double(0.0)), ("z", NbtValue::Double(0.0))]);
        let decorations = compound(&[("+", NbtValue::Compound(marker))]);
        let components = compound(&[("minecraft:map_decorations", NbtValue::Compound(decorations))]);
        let mut map = stack(item);
        map.set_map("components", components);
        convert_data(ConversionType::ItemStack, &mut map, 5007, 5008).unwrap();
        assert_eq!(id_of(&map), Some(expected), "{item} marked {decoration}");
    }
    for (held, expected) in [
        ("minecraft:lingering_potion", "minecraft:lingering_potion"),
        ("lingering_potion", "minecraft:lingering_potion"),
        (":lingering_potion", "minecraft:lingering_potion"),
        ("other:lingering_potion", "minecraft:splash_potion"),
    ] {
        let mut potion = compound(&[("id", string("minecraft:potion")), ("Item", NbtValue::Compound(stack(held)))]);
        convert_data(ConversionType::Entity, &mut potion, 4305, 4306).unwrap();
        assert_eq!(id_of(&potion), Some(expected), "holding {held}");
    }
}

/// DC-003: the thrown-potion inverse materializes the old discriminator. A lingering potion with no `Item` gets the
/// lingering item so it upgrades back to itself; a held item contradicting the entity's class becomes the class's
/// item, reported.
#[test]
fn thrown_potion_inverse_materializes_the_held_item_discriminator() {
    let mut bare = compound(&[("id", string("minecraft:lingering_potion"))]);
    let report = convert_data(ConversionType::Entity, &mut bare, 4306, 4305).unwrap();
    assert!(report.entries.is_empty(), "{report:?}");
    assert_eq!(id_of(&bare), Some("minecraft:potion"));
    assert_eq!(bare.get_map("Item").and_then(id_of), Some("minecraft:lingering_potion"));
    convert_data(ConversionType::Entity, &mut bare, 4305, 4306).unwrap();
    assert_eq!(id_of(&bare), Some("minecraft:lingering_potion"));

    let mut splash = compound(&[("id", string("minecraft:splash_potion"))]);
    let restored = round_trip(ConversionType::Entity, splash.clone(), 4306, 4305);
    assert_eq!(id_of(&restored), Some("minecraft:splash_potion"));
    convert_data(ConversionType::Entity, &mut splash, 4306, 4305).unwrap();
    assert!(splash.get("Item").is_none(), "an item-less splash potion stays item-less");

    let mut contradicting =
        compound(&[("id", string("minecraft:splash_potion")), ("Item", NbtValue::Compound(stack("minecraft:lingering_potion")))]);
    let report = convert_data(ConversionType::Entity, &mut contradicting, 4306, 4305).unwrap();
    assert_eq!(losses(&report, 4306, LossKind::Other), 1, "{report:?}");
    assert_eq!(contradicting.get_map("Item").and_then(id_of), Some("minecraft:splash_potion"));
    convert_data(ConversionType::Entity, &mut contradicting, 4305, 4306).unwrap();
    assert_eq!(id_of(&contradicting), Some("minecraft:splash_potion"));
}

/// DC-002: an additive field's inverse drops the field; only a value other than the forward's implicit default is
/// a reported loss.
#[test]
fn additive_field_inverses_drop_the_field_and_report_only_authored_values() {
    for (kind, id, version, key, default, authored) in [
        (ConversionType::Entity, "minecraft:area_effect_cloud", 4296, "potion_duration_scale", NbtValue::Float(0.25), NbtValue::Float(1.0)),
        (ConversionType::Entity, "minecraft:shulker", 808, "Color", NbtValue::Byte(10), NbtValue::Byte(3)),
        (ConversionType::Entity, "minecraft:villager", 4763, "VillagerDataFinalized", NbtValue::Byte(1), NbtValue::Byte(0)),
        (ConversionType::Entity, "minecraft:zombie_villager", 4763, "VillagerDataFinalized", NbtValue::Byte(1), NbtValue::Byte(0)),
    ] {
        for (value, reported) in [(default, 0), (authored, 1)] {
            let mut entity = compound(&[("id", string(id)), (key, value.clone())]);
            let report = convert_data(kind, &mut entity, version, version - 1).unwrap();
            assert!(entity.get(key).is_none(), "{id} {key}={value:?} survived the downgrade");
            assert_eq!(losses(&report, version, LossKind::UnsupportedInTarget), reported, "{id} {key}={value:?}: {report:?}");
        }
    }
}

/// DC-004: `TooltipDisplay.hidden_components` is a set of identifiers. A duplicate (in any spelling) hides one
/// component, so two entries naming the banner patterns do not cover a present fireworks component.
#[test]
fn hidden_components_are_compared_as_a_set_of_identifiers() {
    let components = |hidden: &[&str]| {
        let display = compound(&[("hidden_components", NbtValue::list(hidden.iter().map(|path| string(path)).collect()))]);
        compound(&[
            ("minecraft:banner_patterns", NbtValue::list(Vec::new())),
            ("minecraft:fireworks", NbtValue::Compound(compound(&[("flight_duration", NbtValue::Byte(1))]))),
            ("minecraft:tooltip_display", NbtValue::Compound(display)),
        ])
    };
    let mut duplicate = components(&["minecraft:banner_patterns", "banner_patterns"]);
    let report = convert_data(ConversionType::DataComponents, &mut duplicate, 4307, 4306).unwrap();
    assert_eq!(losses(&report, 4307, LossKind::FingerprintCollapse), 1, "{report:?}");
    assert!(duplicate.get_map("minecraft:hide_additional_tooltip").is_some());

    let mut both = components(&["banner_patterns", "minecraft:fireworks"]);
    let report = convert_data(ConversionType::DataComponents, &mut both, 4307, 4306).unwrap();
    assert_eq!(losses(&report, 4307, LossKind::FingerprintCollapse), 0, "{report:?}");
    assert!(both.get_map("minecraft:hide_additional_tooltip").is_some());
}

/// WC-003: a numeric primitive component is the literal text `Number.toString` spells.
#[test]
fn numeric_text_components_take_the_java_number_spelling() {
    for (source, expected) in [
        (string("0.0001"), "1.0E-4"),
        (string("1e20"), "1.0E20"),
        (string("100"), "100"),
        (NbtValue::Float(1.0e-5), "1.0E-5"),
        (NbtValue::Double(0.5), "0.5"),
    ] {
        let mut text = source.clone();
        convert_value(ConversionType::TextComponent, &mut text, 4189, 4292).unwrap();
        assert_eq!(text.as_string(), Some(expected), "{source:?}");
    }
}

/// WC-013: a bare `{id, count}` explorer map is valid; its downgrade is a filled map titled by the target.
#[test]
fn bare_explorer_map_downgrades_to_a_titled_filled_map() {
    let mut map = stack("minecraft:ocean_explorer_map");
    convert_data(ConversionType::ItemStack, &mut map, 5008, 5007).unwrap();
    assert_eq!(id_of(&map), Some("minecraft:filled_map"));
    let title = map
        .get_map("components")
        .and_then(|components| components.get_map("minecraft:item_name"))
        .and_then(|name| name.get_java_string("translate"))
        .and_then(JavaString::as_str);
    assert_eq!(title, Some("filled_map.monument"));
}

/// WC-018/019/020: item stacks and components the 26.3 schema adds are walked, so the V5012 explorer-map rename
/// reaches them.
#[test]
fn new_schema_edges_carry_the_explorer_map_rename() {
    const OLD: &str = "minecraft:ocean_explorer_map";
    const NEW: &str = "minecraft:ocean_monument_map";

    // WC-018: `minecraft:sulfur_cube_content` holds an item stack.
    let mut cube = stack("minecraft:stick");
    cube.set_map("components", compound(&[("minecraft:sulfur_cube_content", NbtValue::Compound(stack(OLD)))]));
    convert_data(ConversionType::ItemStack, &mut cube, 5008, 5023).unwrap();
    let content = cube.get_map("components").and_then(|components| components.get_map("minecraft:sulfur_cube_content"));
    assert_eq!(content.and_then(id_of), Some(NEW));

    // WC-019: the poplar chest boat's `Items`.
    let mut slot = stack(OLD);
    slot.set_byte("Slot", 0);
    let mut boat = compound(&[("id", string("minecraft:poplar_chest_boat")), ("Items", NbtValue::list(vec![NbtValue::Compound(slot)]))]);
    convert_data(ConversionType::Entity, &mut boat, 5008, 5023).unwrap();
    let held = boat.get_list_unchecked("Items").and_then(|items| items.first()).and_then(NbtValue::as_compound_ref);
    assert_eq!(held.and_then(id_of), Some(NEW));

    // WC-020: the test instance block's `data.error_message` and each `errors[].text` are text components.
    let hovered = || {
        let mut event = stack(OLD);
        event.set_string("action", "show_item");
        NbtValue::Compound(compound(&[("text", string("x")), ("hover_event", NbtValue::Compound(event))]))
    };
    let error = compound(&[("pos", NbtValue::IntArray(vec![0, 0, 0])), ("text", hovered())]);
    let mut block = compound(&[
        ("id", string("minecraft:test_instance_block")),
        ("data", NbtValue::Compound(compound(&[("error_message", hovered())]))),
        ("errors", NbtValue::list(vec![NbtValue::Compound(error)])),
    ]);
    convert_data(ConversionType::TileEntity, &mut block, 5008, 5023).unwrap();
    let hover_id = |component: Option<&NbtMap>| component.and_then(|c| c.get_map("hover_event")).and_then(id_of).map(str::to_owned);
    let message = block.get_map("data").and_then(|data| data.get_map("error_message"));
    assert_eq!(hover_id(message).as_deref(), Some(NEW));
    let marker = block
        .get_list_unchecked("errors")
        .and_then(|errors| errors.first())
        .and_then(NbtValue::as_compound_ref)
        .and_then(|error| error.get_map("text"));
    assert_eq!(hover_id(marker).as_deref(), Some(NEW));
}

fn legacy_particle(particle: NbtMap, from: i32) -> (String, LossReport) {
    let mut value = NbtValue::Compound(particle);
    let report = convert_value(ConversionType::Particle, &mut value, from, 3700).unwrap();
    (value.as_string().unwrap_or_else(|| panic!("not flattened: {value:?}")).to_owned(), report)
}

/// WC-022: the particle inverse reads options through their codecs: a packed RGB colour, an int-array block
/// position. An option it cannot read is a reported loss, not a silently shortened argument.
#[test]
fn particle_inverse_reads_options_through_their_codecs() {
    let dust = compound(&[("type", string("minecraft:dust")), ("color", NbtValue::Int(0xff0000)), ("scale", NbtValue::Float(1.0))]);
    let (text, report) = legacy_particle(dust, 5023);
    assert_eq!(text, "minecraft:dust 1.0 0.0 0.0 1.0");
    assert!(report.entries.is_empty(), "{report:?}");

    let vector = NbtValue::list(vec![NbtValue::Float(0.0), NbtValue::Float(0.5), NbtValue::Float(1.0)]);
    let transition = compound(&[
        ("type", string("minecraft:dust_color_transition")),
        ("from_color", NbtValue::Int(0x0000ff)),
        ("scale", NbtValue::Float(2.0)),
        ("to_color", vector),
    ]);
    assert_eq!(legacy_particle(transition, 5023).0, "minecraft:dust_color_transition 0.0 0.0 1.0 2.0 0.0 0.5 1.0");

    let unreadable = compound(&[("type", string("minecraft:dust")), ("color", string("red")), ("scale", NbtValue::Float(1.0))]);
    let (_, report) = legacy_particle(unreadable, 5023);
    assert_eq!(losses(&report, 3818, LossKind::UnsupportedInTarget), 1, "{report:?}");

    let destination = compound(&[("type", string("minecraft:block")), ("pos", NbtValue::IntArray(vec![1, -2, 3]))]);
    let vibration =
        compound(&[("type", string("minecraft:vibration")), ("destination", NbtValue::Compound(destination)), ("arrival_in_ticks", NbtValue::Int(20))]);
    let (text, report) = legacy_particle(vibration, 5023);
    assert_eq!(text, "minecraft:vibration 1 -2 3 20");
    assert!(report.entries.is_empty(), "{report:?}");
}

/// WC-023: the item particle's option is an `ItemStackTemplate`, a bare item id as often as a stack map; the bare
/// id is walked (it follows item renames) and flattened.
#[test]
fn item_particle_accepts_a_bare_item_template() {
    let bare = compound(&[("type", string("minecraft:item")), ("item", string("minecraft:stone"))]);
    let (text, report) = legacy_particle(bare, 5023);
    assert_eq!(text, "minecraft:item minecraft:stone");
    assert!(report.entries.is_empty(), "{report:?}");

    let mut renamed = NbtValue::Compound(compound(&[("type", string("minecraft:item")), ("item", string("minecraft:ocean_monument_map"))]));
    convert_value(ConversionType::Particle, &mut renamed, 5023, 5008).unwrap();
    let item = renamed.as_compound_ref().and_then(|particle| particle.get_java_string("item")).and_then(JavaString::as_str);
    assert_eq!(item, Some("minecraft:ocean_explorer_map"));
}

/// The block-state argument grammar is `name[key=value]` with unquoted words; a value that is not a bare word is
/// quoted.
#[test]
fn block_particle_state_uses_bare_argument_words() {
    let properties = compound(&[("axis", string("y")), ("waterlogged", string("false"))]);
    let state = compound(&[("Name", string("minecraft:oak_log")), ("Properties", NbtValue::Compound(properties))]);
    let block = compound(&[("type", string("minecraft:block")), ("block_state", NbtValue::Compound(state))]);
    let (text, report) = legacy_particle(block, 4292);
    assert_eq!(text, "minecraft:block minecraft:oak_log[axis=y,waterlogged=false]");
    assert!(report.entries.is_empty(), "{report:?}");
}

// --- 26.4 (data versions 5116-5136) -----------------------------------------------------------------------------

/// V5121 adds `frostbite` (a simple mob: the shared walkers reach its equipment) and `ice_ball`, whose `Item` is an
/// item stack; both are walked, so the item renames reach them in either direction.
#[test]
fn frostbite_and_ice_ball_items_are_walked_from_5121() {
    const OLD: &str = "minecraft:ocean_explorer_map";
    const NEW: &str = "minecraft:ocean_monument_map";
    let mut ball = compound(&[("id", string("minecraft:ice_ball")), ("Item", NbtValue::Compound(stack(NEW)))]);
    let report = convert_data(ConversionType::Entity, &mut ball, 5136, 5008).unwrap();
    assert!(report.entries.is_empty(), "{report:?}");
    assert_eq!(ball.get_map("Item").and_then(id_of), Some(OLD));
    convert_data(ConversionType::Entity, &mut ball, 5008, 5136).unwrap();
    assert_eq!(ball.get_map("Item").and_then(id_of), Some(NEW));

    let equipment = compound(&[("mainhand", NbtValue::Compound(stack(NEW)))]);
    let mut frostbite = compound(&[("id", string("minecraft:frostbite")), ("equipment", NbtValue::Compound(equipment))]);
    convert_data(ConversionType::Entity, &mut frostbite, 5136, 5008).unwrap();
    let held = frostbite.get_map("equipment").and_then(|equipment| equipment.get_map("mainhand"));
    assert_eq!(held.and_then(id_of), Some(OLD));
}

/// 26.4 edits the component id fixes in place (`ExtraDataFixUtils.fixComponentsIds`): the 5007 swing-animation split
/// and the 5008 map-colour removal also reach a hidden tooltip's entry and a removed-component key, and the 4064
/// fire-resistance rename carries its removed-component key.
#[test]
fn component_id_fixes_reach_hidden_tooltips_and_removed_components() {
    let display = compound(&[(
        "hidden_components",
        NbtValue::list(vec![string("swing_animation"), string("minecraft:map_color"), string("minecraft:lore")]),
    )]);
    let mut components = compound(&[
        ("minecraft:tooltip_display", NbtValue::Compound(display)),
        ("!minecraft:swing_animation", NbtValue::Compound(NbtMap::new())),
        ("!map_color", NbtValue::Compound(NbtMap::new())),
    ]);
    convert_data(ConversionType::DataComponents, &mut components, 5006, 5008).unwrap();
    let hidden = |components: &NbtMap| -> Vec<String> {
        components
            .get_map("minecraft:tooltip_display")
            .and_then(|display| display.get_list_unchecked("hidden_components"))
            .unwrap_or(&[])
            .iter()
            .filter_map(|entry| entry.as_string().map(str::to_owned))
            .collect()
    };
    assert_eq!(
        hidden(&components),
        vec!["minecraft:attack_animation", "minecraft:interact_animation", "minecraft:lore"]
    );
    assert!(components.has_key("!minecraft:attack_animation") && components.has_key("!minecraft:interact_animation"));
    assert!(!components.has_key("!minecraft:swing_animation") && !components.has_key("!map_color"));
    assert!(!components.has_key("!minecraft:map_color"));

    let report = convert_data(ConversionType::DataComponents, &mut components, 5008, 5006).unwrap();
    assert!(report.entries.is_empty(), "{report:?}");
    assert_eq!(hidden(&components), vec!["minecraft:lore", "minecraft:swing_animation"]);
    assert!(components.has_key("!minecraft:swing_animation"));
    assert!(!components.has_key("!minecraft:attack_animation") && !components.has_key("!minecraft:interact_animation"));

    let mut netherite = stack("minecraft:netherite_sword");
    netherite.set_map("components", compound(&[("!fire_resistant", NbtValue::Compound(NbtMap::new()))]));
    convert_data(ConversionType::ItemStack, &mut netherite, 4063, 4064).unwrap();
    let components = netherite.get_map("components").unwrap();
    assert!(components.has_key("!minecraft:damage_resistant") && !components.has_key("!fire_resistant"));
    convert_data(ConversionType::ItemStack, &mut netherite, 4064, 4063).unwrap();
    assert!(netherite.get_map("components").unwrap().has_key("!minecraft:fire_resistant"));
}

/// 26.4 edits `ItemShulkerBoxColorFix` (V813) in place: only a present `Color` recolours a shulker box item.
#[test]
fn shulker_box_items_are_recoloured_only_by_a_present_color() {
    let boxed = |entity: NbtMap| {
        let mut item = compound(&[("id", string("minecraft:shulker_box")), ("Count", NbtValue::Byte(1))]);
        item.set_map("tag", compound(&[("BlockEntityTag", NbtValue::Compound(entity))]));
        item
    };
    let mut plain = boxed(compound(&[("Lock", string(""))]));
    convert_data(ConversionType::ItemStack, &mut plain, 812, 813).unwrap();
    assert_eq!(id_of(&plain), Some("minecraft:shulker_box"));

    let mut red = boxed(compound(&[("Color", NbtValue::Int(14))]));
    convert_data(ConversionType::ItemStack, &mut red, 812, 813).unwrap();
    assert_eq!(id_of(&red), Some("minecraft:red_shulker_box"));
    let entity = red.get_map("tag").and_then(|tag| tag.get_map("BlockEntityTag")).unwrap();
    assert!(!entity.has_key("Color"));
}
