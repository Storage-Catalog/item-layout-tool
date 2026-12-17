//! The binary, text and entity carriers agree on one typed graph; none passes through JS numbers.
use nbt::{binary::{self, Endian}, entity_json, snbt, tag, NbtList, NbtMap, NbtValue};

#[test]
fn longs_and_long_arrays_keep_every_bit_through_all_three_codecs() {
    let text = "{long:9007199254740993L,limits:[L;-9223372036854775808L,9223372036854775807L,9007199254740993L]}";
    let source = snbt::parse_compound(text).unwrap();
    assert_eq!(source.get("long"), Some(&NbtValue::Long(9_007_199_254_740_993)));
    for endian in [Endian::Big, Endian::Little] {
        let bytes = binary::write_compound("root", &source, endian).unwrap();
        let (_, restored) = binary::read_compound(&bytes, endian).unwrap();
        let carrier = entity_json::to_json(&restored);
        assert!(carrier.contains("9007199254740993"));
        let from_carrier = entity_json::from_json(&carrier).unwrap();
        assert_eq!(from_carrier, source);
        assert_eq!(snbt::compound_to_snbt(&from_carrier), text);
    }
}

#[test]
fn named_ts_numeric_divergences_are_deliberate_and_typed() {
    let source = snbt::parse_compound("{big:3000000000,float:0.1F,bad:300B,junk:12abcB}").unwrap();
    assert_eq!(source.get("big"), Some(&NbtValue::Double(3_000_000_000.0)));
    assert_eq!(source.get("float"), Some(&NbtValue::Float(0.1)));
    assert_eq!(source.get("bad"), Some(&NbtValue::String("300B".into())));
    assert_eq!(source.get("junk"), Some(&NbtValue::String("12abcB".into())));
    assert_eq!(snbt::compound_to_snbt(&source), "{big:3000000000D,float:0.1F,bad:\"300B\",junk:\"12abcB\"}");
    let carrier = entity_json::to_json(&source);
    assert!(carrier.contains("\"Float\":0.1"));
    assert!(!carrier.contains("0.10000000149011612"));
}

#[test]
fn modified_utf8_names_and_values_survive_either_byte_order() {
    let mut map = NbtMap::new();
    map.insert("key\0😀".into(), NbtValue::String("value\0😀".into()));
    for (endian, length) in [(Endian::Big, [0, 9]), (Endian::Little, [9, 0])] {
        let bytes = binary::write_compound("r\0😀", &map, endian).unwrap();
        assert_eq!(&bytes[..3], &[tag::COMPOUND, length[0], length[1]]);
        assert_eq!(&bytes[3..12], &[b'r', 0xc0, 0x80, 0xed, 0xa0, 0xbd, 0xed, 0xb8, 0x80]);
        let (name, restored) = binary::read_compound(&bytes, endian).unwrap();
        assert_eq!(name, "r\0😀");
        assert_eq!(restored, map);
        assert_eq!(binary::write_compound(&name, &restored, endian).unwrap(), bytes);
    }
}

#[test]
fn compound_edit_order_is_a_binary_invariant_and_an_empty_list_writes_end() {
    let mut map = NbtMap::new();
    map.insert("first".into(), NbtValue::Int(1));
    map.insert("second".into(), NbtValue::Int(2));
    map.insert("first".into(), NbtValue::Int(3));
    map.remove("second");
    map.insert("second".into(), NbtValue::List(NbtList::new()));
    for endian in [Endian::Big, Endian::Little] {
        let bytes = binary::write_compound("", &map, endian).unwrap();
        let (_, restored) = binary::read_compound(&bytes, endian).unwrap();
        assert_eq!(restored.key_iter().map(|text| text.as_str().expect("scalar fixture key")).collect::<Vec<_>>(), ["first", "second"]);
        let Some(NbtValue::List(empty)) = restored.get("second") else { panic!("missing list") };
        assert_eq!(empty.element_type(), tag::END);
        assert_eq!(binary::write_compound("", &restored, endian).unwrap(), bytes);
    }
}

