//! Admission budgets and on-disk constants. A chunk is untrusted, not a runtime hot path.
pub const MAX_CHUNK_BYTES: usize = 32 << 20;
pub const MAX_SELECTED_BLOCKS: usize = 16_000_000;
pub const MAX_SELECTED_ENTITIES: usize = 50_000;
pub const MAX_SELECTED_CHUNKS: usize = 16_384;
pub const MIN_WORLD_DATA_VERSION: i32 = 99;
pub const MIN_PALETTED_DATA_VERSION: i32 = 1451;
pub const STATUS_CHUNK_DATA_VERSION: i32 = 1466;
pub const PADDED_WORD_DATA_VERSION: i32 =
    crate::dataconverter::version::CHUNK_PADDED_STORAGE_VERSION;
pub const WORLD_OUTPUT_DATA_VERSION: i32 = crate::dataconverter::CANONICAL_DATA_VERSION;
pub const LZ4_MAGIC: &[u8; 8] = b"LZ4Block";
pub const LZ4_HASH_SEED: u32 = 0x9747b28c;
pub const XX_P1: u32 = 0x9e3779b1;
pub const XX_P2: u32 = 0x85ebca77;
pub const XX_P3: u32 = 0xc2b2ae3d;
pub const XX_P4: u32 = 0x27d4eb2f;
pub const XX_P5: u32 = 0x165667b1;
pub const MAX_NBT_HEAP_BYTES: usize = 64 << 20;
pub const NESTED_STATES_DATA_VERSION: i32 = 2832;
pub const FLAT_CHUNK_DATA_VERSION: i32 = 2842;
pub const FULLCHUNK_STATUS_VERSION: i32 = 1905;
pub const FULL_STATUS_VERSION: i32 = 1911;
