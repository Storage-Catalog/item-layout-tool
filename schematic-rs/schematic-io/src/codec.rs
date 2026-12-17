//! The game's primitive codecs over NBT (`NbtOps` under DataFixerUpper's `Codec.BOOL`/`INT`/`LONG`/`FLOAT`/
//! `DOUBLE`/`INT_STREAM` and `listOf`): the readers for saved data the game decodes through a codec.
//!
//! These are NOT DataConverter's getters ([`crate::dataconverter::types`]): a converter reads a `CompoundTag` by its
//! getter rules (an absent or differently typed key is the default), while a codec accepts any numeric tag and
//! narrows it as the boxed `Number` does, and accepts a sequence in any of its collection spellings. A saved record
//! the game decodes through a codec (game rules, weather, saved ticks, chunk positions, `Vec3`) is read here.
//!
//! Every reader returns `None` exactly where the codec's `DataResult` is an error, so a caller keeps the game's
//! distinction between "absent or invalid" and an explicit zero.

use crate::dataconverter::types::JavaNumber;
use crate::nbt::NbtValue;

/// `NbtOps.getNumberValue`: any numeric tag, boxed; anything else is an error.
pub fn number(value: &NbtValue) -> Option<JavaNumber> {
    JavaNumber::of(value)
}

/// `Codec.BOOL` (`NbtOps.getBooleanValue`): a number whose `doubleValue()` is not zero.
pub fn bool(value: &NbtValue) -> Option<bool> {
    number(value).map(|n| n.double_value() != 0.0)
}

/// `Codec.INT`: a number's `intValue()` (a long wraps, a floating value truncates toward zero and saturates).
pub fn int(value: &NbtValue) -> Option<i32> {
    number(value).map(JavaNumber::int_value)
}

/// `Codec.intRange(min, max)`: `Codec.INT`, then refused outside `min..=max`.
pub fn int_range(value: &NbtValue, min: i32, max: i32) -> Option<i32> {
    int(value).filter(|v| (min..=max).contains(v))
}

/// `Codec.LONG`: a number's `longValue()`.
pub fn long(value: &NbtValue) -> Option<i64> {
    number(value).map(JavaNumber::long_value)
}

/// `Codec.FLOAT`: a number's `floatValue()`.
pub fn float(value: &NbtValue) -> Option<f32> {
    number(value).map(JavaNumber::float_value)
}

/// `Codec.DOUBLE`: a number's `doubleValue()`.
pub fn double(value: &NbtValue) -> Option<f64> {
    number(value).map(JavaNumber::double_value)
}

/// `NbtOps.getStream`/`getList`: the elements of any collection tag (a list, or a byte/int/long array whose
/// elements are the matching numeric tags), each passed to `visit` in order; `None` for a non-collection.
fn for_each_element(value: &NbtValue, mut visit: impl FnMut(&NbtValue) -> Option<()>) -> Option<()> {
    match value {
        NbtValue::List(items) => items.iter().try_for_each(visit),
        NbtValue::ByteArray(items) => items.iter().try_for_each(|&v| visit(&NbtValue::Byte(v))),
        NbtValue::IntArray(items) => items.iter().try_for_each(|&v| visit(&NbtValue::Int(v))),
        NbtValue::LongArray(items) => items.iter().try_for_each(|&v| visit(&NbtValue::Long(v))),
        _ => None,
    }
}

/// The number of elements a collection tag holds, `None` for a non-collection.
fn collection_len(value: &NbtValue) -> Option<usize> {
    Some(match value {
        NbtValue::List(items) => items.len(),
        NbtValue::ByteArray(items) => items.len(),
        NbtValue::IntArray(items) => items.len(),
        NbtValue::LongArray(items) => items.len(),
        _ => return None,
    })
}

/// `Codec.INT_STREAM` (`NbtOps.getIntStream`): an int array as is, else any collection whose every element is a
/// number, each narrowed by `intValue()`. A non-numeric element refuses the whole stream.
pub fn int_stream(value: &NbtValue) -> Option<Vec<i32>> {
    if let NbtValue::IntArray(items) = value {
        return Some(items.clone());
    }
    let mut out = Vec::with_capacity(collection_len(value)?);
    for_each_element(value, |element| {
        out.push(int(element)?);
        Some(())
    })?;
    Some(out)
}

