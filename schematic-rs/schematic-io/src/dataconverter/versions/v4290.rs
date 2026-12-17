//! V4290 — JSON text becomes NBT at step 0; decoded components are walked at step 1.
//! Dynamic decoding is registered by full_content. Both text schemas share its traversal.
use super::super::{
    full_content::{TextSchema, walk_text},
    registry::RegistryBuilder,
};
use std::sync::Arc;

pub fn register(reg: &mut RegistryBuilder) {
    reg.text_component.add_value_walker(
        4290,
        1,
        Arc::new(|reg, value, from, to| {
            walk_text(reg, value, from, to, TextSchema::NestedHover);
        }),
    );
}
