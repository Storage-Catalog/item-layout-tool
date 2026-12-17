//! The same datafetcher-generated colors the canvas uses; no independently maintained block rules.
use crate::model::BlockState;
pub fn is_invisible(state: &BlockState) -> bool {
    crate::game_facts::with(|facts| {
        facts["variants"][state.to_block_string().as_str()]
            .as_u64()
            .or_else(|| facts["defaults"][state.name.as_str()].as_u64())
            == Some(0)
    })
}
