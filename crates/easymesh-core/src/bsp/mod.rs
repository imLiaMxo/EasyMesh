//! Reading Source engine `.bsp` maps.

use std::sync::Arc;

#[cfg(any(test, feature = "test-support"))]
mod builder;
mod entities;
mod geometry;
mod lumps;
mod pvs;

#[cfg(any(test, feature = "test-support"))]
pub use builder::MapBuilder;
pub use entities::{parse_entities, Entity};
pub use geometry::{BspBrush, BspBrushSide, BspDisplacement, BspModel, BspPlane};
pub(crate) use lumps::{records, Lumps, HEADROOM, LUMP_GAME, LZMA_ID};

pub(crate) use geometry::DISP_POWERS;
pub use pvs::VisData;
pub(crate) use pvs::{ClusterSet, Costs, Place, PlaceLimits, Pvs};

use glam::Vec3;

use crate::props::{read_static_props, unreadable_static_props, StaticProps};
use geometry::{Geometry, Leaf, LeafTree};
use pvs::StoredRows;

/// Why a `.bsp` could not be read.
#[derive(Debug, thiserror::Error)]
pub enum BspError {
    #[error("not a Source BSP file")]
    NotBsp,
    #[error("unsupported BSP version {0}")]
    UnsupportedVersion(u32),
    /// Holds the name of the format.
    #[error("the {0} is not supported")]
    UnsupportedFormat(&'static str),
    #[error("lump {lump} runs past the end of the file")]
    Truncated { lump: usize },
    #[error("lump {lump} is not a whole number of records")]
    BadLumpSize { lump: usize },
    #[error("lump {lump} could not be decompressed")]
    Lzma { lump: usize },
    #[error("lump {lump} refers to an index that does not exist")]
    BadIndex { lump: usize },
    #[error("lump {lump} is larger than any map needs")]
    TooMany { lump: usize },
}

/// The parts of a map that nav generation reads.
#[derive(Debug, Clone)]
pub struct Bsp {
    pub version: u32,
    pub file_size: u32,
    pub entities: Vec<Entity>,
    pub planes: Vec<BspPlane>,
    pub brush_sides: Vec<BspBrushSide>,
    pub brushes: Vec<BspBrush>,
    /// Model 0 is the world; brush entities refer to the others by number.
    pub models: Vec<BspModel>,
    leaf_tree: LeafTree,
    stored_rows: StoredRows,
    pub displacements: Vec<BspDisplacement>,
    /// The zip archive of files packed into the map, or empty if it has none.
    /// Shared, since it can be most of the map.
    pub pakfile: Arc<[u8]>,
    pub static_props: StaticProps,
}

impl Bsp {
    pub fn parse(bytes: &[u8]) -> Result<Bsp, BspError> {
        let lumps = Lumps::new(bytes)?;
        let entities = parse_entities(&lumps.lump(lumps::LUMP_ENTITIES, lumps::MAX_ENTITIES_SIZE)?);
        let geometry = Geometry::read(&lumps)?;
        Ok(Bsp {
            stored_rows: StoredRows::read(&lumps),
            version: lumps.version,
            // Lump offsets are 32-bit, so a real map never reaches the limit.
            file_size: u32::try_from(bytes.len()).unwrap_or(u32::MAX),
            entities,
            planes: geometry.planes,
            brush_sides: geometry.brush_sides,
            brushes: geometry.brushes,
            models: geometry.models,
            leaf_tree: geometry.leaf_tree,
            displacements: geometry.displacements,
            // The engine never compresses this lump, only the files in it.
            pakfile: lumps.raw(lumps::LUMP_PAKFILE).into(),
            // Damage in there is no reason to do without the map.
            static_props: read_static_props(&lumps)
                .unwrap_or_else(|error| unreadable_static_props(&lumps, &error)),
        })
    }

    /// The leaf of the world that `point` is in. The map compiler makes everything
    /// outside a sealed map solid. `None` if the world is not divided into leaves,
    /// or if the way to the leaf is damaged.
    pub(crate) fn leaf_at(&self, point: Vec3) -> Option<&Leaf> {
        self.leaf_tree.leaf_at(&self.planes, point)
    }

