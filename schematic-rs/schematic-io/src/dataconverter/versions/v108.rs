//! V108 (15w32c + 4) — schematic-relevant subset of `V108.java`.
//!
//! VERSION = MCVersions.V15W32C (104) + 4 = 108.
//!
//! Ported: the ENTITY structure converter (V108.java:19-42) that turns a legacy
//! String `UUID` field into the `UUIDMost`/`UUIDLeast` long pair. It parses the
//! string, removes `UUID`, and sets `UUIDMost = mostSignificantBits` /
//! `UUIDLeast = leastSignificantBits`. If `UUID` is absent, or parsing fails,
//! the converter is a no-op (Java returns null without further mutation, though
//! note Java still removes `UUID` before attempting the parse — replicated here).

use super::super::full_uuid::{format_uuid, parse_uuid};
use super::super::registry::RegistryBuilder;
use super::super::types::MapExt;

const VERSION: i32 = 108;

pub fn register(reg: &mut RegistryBuilder) {
    reg.entity.add_structure_converter(
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            // Any present string is removed; non-scalar text fails UUID.fromString like other bad text.
            let Some(uuid_string) = data.get_java_string("UUID").cloned() else {
                return;
            };
            data.take("UUID");

            if let Some((most, least)) = uuid_string.as_str().and_then(parse_uuid) {
                data.set_i64("UUIDMost", most);
                data.set_i64("UUIDLeast", least);
            }
        }),
    );

    // Reverse of V108.java:19-42 — recombine the UUIDMost/UUIDLeast long pair
    // back into the canonical String `UUID` (JDK UUID.toString layout). Exact
    // inverse of the forward split, so this is lossless (bucket B). Only acts
    // when both halves are present (mirrors the forward only emitting both).
    reg.entity.add_reverse_converter(
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            let most = match data.get_long("UUIDMost") {
                Some(v) => v,
                None => return,
            };
            let least = match data.get_long("UUIDLeast") {
                Some(v) => v,
                None => return,
            };
            data.take("UUIDMost");
            data.take("UUIDLeast");
            data.set_string("UUID", format_uuid(most, least));
        }),
    );
}
