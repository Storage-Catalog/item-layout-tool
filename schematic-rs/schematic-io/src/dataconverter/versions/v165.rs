//! V165 (MCVersions.V1_9_PRE2 = 165) — schematic-relevant subset of V165.java.
//!
//! - ITEM_STACK structure converter: for items with id minecraft:written_book,
//!   rewrites each STRING entry of tag.pages from lenient legacy JSON into a
//!   strict JSON text component via ComponentUtils.convertFromLenient.
//!   Mirrors Java's null-guards: bail if not a written_book, if tag is absent,
//!   or if pages is absent. Only String list entries are rewritten (Java reads
//!   pages as a list of ObjectType.STRING).

use crate::nbt::NbtValue;

use super::super::helpers::{convert_from_lenient, legacy_text_preimage};
use super::super::registry::RegistryBuilder;
use super::super::types::{MapExt, ObjectType};

const VERSION: i32 = 165;

pub fn register(reg: &mut RegistryBuilder) {
    reg.item_stack.add_structure_converter(
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            // Java: bail unless id is exactly minecraft:written_book.
            if data.get_java_string("id").and_then(nbt::JavaString::as_str) != Some("minecraft:written_book") {
                return;
            }

            // Java: getMap("tag") returns null when absent -> no change.
            let tag = match data.get_map_mut("tag") {
                Some(tag) => tag,
                None => return,
            };

            // Java: getList("pages", STRING) returns null when absent -> no change.
            let pages = match tag.get_list_of_mut("pages", ObjectType::String) {
                Some(pages) => pages,
                None => return,
            };

            for page in pages.iter_mut() {
                if let NbtValue::String(s) = page {
                    *s = convert_from_lenient(&*s).into();
                }
            }
        }),
    );

    // Reverse: write each page as the legacy lenient string the forward reads back as the same component
    // (`helpers::legacy_text_preimage`): plain `{"text": s}` pages unwrap to `s` only where that is a preimage,
    // every other page keeps its JSON, which the lenient reader accepts verbatim. Non-string pages are foreign.
    reg.item_stack.add_reverse_converter_for_id(
        "minecraft:written_book",
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            let Some(pages) = data
                .get_map_mut("tag")
                .and_then(|tag| tag.get_list_unchecked_mut("pages"))
            else {
                return;
            };
            for page in pages.iter_mut() {
                if let NbtValue::String(text) = page {
                    *text = legacy_text_preimage(text);
                }
            }
        }),
    );
}
