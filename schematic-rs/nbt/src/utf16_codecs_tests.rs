use crate::{binary, entity_json, json, mutf8, snbt, JavaString, NbtMap, NbtValue};

fn round_trip(units: &[u16]) {
    let text = JavaString::from_utf16(units);
    let mut modified = Vec::new();
    mutf8::encode_into(&text, &mut modified);
    assert_eq!(modified.len(), mutf8::encoded_len(&text));
    assert_eq!(mutf8::decode(&modified).unwrap().utf16().collect::<Vec<_>>(), units);

    let mut map = NbtMap::new();
    map.insert(text.clone(), NbtValue::String(text.clone()));
    for endian in [binary::Endian::Big, binary::Endian::Little] {
        let bytes = binary::write_compound(&text, &map, endian).unwrap();
        let (name, restored) = binary::read_compound(&bytes, endian).unwrap();
        assert_eq!(name.utf16().collect::<Vec<_>>(), units);
        assert_eq!(restored, map);
        assert_eq!(restored.get(&text).unwrap().as_java_string().unwrap().utf16().collect::<Vec<_>>(), units);
    }

    let written = snbt::compound_to_snbt(&map);
    assert_eq!(snbt::parse_compound(&written).unwrap(), map);
    assert_eq!(entity_json::from_json(&entity_json::to_json(&map)).unwrap(), map);

    let mut object = json::Map::new();
    object.insert(text.clone(), json::Value::String(text.clone()));
    let original = json::Value::Object(object);
    let written = original.to_string();
    let restored = json::from_str(&written).unwrap();
    assert_eq!(restored, original);
    assert_eq!(restored.get(&text).unwrap().as_java_string().unwrap().utf16().collect::<Vec<_>>(), units);
}

#[test]
fn every_utf16_unit_survives_every_nbt_codec_as_keys_values_and_root_names() {
    // Bounded chunks stay below DataOutput.writeUTF's 16-bit byte count while
    // covering NUL, controls, quotes, every high/low surrogate, and every BMP unit.
    for start in (0..=u16::MAX as u32).step_by(128) {
        let units: Vec<_> = (start..start + 128).map(|unit| unit as u16).collect();
        round_trip(&units);
    }
}

#[test]
fn surrogate_pairs_isolates_and_real_replacement_characters_do_not_alias() {
    for units in [
        vec![0xd800], vec![0xdc00], vec![0xfffd], vec![0xd83d, 0xde00],
        vec![0xd800, 0xd83d, 0xde00, 0xdc00, 0, 0xfffd, 0xfeff],
    ] {round_trip(&units);}
    let value = json::from_str(r#"{"\ud800":"\udc00","\ufffd":"\ud83d\ude00"}"#).unwrap();
    let high = JavaString::from_utf16(&[0xd800]);
    assert_eq!(value.get(&high).unwrap().as_java_string().unwrap().utf16().collect::<Vec<_>>(), [0xdc00]);
    assert_eq!(value.get("�").unwrap().as_str(), Some("😀"));
    assert!(value.get("\\ud800").is_none());
    assert_eq!(json::from_str(value.to_string()).unwrap(), value);
}

#[test]
fn java_modified_utf8_refuses_scalar_four_byte_spellings() {
    assert!(mutf8::decode("😀".as_bytes()).is_err());
}

#[test]
fn shared_quoted_decoder_borrows_original_text_and_returns_exact_end_offset() {
    let raw = JavaString::from_utf16(&[0xd800]);
    let source = JavaString::concat(&[&"{\"key\":\"", &raw, &"\\udc00\",123}"]);
    let (decoded, end) = json::parse_string_at(&source, 7).unwrap();
    assert_eq!(decoded.utf16().collect::<Vec<_>>(), [0xd800, 0xdc00]);
    assert_eq!(&source.as_bytes()[end..], b",123}");
    assert!(json::parse_string_at(&source, 0).is_err());
    assert!(json::parse_string_at(&source, usize::MAX).is_err());
}
