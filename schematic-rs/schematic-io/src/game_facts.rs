//! One immutable, game-derived world-file fact table per codec instance.
thread_local! {static FACTS:nbt::json::Value=nbt::json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"),"/../../app/generated/worldMapFacts.json"))).expect("generated world-file facts");}
pub fn with<T>(read: impl FnOnce(&nbt::json::Value) -> T) -> T {
    FACTS.with(read)
}
/// UI carriers identify their block; the file model identifies the actual block-entity type.
pub fn block_entity_type(id: &str) -> String {
    block_entity_type_for_block(id).unwrap_or_else(|| id.to_owned())
}

/// Only blocks registered with a block-entity type may supply an omitted file-record id.
pub fn block_entity_type_for_block(block: &str) -> Option<String> {
    with(|facts| facts["blockEntities"][block].as_str().map(str::to_owned))
}
