//! Admission of untrusted size fields before allocation: a capacity a file declares is checked against the content
//! the file actually holds before anything is sized from it, so a four-byte field cannot demand gigabytes. The
//! native sibling of `sim-core`'s `core/capacity.rs`.

/// A declared capacity the content cannot justify.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapacityRefusal {
    pub field: &'static str,
    pub declared: u64,
    pub budget: u64,
}

impl std::fmt::Display for CapacityRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} declares {} slots, more than the {} its content can use",
            self.field, self.declared, self.budget
        )
    }
}

impl std::error::Error for CapacityRefusal {}

impl From<CapacityRefusal> for crate::formats::FormatError {
    fn from(refusal: CapacityRefusal) -> Self {
        crate::formats::FormatError(refusal.to_string())
    }
}

/// Admit `declared` slots of `field` against `budget`, a bound derived from the bytes actually present. The
/// admitted count is safe to allocate.
pub fn admit(field: &'static str, declared: u64, budget: u64) -> Result<usize, CapacityRefusal> {
    match usize::try_from(declared) {
        Ok(slots) if declared <= budget => Ok(slots),
        _ => Err(CapacityRefusal { field, declared, budget }),
    }
}

/// The coordinate domain a schematic's content may occupy: every block coordinate within
/// `±SCENE_COORDINATE_LIMIT`. Far beyond the game's ±30M world border, and small enough that any difference or
/// extent of two admitted coordinates fits an `i32`, so no later frame shift or size can wrap.
pub const SCENE_COORDINATE_LIMIT: i64 = 1 << 29;

/// A spatial field outside [`SCENE_COORDINATE_LIMIT`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpatialRefusal {
    pub field: &'static str,
    pub value: i64,
}

impl std::fmt::Display for SpatialRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} reaches coordinate {}, outside the supported ±{}", self.field, self.value, SCENE_COORDINATE_LIMIT)
    }
}

impl std::error::Error for SpatialRefusal {}

impl From<SpatialRefusal> for crate::formats::FormatError {
    fn from(refusal: SpatialRefusal) -> Self {
        crate::formats::FormatError(refusal.to_string())
    }
}

/// Admit one coordinate computed in wide arithmetic.
pub fn coordinate(field: &'static str, value: i64) -> Result<i32, SpatialRefusal> {
    if (-SCENE_COORDINATE_LIMIT..=SCENE_COORDINATE_LIMIT).contains(&value) {
        Ok(value as i32)
    } else {
        Err(SpatialRefusal { field, value })
    }
}

/// A box of admitted coordinates: its min corner and its (positive) extent on each axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpatialBox {
    pub min: [i32; 3],
    pub size: [i32; 3],
}

impl SpatialBox {
    /// The box from an inclusive min and max corner computed in wide arithmetic, both admitted.
    pub fn from_corners(field: &'static str, lo: [i64; 3], hi: [i64; 3]) -> Result<SpatialBox, SpatialRefusal> {
        let mut min = [0; 3];
        let mut size = [0; 3];
        for a in 0..3 {
            min[a] = coordinate(field, lo[a].min(hi[a]))?;
            let max = coordinate(field, lo[a].max(hi[a]))?;
            // Both ends lie in the domain, so the extent is at most 2^30 + 1.
            size[a] = max - min[a] + 1;
        }
        Ok(SpatialBox { min, size })
    }

    /// The number of cells, exact.
    pub fn volume(&self) -> u128 {
        self.size.iter().map(|&v| v as u128).product()
    }

    /// The coordinate `offset` cells past the min corner, admitted.
    pub fn cell(&self, field: &'static str, offset: [i32; 3]) -> Result<[i32; 3], SpatialRefusal> {
        let mut out = [0; 3];
        for a in 0..3 {
            out[a] = coordinate(field, i64::from(self.min[a]) + i64::from(offset[a]))?;
        }
        Ok(out)
    }
}

/// Admit a decoded schematic's positions: every cell and block entity inside the scene domain. Readers that build
/// coordinates from file fields admit them as they compute; this is the one check every reader's output passes.
pub fn admit_scene(schematic: &crate::model::Schematic) -> Result<(), SpatialRefusal> {
    let c = &schematic.cells;
    for column in [&c.x, &c.y, &c.z] {
        for &v in column.iter() {
            coordinate("cell", i64::from(v))?;
        }
    }
    for be in &schematic.block_entities {
        for v in be.pos {
            coordinate("block entity", i64::from(v))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spatial_boxes_admit_wide_arithmetic_before_narrowing() {
        let b = SpatialBox::from_corners("box", [-2, 0, 5], [1, 0, 3]).unwrap();
        assert_eq!(b, SpatialBox { min: [-2, 0, 3], size: [4, 1, 3] });
        assert_eq!(b.volume(), 12);
        let far = i64::from(i32::MAX) + 1;
        assert_eq!(SpatialBox::from_corners("box", [0, 0, 0], [far, 0, 0]), Err(SpatialRefusal { field: "box", value: far }));
        assert!(coordinate("x", SCENE_COORDINATE_LIMIT).is_ok());
        assert!(coordinate("x", -SCENE_COORDINATE_LIMIT - 1).is_err());
    }

    #[test]
    fn admits_within_the_budget_and_refuses_beyond_it() {
        assert_eq!(admit("x", 3, 3), Ok(3));
        assert_eq!(
            admit("PaletteMax", u64::from(u32::MAX), 2),
            Err(CapacityRefusal { field: "PaletteMax", declared: u64::from(u32::MAX), budget: 2 })
        );
    }
}