    /// Which parts of the map may see each other. Reads the data anew each time.
    pub(crate) fn pvs(&self) -> Pvs<'_> {
        Pvs::new(&self.leaf_tree, &self.planes, &self.stored_rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::vec3;

    fn sample() -> MapBuilder {
        MapBuilder::new()
            .solid_box(vec3(-64., -64., -16.), vec3(64., 64., 0.))
            .entity(&[("classname", "info_player_start"), ("origin", "0 0 1")])
            .brush_entity(
                &[("classname", "func_door")],
                &[(vec3(0., 0., 0.), vec3(8., 8., 8.), 1)],
            )
            .displacement(
                [
                    vec3(0., 0., 0.),
                    vec3(0., 128., 0.),
                    vec3(128., 128., 0.),
                    vec3(128., 0., 0.),
                ],
                2,
                &[0.0; 25],
            )
    }

    /// Byte offset of lump `i`'s directory entry.
    fn entry(i: usize) -> usize {
        8 + i * 16
    }

    #[test]
    fn rejects_non_bsp() {
        assert!(matches!(Bsp::parse(b"not a map"), Err(BspError::NotBsp)));
        assert!(matches!(Bsp::parse(b""), Err(BspError::NotBsp)));
    }

    #[test]
    fn rejects_unknown_version() {
        let mut b = MapBuilder::new().build();
        b[4] = 42;
        assert!(matches!(
            Bsp::parse(&b),
            Err(BspError::UnsupportedVersion(42))
        ));
    }

    #[test]
    fn accepts_versions_19_to_21() {
        for version in [19, 20, 21] {
            let mut b = MapBuilder::new().build();
            b[4] = version;
            assert_eq!(Bsp::parse(&b).unwrap().version, u32::from(version));
        }
    }

    /// Reorders every directory entry to version, offset, length, four-byte
    /// code, as in Left 4 Dead 2.
    fn in_l4d2_order(mut b: Vec<u8>) -> Vec<u8> {
        b[4] = 21;
        for i in 0..64 {
            // The version moves in front of the offset and the length.
            b[entry(i)..entry(i) + 12].rotate_right(4);
        }
        b
    }

    #[test]
    fn l4d2_directory_order_is_reported_as_unsupported() {
        for compress in [false, true] {
            let b = in_l4d2_order(sample().compress_lumps(compress).build());
            let error = Bsp::parse(&b).unwrap_err();
            assert!(matches!(
                error,
                BspError::UnsupportedFormat("Left 4 Dead 2 map format")
            ));
            assert_eq!(
                error.to_string(),
                "the Left 4 Dead 2 map format is not supported"
            );
        }
    }

    #[test]
    fn only_version_21_maps_can_be_in_l4d2_order() {
        for version in [19, 20] {
            let mut b = in_l4d2_order(sample().build());
            b[4] = version;
            assert!(!matches!(
                Bsp::parse(&b),
                Ok(_) | Err(BspError::UnsupportedFormat(_))
            ));
        }
    }

    #[test]
    fn damaged_version_21_maps_are_not_taken_for_l4d2() {
        let mut good = sample().build();
        good[4] = 21;
        assert_eq!(Bsp::parse(&good).unwrap().brushes.len(), 2);
        // One bad entry, whichever field it is in.
        for at in entry(0)..entry(64) {
            for value in [0x00, 0x7f, 0xff] {
                let mut bad = good.clone();
                bad[at] = value;
                let result = Bsp::parse(&bad);
                assert!(!matches!(result, Err(BspError::UnsupportedFormat(_))));
            }
        }
        // Cut short, so that most lumps are missing.
        let result = Bsp::parse(&good[..lumps::HEADER_SIZE]);
        assert!(matches!(result, Err(BspError::Truncated { .. })));
    }

    #[test]
    fn spawns_of_a_real_map_are_inside_it() {
        let Some(bytes) = crate::testmaps::real_map() else {
            return;
        };
        let bsp = Bsp::parse(&bytes).unwrap();
        let is_solid = |leaf: &Leaf| leaf.contents & crate::collision::CONTENTS_SOLID != 0;
        let spawns = bsp.entities.iter();
        let spawns = spawns.filter(|e| e.classname().starts_with("info_player_"));
        let mut count = 0;
        for spawn in spawns {
            let above = spawn.vec3("origin").unwrap() + Vec3::Z * 35.5;
            let leaf = bsp.leaf_at(above).unwrap();
            assert!(!is_solid(leaf) && leaf.area > 0, "{above}: {leaf:?}");
            count += 1;
        }
        assert!(count > 5, "{count}");
        for far in [Vec3::splat(16_000.0), Vec3::splat(-16_000.0)] {
            let leaf = bsp.leaf_at(far).unwrap();
            assert!(is_solid(leaf) && leaf.area == 0, "{leaf:?}");
        }
    }

    #[test]
    fn every_truncation_is_an_error_not_a_panic() {
        for compress in [false, true] {
            let b = sample().compress_lumps(compress).build();
            for n in 0..b.len() {
                assert!(Bsp::parse(&b[..n]).is_err(), "length {n}");
            }
        }
    }

    #[test]
    fn lump_offset_past_end_is_truncated() {
        let mut b = sample().build();
        b[entry(0)..entry(0) + 4].copy_from_slice(&0x7fff_ffff_u32.to_le_bytes());
        assert!(matches!(
            Bsp::parse(&b),
            Err(BspError::Truncated { lump: 0 })
        ));
    }

    #[test]
    fn lump_length_past_end_is_truncated_for_any_lump() {
        let mut b = sample().build();
        b[entry(63) + 4..entry(63) + 8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            Bsp::parse(&b),
            Err(BspError::Truncated { lump: 63 })
        ));
    }