#[test]
fn entity_carrier_preserves_js_coercions_order_and_refusals_without_a_js_value_tree() {
    let source = r#"{"10":{"String":"ten"},"2":{"Byte":"12"},"a":{"Boolean":[]},"b":{"Double":null},"c":{"String":[1,null,2]},"d":{},"e":{"Future":{"x":1}},"f":{"Compound":"😀"}}"#;
    let map = entity_json::from_json(source).unwrap();
    assert_eq!(map.key_iter().map(|text| text.as_str().expect("scalar fixture key")).collect::<Vec<_>>(), ["2", "10", "a", "b", "c", "d", "e", "f"]);
    assert_eq!(map.get("2"), Some(&NbtValue::Byte(12)));
    assert_eq!(map.get("a"), Some(&NbtValue::Byte(1)));
    assert_eq!(map.get("b"), Some(&NbtValue::Double(0.0)));
    assert_eq!(map.get("c"), Some(&NbtValue::String("1,,2".into())));
    assert_eq!(map.get("d"), Some(&NbtValue::String(String::new().into())));
    assert_eq!(map.get("e"), Some(&NbtValue::String("[object Object]".into())));
    assert_eq!(map.get("f").unwrap().as_compound().unwrap().len(), 2, "String Object.entries uses UTF-16 units");
    assert!(entity_json::to_json(&map).starts_with(r#"{"2":{"Byte":12},"10":{"String":"ten"}"#));
    for invalid in [r#"{"a":{"List":0}}"#, r#"{"a":{"Compound":null}}"#, r#"{"a":{"IntArray":{}}}"#] {
        assert!(entity_json::from_json(invalid).is_none(), "{invalid}");
    }
    let mut controls = NbtMap::new();
    controls.insert("name".into(), NbtValue::String("\u{8}\u{c}".into()));
    assert_eq!(entity_json::to_json(&controls), r#"{"name":{"String":"\b\f"}}"#);
}

#[test]
fn double_boundary_formatting_reuses_the_simulators_number_algorithm() {
    for value in [100_000_000_000_000_010.0, 1e-7, 1e-6, 1e20, 1e21, -0.0, f64::MAX] {
        assert_eq!(snbt::to_snbt(&NbtValue::Double(value)), nbt::JavaString::from(format!("{}D", nbt::number::num_to_string(value))));
    }
    assert_eq!(snbt::to_snbt(&NbtValue::Float(0.1)), "0.1F");
    assert_eq!(snbt::to_snbt(&NbtValue::Float(f32::MAX)), "3.4028235e+38F");
}

#[test]
fn a_logical_empty_key_compound_survives_homogeneous_and_mixed_lists() {
    // ListTag.wrapIfNeeded wraps a wrapper-shaped compound in EVERY compound-typed list, so the reader's single
    // unwrap restores the logical `{"": 1}` whether or not the list has siblings of other types (WM-006).
    let mut escaped = NbtMap::new();
    escaped.insert("".into(), NbtValue::Int(1));
    let mut ordinary = NbtMap::new();
    ordinary.insert("a".into(), NbtValue::Int(2));
    let lists = [
        vec![NbtValue::Compound(escaped.clone())],
        vec![NbtValue::Compound(escaped.clone()), NbtValue::Compound(ordinary.clone())],
        vec![NbtValue::Compound(escaped.clone()), NbtValue::String("s".into())],
        vec![NbtValue::Int(3), NbtValue::Compound(ordinary)],
        vec![NbtValue::Int(3), NbtValue::Int(4)],
    ];
    for items in lists {
        let mut root = NbtMap::new();
        root.insert("list".into(), NbtValue::List(NbtList::from(items)));
        for endian in [Endian::Big, Endian::Little] {
            let bytes = binary::write_compound("", &root, endian).unwrap();
            let (_, restored) = binary::read_compound(&bytes, endian).unwrap();
            assert_eq!(restored, root);
            assert_eq!(binary::write_compound("", &restored, endian).unwrap(), bytes);
        }
    }
    // The homogeneous int list keeps its own element type on the wire.
    let mut ints = NbtMap::new();
    ints.insert("l".into(), NbtValue::List(NbtList::from(vec![NbtValue::Int(3)])));
    let bytes = binary::write_compound("", &ints, Endian::Big).unwrap();
    assert_eq!(&bytes[3..10], &[tag::LIST, 0, 1, b'l', tag::INT, 0, 0]);
}

#[test]
fn snbt_string_values_read_back_as_the_same_strings() {
    // The shared conformance cases (mirrored by app/simulation/integration/nbt/snbt.test.ts): a bare token the
    // reader would retype is never written for a string value (WM-007).
    let cases = [
        ("true", "\"true\""),
        ("false", "\"false\""),
        ("+1", "\"+1\""),
        ("+1B", "\"+1B\""),
        ("minecraft_stone", "\"minecraft_stone\""),
    ];
    for (value, spelled) in cases {
        let mut map = NbtMap::new();
        map.insert("true".into(), NbtValue::String(value.into()));
        let written = snbt::compound_to_snbt(&map);
        assert_eq!(written, format!("{{true:{spelled}}}").as_str());
        assert_eq!(snbt::parse_compound(&written).unwrap(), map);
    }
    // Pasted bare tokens keep their lenient typing.
    let pasted = snbt::parse_compound("{a:true,b:+1B,c:stone}").unwrap();
    assert_eq!(pasted.get("a"), Some(&NbtValue::Byte(1)));
    assert_eq!(pasted.get("b"), Some(&NbtValue::Byte(1)));
    assert_eq!(pasted.get("c"), Some(&NbtValue::String("stone".into())));
}