/// `Codec.INT_STREAM` under `Util.fixedSize(stream, N)`: exactly `N` ints (`ChunkPos.CODEC` is `N = 2`,
/// `BlockPos.CODEC` `N = 3`). The cardinality is checked before any element is read.
pub fn fixed_ints<const N: usize>(value: &NbtValue) -> Option<[i32; N]> {
    if collection_len(value)? != N {
        return None;
    }
    let mut out = [0; N];
    let mut index = 0;
    for_each_element(value, |element| {
        out[index] = int(element)?;
        index += 1;
        Some(())
    })?;
    Some(out)
}

/// `Codec.DOUBLE.listOf()` under `Util.fixedSize(list, N)`: exactly `N` numbers, each its `doubleValue()`
/// (`Vec3.CODEC` is `N = 3`). An int list `[1, 64, 2]` is the vector `(1.0, 64.0, 2.0)`.
pub fn fixed_doubles<const N: usize>(value: &NbtValue) -> Option<[f64; N]> {
    if collection_len(value)? != N {
        return None;
    }
    let mut out = [0.0; N];
    let mut index = 0;
    for_each_element(value, |element| {
        out[index] = double(element)?;
        index += 1;
        Some(())
    })?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primitive_codecs_narrow_like_the_boxed_number() {
        // Codec.BOOL is doubleValue() != 0: one half is true, unlike a byte getter's truncation.
        assert_eq!(bool(&NbtValue::Double(0.5)), Some(true));
        assert_eq!(bool(&NbtValue::Byte(0)), Some(false));
        assert_eq!(bool(&NbtValue::String("true".into())), None);
        // Codec.INT wraps a long and truncates a floating value toward zero.
        assert_eq!(int(&NbtValue::Long(4_294_967_297)), Some(1));
        assert_eq!(int(&NbtValue::Float(-0.1)), Some(0));
        assert_eq!(int(&NbtValue::Double(-3.5)), Some(-3));
        assert_eq!(int_range(&NbtValue::Long(4_294_967_297), 0, 10), Some(1));
        assert_eq!(int_range(&NbtValue::Int(-1), 0, 10), None);
    }

    #[test]
    fn sequence_codecs_accept_every_collection_spelling() {
        assert_eq!(fixed_ints::<2>(&NbtValue::IntArray(vec![3, -4])), Some([3, -4]));
        assert_eq!(fixed_ints::<2>(&NbtValue::list(vec![NbtValue::Int(3), NbtValue::Int(-4)])), Some([3, -4]));
        assert_eq!(fixed_ints::<2>(&NbtValue::LongArray(vec![3, -4])), Some([3, -4]));
        assert_eq!(fixed_ints::<2>(&NbtValue::IntArray(vec![3])), None);
        assert_eq!(fixed_ints::<2>(&NbtValue::list(vec![NbtValue::Int(3), NbtValue::String("4".into())])), None);
        assert_eq!(fixed_doubles::<3>(&NbtValue::list(vec![NbtValue::Int(1), NbtValue::Int(64), NbtValue::Int(2)])), Some([1.0, 64.0, 2.0]));
        assert_eq!(fixed_doubles::<3>(&NbtValue::list(vec![NbtValue::Float(0.5), NbtValue::Double(2.0), NbtValue::Byte(3)])), Some([0.5, 2.0, 3.0]));
        assert_eq!(fixed_doubles::<3>(&NbtValue::IntArray(vec![1, 2, 3])), Some([1.0, 2.0, 3.0]));
        assert_eq!(fixed_doubles::<3>(&NbtValue::list(vec![NbtValue::Double(1.0), NbtValue::Double(2.0)])), None);
        assert_eq!(int_stream(&NbtValue::list(vec![NbtValue::Long(5), NbtValue::Double(2.9)])), Some(vec![5, 2]));
    }
}