    #[test]
    fn reads_entities() {
        let b = MapBuilder::new()
            .entity(&[("classname", "info_player_start"), ("origin", "8 -16 1")])
            .build();
        let bsp = Bsp::parse(&b).unwrap();
        assert_eq!(bsp.version, 20);
        assert_eq!(bsp.entities[0].classname(), "worldspawn");
        let e = bsp
            .entities
            .iter()
            .find(|e| e.classname() == "info_player_start")
            .unwrap();
        assert_eq!(e.vec3("origin"), Some(vec3(8., -16., 1.)));
        assert_eq!(bsp.file_size as usize, b.len());
    }

    #[test]
    fn brush_entities_get_model_numbers_in_call_order() {
        let cube = [(vec3(0., 0., 0.), vec3(8., 8., 8.), 1)];
        let b = MapBuilder::new()
            .brush_entity(&[("classname", "func_door")], &cube)
            .entity(&[("classname", "light")])
            .brush_entity(&[("classname", "func_wall")], &cube)
            .build();
        let bsp = Bsp::parse(&b).unwrap();
        let models: Vec<_> = bsp
            .entities
            .iter()
            .map(|e| (e.classname(), e.brush_model()))
            .collect();
        assert_eq!(
            models,
            [
                ("worldspawn", None),
                ("func_door", Some(1)),
                ("light", None),
                ("func_wall", Some(2)),
            ]
        );
    }

    #[test]
    fn compressed_lumps_parse_the_same() {
        let plain = sample().build();
        let packed = sample().compress_lumps(true).build();
        assert_eq!(&packed[1036..1040], b"LZMA");
        let packed = Bsp::parse(&packed).unwrap();
        let plain = Bsp::parse(&plain).unwrap();
        assert_eq!(packed.entities, plain.entities);
        assert_eq!(packed.brushes.len(), 2);
        assert_eq!(packed.models[1].brushes, plain.models[1].brushes);
        assert_eq!(packed.displacements[0].verts, plain.displacements[0].verts);
    }

    #[test]
    fn pakfile_is_the_raw_lump() {
        for compress in [false, true] {
            let map = sample().compress_lumps(compress);
            assert!(Bsp::parse(&map.build()).unwrap().pakfile.is_empty());

            let map = sample()
                .compress_lumps(compress)
                .packed_file("a.txt", b"hello");
            let pakfile = Bsp::parse(&map.build()).unwrap().pakfile;
            assert!(pakfile.starts_with(b"PK\x03\x04"));
        }
    }

    #[test]
    fn corrupt_compressed_lumps_never_panic() {
        let b = sample().compress_lumps(true).build();
        for i in 1036..b.len() {
            for flip in [0x01, 0x80, 0xff] {
                let mut bad = b.clone();
                bad[i] ^= flip;
                let _ = Bsp::parse(&bad);
            }
        }
    }

    #[test]
    fn corrupt_directory_and_geometry_never_panic() {
        let b = sample().build();
        // Every directory byte, then every lump byte.
        for i in 4..b.len() {
            for flip in [0x01, 0x80, 0xff] {
                let mut bad = b.clone();
                bad[i] ^= flip;
                let _ = Bsp::parse(&bad);
            }
        }
    }
}
