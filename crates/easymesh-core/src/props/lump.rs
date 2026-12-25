//! The static props that the map compiler stores in the game lump.

use super::{PropSolid, StaticProp, StaticProps};
use crate::bsp::{records, BspError, Lumps, HEADROOM, LUMP_GAME, LZMA_ID};
use crate::bytes::u32_at;

/// `sprp`, which is stored as a number and so ends up reversed.
const STATIC_PROPS_ID: &[u8; 4] = b"prps";

const NAME_SIZE: usize = 128;
const LEAF_SIZE: usize = 2;

/// Sizes of the records that can be read. Engine branches use the same version
/// numbers for different records, so the size tells more than the version does.
///
/// The published SDK has only the versions named here. It keeps the fields that
/// are read at the same offsets in all four, and none of them has a scale. The
/// other two sizes are reported from other branches: that they have the same
/// offsets is an assumption, not checked against any file.
///
/// In ascending order.
const RECORD_SIZES: [usize; 6] = [
    56, // Version 4.
    60, // Version 5.
    64, // Version 6.
    68, // Unverified.
    72, // Version 10.
    76, // Unverified.
];

// Offsets of the fields in a record.
const ORIGIN: usize = 0;
const ANGLES: usize = 12;
const MODEL: usize = 24;
const SOLID: usize = 30;
/// Up to the end of the last field that is read.
const MIN_RECORD_SIZE: usize = SOLID + 1;

// Props refer to names and to their first leaf by 16-bit numbers.
const MAX_NAMES: usize = 65_536 * HEADROOM;
const MAX_LEAVES: usize = 65_536 * HEADROOM;
/// The map compiler drops props that touch no leaf, so there are no more props
/// than leaves in the list.
const MAX_PROPS: usize = MAX_LEAVES;
/// Three counts and what they count, with the largest records.
const MAX_SIZE: usize = 12
    + MAX_NAMES * NAME_SIZE
    + MAX_LEAVES * LEAF_SIZE
    + MAX_PROPS * RECORD_SIZES[RECORD_SIZES.len() - 1];

/// Reads the static props of a map, if it has any. An error must not stop the
/// map from being used: see [`unreadable_static_props`].
pub(crate) fn read_static_props(lumps: &Lumps) -> Result<StaticProps, BspError> {
    // The engine's tools only ever compress the parts of the game lump, whose
    // offsets would mean nothing if it were compressed as a whole.
    if lumps.raw(LUMP_GAME).starts_with(LZMA_ID) {
        return Ok(StaticProps {
            unsupported: Some("a game lump compressed as a whole is not supported".to_owned()),
            ..StaticProps::default()
        });
    }
    match lumps.game_entry(STATIC_PROPS_ID)? {
        Some(entry) => parse(entry.version, &lumps.game_contents(&entry, MAX_SIZE)?),
        None => Ok(StaticProps::default()),
    }
}

/// What a map has instead of static props if reading them failed with `error`.
pub(crate) fn unreadable_static_props(lumps: &Lumps, error: &BspError) -> StaticProps {
    let reason = match error {
        BspError::Truncated { .. } => "they are cut short or in an unknown format".to_owned(),
        BspError::TooMany { .. } => "there are more than any map needs".to_owned(),
        BspError::Lzma { .. } => "they could not be decompressed".to_owned(),
        BspError::BadIndex { .. } => "one uses a model that is not in the map's list".to_owned(),
        other => other.to_string(),
    };
    let entry = lumps.game_entry(STATIC_PROPS_ID).ok().flatten();
    StaticProps {
        version: entry.map_or(0, |entry| entry.version),
        props: Vec::new(),
        unsupported: Some(format!("the static props could not be read: {reason}")),
    }
}

fn parse(version: u16, data: &[u8]) -> Result<StaticProps, BspError> {
    let mut found = StaticProps {
        version,
        ..StaticProps::default()
    };
    if data.is_empty() {
        return Ok(found);
    }

    let mut rest = data;
    let names = take_counted(&mut rest, NAME_SIZE, MAX_NAMES)?;
    // The leaves that each prop touches, which only drawing needs.
    take_counted(&mut rest, LEAF_SIZE, MAX_LEAVES)?;
    let count = take_count(&mut rest, MAX_PROPS)?;
    if count == 0 {
        return Ok(found);
    }

    let size = rest.len() / count;
    if size < MIN_RECORD_SIZE {
        return Err(BspError::Truncated { lump: LUMP_GAME });
    }
    if !rest.len().is_multiple_of(count) {
        found.unsupported = Some(format!(
            "static prop lump version {version} with {} bytes for {count} props is not supported",
            rest.len()
        ));
        return Ok(found);
    }
    if !RECORD_SIZES.contains(&size) {
        found.unsupported = Some(format!(
            "static prop lump version {version} with {size}-byte records is not supported"
        ));
        return Ok(found);
    }

    let models: Vec<String> = names.chunks_exact(NAME_SIZE).map(model_path).collect();
    found.props = records(rest, size, LUMP_GAME)?
        .map(|record| {
            let model = models
                .get(usize::from(record.u16(MODEL)))
                .ok_or(BspError::BadIndex { lump: LUMP_GAME })?;
            Ok(StaticProp {
                model: model.clone(),
                origin: record.vec3(ORIGIN),
                angles: record.vec3(ANGLES),
                solid: match record.u8(SOLID) {
                    2 => PropSolid::BoundingBox,
                    6 => PropSolid::Collision,
                    _ => PropSolid::None,
                },
                scale: 1.0,
            })
        })
        .collect::<Result<_, BspError>>()?;
    Ok(found)
}

/// Takes a count from the front of `data`. Fails if it is more than `max`.
fn take_count(data: &mut &[u8], max: usize) -> Result<usize, BspError> {
    let count = u32_at(data, 0).ok_or(BspError::Truncated { lump: LUMP_GAME })? as usize;
    if count > max {
        return Err(BspError::TooMany { lump: LUMP_GAME });
    }
    *data = &data[4..];
    Ok(count)
}

/// Takes a count and then that many records of `size` bytes from the front of
/// `data`.
fn take_counted<'a>(data: &mut &'a [u8], size: usize, max: usize) -> Result<&'a [u8], BspError> {
    let count = take_count(data, max)?;
    let (taken, rest) = data
        .split_at_checked(count * size)
        .ok_or(BspError::Truncated { lump: LUMP_GAME })?;
    *data = rest;
    Ok(taken)
}

/// The path in a name field, which is padded with zeros.
fn model_path(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end])
        .replace('\\', "/")
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use glam::{vec3, Vec3};

    use super::*;
    use crate::bsp::{Bsp, MapBuilder};
    use crate::testmaps::{flat_room, real_map};
    use crate::{generate, GenOptions, NavMesh, NoControl, SolidOptions, World};

    /// Byte offset of the game lump's directory entry.
    const ENTRY: usize = 8 + LUMP_GAME * 16;
    const BARREL: &str = "models/props_c17/oildrum001.mdl";

    /// One part of a game lump, `stored` as it is in the file.
    struct Part {
        id: &'static [u8; 4],
        flags: u16,
        version: u16,
        /// Of the contents before compression.
        size: usize,
        stored: Vec<u8>,
    }

    fn plain(id: &'static [u8; 4], version: u16, data: &[u8]) -> Part {
        Part {
            id,
            flags: 0,
            version,
            size: data.len(),
            stored: data.to_vec(),
        }
    }

    fn packed(id: &'static [u8; 4], version: u16, data: &[u8]) -> Part {
        let mut lzma = Vec::new();
        lzma_rs::lzma_compress(&mut &data[..], &mut lzma).unwrap();
        let mut stored = LZMA_ID.to_vec();
        stored.extend((data.len() as u32).to_le_bytes());
        stored.extend((lzma.len() as u32 - 13).to_le_bytes());
        stored.extend(&lzma[..5]);
        stored.extend(&lzma[13..]);
        Part {
            id,
            flags: 1,
            version,
            size: data.len(),
            stored,
        }
    }

    fn put_u32(file: &mut [u8], at: usize, value: usize) {
        file[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
    }

    fn get_u32(file: &[u8], at: usize) -> usize {
        u32_at(file, at).unwrap() as usize
    }

    /// An empty map with `lump` as its game lump, which is at the end.
    fn with_raw_game_lump(lump: &[u8]) -> Vec<u8> {
        let mut file = MapBuilder::new().build();
        let start = file.len();
        put_u32(&mut file, ENTRY, start);
        put_u32(&mut file, ENTRY + 4, lump.len());
        file.extend(lump);
        file
    }

    /// An empty map whose game lump has `parts`.
    fn map_with(parts: &[Part]) -> Vec<u8> {
        let mut offset = MapBuilder::new().build().len() + 4 + parts.len() * 16;
        let mut lump = (parts.len() as u32).to_le_bytes().to_vec();
        for part in parts {
            lump.extend(part.id);
            lump.extend(part.flags.to_le_bytes());
            lump.extend(part.version.to_le_bytes());
            lump.extend((offset as u32).to_le_bytes());
            lump.extend((part.size as u32).to_le_bytes());
            offset += part.stored.len();
        }
        for part in parts {
            lump.extend(&part.stored);
        }
        with_raw_game_lump(&lump)
    }

    /// The contents of a static prop lump: one name, three leaves and `count`
    /// props with records of `size` bytes, which all are the same.
    fn props_lump(size: usize, count: usize) -> Vec<u8> {
        let mut record = Vec::new();
        for value in [8.0_f32, -16.0, 24.5, 10.0, 90.0, -5.0] {
            record.extend(value.to_le_bytes());
        }
        // Model 0, first leaf, leaf count.
        record.extend([0, 0, 1, 0, 2, 0]);
        record.push(6);
        // Nothing past the shared fields may be taken for one of them.
        record.resize(size, 0xee);

        let mut data = 1_u32.to_le_bytes().to_vec();
        let mut name = BARREL.as_bytes().to_vec();
        name.push(0);
        // The compiler does not clear the rest of the field.
        name.resize(NAME_SIZE, b'x');
        data.extend(name);
        data.extend(3_u32.to_le_bytes());
        data.extend([7, 0, 8, 0, 9, 0]);
        data.extend((count as u32).to_le_bytes());
        data.extend(record.repeat(count));
        data
    }

    fn barrel() -> StaticProp {
        StaticProp {
            model: BARREL.to_owned(),
            origin: vec3(8.0, -16.0, 24.5),
            angles: vec3(10.0, 90.0, -5.0),
            solid: PropSolid::Collision,
            scale: 1.0,
        }
    }

    fn read(file: &[u8]) -> StaticProps {
        Bsp::parse(file).unwrap().static_props
    }

    /// Why reading the props of `file` fails. The map itself must be fine, with
    /// `version` and a reason in place of the props.
    fn failure(file: &[u8], version: u16) -> BspError {
        let found = read(file);
        assert_eq!((found.version, found.props.len()), (version, 0));
        let reason = found.unsupported.unwrap();
        assert!(reason.starts_with("the static props could not be read: "));
        read_static_props(&Lumps::new(file).unwrap()).unwrap_err()
    }

    fn sample() -> MapBuilder {
        MapBuilder::new()
            .static_prop(BARREL, vec3(1.0, 2.0, 3.0), vec3(0.0, 45.0, 90.0), 6)
            .static_prop(
                "Models\\Props_Junk\\Wood_Crate001a.MDL",
                vec3(-4.0, 5.5, 0.0),
                Vec3::ZERO,
                0,
            )
            .static_prop(BARREL, Vec3::ZERO, Vec3::ZERO, 2)
    }

    #[test]
    fn builder_props_read_back() {
        for compress in [false, true] {
            // The file goes on after the game lump.
            let map = sample().packed_file("a.txt", b"hello");
            let found = read(&map.compress_lumps(compress).build());
            assert_eq!((found.version, found.unsupported), (6, None));
            let prop = |model: &str, origin, angles, solid| StaticProp {
                model: model.to_owned(),
                origin,
                angles,
                solid,
                scale: 1.0,
            };
            let expected = [
                prop(
                    BARREL,
                    vec3(1.0, 2.0, 3.0),
                    vec3(0.0, 45.0, 90.0),
                    PropSolid::Collision,
                ),
                prop(
                    "models/props_junk/wood_crate001a.mdl",
                    vec3(-4.0, 5.5, 0.0),
                    Vec3::ZERO,
                    PropSolid::None,
                ),
                prop(BARREL, Vec3::ZERO, Vec3::ZERO, PropSolid::BoundingBox),
            ];
            assert_eq!(found.props, expected);
        }
    }

    /// The lump itself stays readable, and its parts do not.
    #[test]
    fn builder_compresses_the_parts_of_the_game_lump() {
        let file = sample().compress_lumps(true).build();
        let start = get_u32(&file, ENTRY);
        assert_eq!(get_u32(&file, start), 2);
        assert_eq!(&file[start + 4..start + 8], STATIC_PROPS_ID);
        let part = get_u32(&file, start + 12);
        assert!(file[part..].starts_with(LZMA_ID));
        // The size in the directory is that of the unpacked contents.
        assert_eq!(get_u32(&file, start + 16), get_u32(&file, part + 4));
    }

    #[test]
    fn record_sizes_56_to_76_are_understood() {
        for (version, size) in [
            (4, 56),
            (5, 60),
            (6, 64),
            (7, 68),
            (9, 72),
            (10, 72),
            (10, 76),
        ] {
            let found = read(&map_with(&[plain(
                STATIC_PROPS_ID,
                version,
                &props_lump(size, 2),
            )]));
            assert_eq!((found.version, found.unsupported), (version, None));
            assert_eq!(found.props, [barrel(), barrel()], "size {size}");
        }
    }

    #[test]
    fn unknown_record_size_is_reported_not_fatal() {
        let found = read(&map_with(&[plain(STATIC_PROPS_ID, 11, &props_lump(80, 2))]));
        assert!(found.props.is_empty());
        assert_eq!(
            found.unsupported.unwrap(),
            "static prop lump version 11 with 80-byte records is not supported"
        );
    }

    #[test]
    fn uneven_records_are_reported_not_fatal() {
        let mut data = props_lump(64, 2);
        data.push(0);
        let found = read(&map_with(&[plain(STATIC_PROPS_ID, 6, &data)]));
        assert!(found.props.is_empty());
        assert_eq!(
            found.unsupported.unwrap(),
            "static prop lump version 6 with 129 bytes for 2 props is not supported"
        );
    }

    #[test]
    fn solid_values_without_a_shape_are_not_solid() {
        let mut data = props_lump(64, 1);
        let solid = data.len() - 64 + SOLID;
        for value in [0, 1, 3, 4, 5, 7, 255] {
            data[solid] = value;
            let found = read(&map_with(&[plain(STATIC_PROPS_ID, 6, &data)]));
            assert_eq!(found.props[0].solid, PropSolid::None, "value {value}");
        }
    }

    #[test]
    fn names_may_fill_their_field() {
        let mut data = props_lump(64, 1);
        data[4..4 + NAME_SIZE].fill(b'A');
        let found = read(&map_with(&[plain(STATIC_PROPS_ID, 6, &data)]));
        assert_eq!(found.props[0].model, "a".repeat(NAME_SIZE));
    }

    #[test]
    fn prop_type_out_of_range_is_bad_index() {
        // Only the last of them is wrong, but none is kept.
        let mut data = props_lump(64, 3);
        let model = data.len() - 64 + MODEL;
        data[model] = 1;
        let error = failure(&map_with(&[plain(STATIC_PROPS_ID, 6, &data)]), 6);
        assert!(matches!(error, BspError::BadIndex { lump: LUMP_GAME }));
    }

    #[test]
    fn no_game_lump_means_no_props() {
        let none = StaticProps::default();
        assert_eq!(none.version, 0);
        assert_eq!(read(&MapBuilder::new().build()), none);
        // A game lump without static props, and one without anything.
        assert_eq!(read(&map_with(&[plain(b"prpd", 4, &[1; 12])])), none);
        assert_eq!(read(&map_with(&[])), none);
    }

    #[test]
    fn empty_static_prop_lumps_are_fine() {
        for data in [&[][..], &[0; 12], &[0; 15]] {
            let found = read(&map_with(&[plain(STATIC_PROPS_ID, 6, data)]));
            assert_eq!((found.version, found.unsupported), (6, None));
            assert!(found.props.is_empty());
        }
    }

    #[test]
    fn static_props_need_not_come_first() {
        let data = props_lump(60, 3);
        for pack in [plain, packed] {
            let found = read(&map_with(&[
                pack(b"prpd", 4, &[1; 40]),
                pack(STATIC_PROPS_ID, 5, &data),
                pack(b"tlpd", 0, &[2; 40]),
            ]));
            assert_eq!(found.version, 5);
            assert_eq!(found.props, vec![barrel(); 3]);
        }
    }

    /// The directory gives the size before compression, so where a part ends
    /// follows from the next entry. That may be one that only marks the end,
    /// with an offset or with zeros, or there may be none.
    #[test]
    fn compressed_static_props_are_unpacked() {
        let part = || packed(STATIC_PROPS_ID, 6, &props_lump(64, 40));
        let end = || plain(&[0; 4], 0, &[]);
        let mut zeros = map_with(&[part(), end()]);
        let start = get_u32(&zeros, ENTRY);
        put_u32(&mut zeros, start + 4 + 16 + 8, 0);
        for file in [map_with(&[part()]), map_with(&[part(), end()]), zeros] {
            assert!(file.len() < 64 * 40);
            assert_eq!(read(&file).props, vec![barrel(); 40]);
        }
    }

    #[test]
    fn damaged_compressed_static_props_are_an_lzma_error() {
        // Not compressed at all, cut off by the next part, and damaged.
        let mut unpacked = plain(STATIC_PROPS_ID, 6, &props_lump(64, 1));
        unpacked.flags = 1;
        let mut cut = packed(STATIC_PROPS_ID, 6, &props_lump(64, 1));
        cut.stored.truncate(30);
        let mut damaged = packed(STATIC_PROPS_ID, 6, &props_lump(64, 1));
        damaged.stored[4] ^= 1;
        for part in [unpacked, cut, damaged] {
            let error = failure(&map_with(&[part, plain(b"prpd", 4, &[1; 900])]), 6);
            assert!(matches!(error, BspError::Lzma { lump: LUMP_GAME }));
        }
    }

    #[test]
    fn a_game_lump_compressed_as_a_whole_is_reported() {
        let lump = packed(b"    ", 0, &[0; 100]).stored;
        let found = read(&with_raw_game_lump(&lump));
        assert!(found.props.is_empty());
        assert!(found.unsupported.is_some());
    }

    #[test]
    fn parts_outside_the_file_are_truncated() {
        let good = map_with(&[plain(STATIC_PROPS_ID, 6, &props_lump(64, 1))]);
        let start = get_u32(&good, ENTRY);
        let (offset, length) = (start + 12, start + 16);
        for (at, value) in [
            (offset, good.len() + 1),
            (offset, 0x7fff_ffff),
            (offset, u32::MAX as usize),
            (length, get_u32(&good, length) + 1),
            (length, u32::MAX as usize),
        ] {
            for flags in [0, 1] {
                let mut bad = good.clone();
                bad[start + 8] = flags;
                put_u32(&mut bad, at, value);
                // The length of compressed parts is not that of what is stored.
                if flags == 1 && at == length {
                    continue;
                }
                let error = failure(&bad, 6);
                assert!(matches!(error, BspError::Truncated { lump: LUMP_GAME }));
            }
        }
    }

    #[test]
    fn more_parts_than_the_lump_has_are_truncated() {
        let mut file = map_with(&[plain(b"prpd", 4, &[1; 12])]);
        let start = get_u32(&file, ENTRY);
        for count in [2, u32::MAX as usize] {
            put_u32(&mut file, start, count);
            let error = failure(&file, 0);
            assert!(matches!(error, BspError::Truncated { lump: LUMP_GAME }));
        }
    }

    #[test]
    fn counts_past_the_lump_are_truncated_errors() {
        let good = props_lump(64, 2);
        let counts = [0, 4 + NAME_SIZE, 4 + NAME_SIZE + 4 + 3 * LEAF_SIZE];
        for at in counts {
            let mut bad = good.clone();
            put_u32(&mut bad, at, MAX_PROPS);
            assert!(matches!(
                parse(6, &bad),
                Err(BspError::Truncated { lump: LUMP_GAME })
            ));
            put_u32(&mut bad, at, MAX_PROPS + 1);
            assert!(matches!(
                parse(6, &bad),
                Err(BspError::TooMany { lump: LUMP_GAME })
            ));
        }

        let records = good.len() - 2 * 64;
        for n in 1..good.len() {
            let result = parse(6, &good[..n]);
            if n < records + 2 * MIN_RECORD_SIZE {
                assert!(
                    matches!(result, Err(BspError::Truncated { lump: LUMP_GAME })),
                    "length {n}"
                );
            }
        }
    }

    /// Refused for the size it claims, before it is unpacked.
    #[test]
    fn compressed_static_props_may_not_unpack_without_bound() {
        let mut part = packed(STATIC_PROPS_ID, 6, &props_lump(64, 1));
        part.stored[4..8].copy_from_slice(&(MAX_SIZE as u32 + 1).to_le_bytes());
        let error = failure(&map_with(&[part]), 6);
        assert!(matches!(error, BspError::TooMany { lump: LUMP_GAME }));
    }

    #[test]
    fn damaged_game_lumps_never_stop_the_map() {
        for compress in [false, true] {
            let good = sample().compress_lumps(compress).build();
            let start = get_u32(&good, ENTRY);
            let length = get_u32(&good, ENTRY + 4);
            for n in 0..length {
                let mut bad = good.clone();
                put_u32(&mut bad, ENTRY + 4, n);
                read(&bad);
                bad.truncate(start + n);
                read(&bad);
            }
            for i in start..start + length {
                for flip in [0x01, 0x80, 0xff] {
                    let mut bad = good.clone();
                    bad[i] ^= flip;
                    read(&bad);
                }
            }
        }
    }

    /// Only damage to the game lump itself is forgiven.
    #[test]
    fn a_game_lump_outside_the_file_stops_the_map() {
        let mut file = sample().build();
        let length = file.len();
        put_u32(&mut file, ENTRY + 4, length);
        assert!(matches!(
            Bsp::parse(&file),
            Err(BspError::Truncated { lump: LUMP_GAME })
        ));
    }

    #[test]
    fn maps_with_a_damaged_game_lump_generate_as_without_props() {
        /// The mesh but for the size of the map file, which is stored in it.
        fn mesh(bsp: &Bsp) -> NavMesh {
            let world = World::from_bsp(bsp, &SolidOptions::default());
            let out = generate(bsp, &world, &GenOptions::default(), &mut NoControl).unwrap();
            NavMesh {
                bsp_size: 0,
                ..out.mesh
            }
        }

        let plain = Bsp::parse(&flat_room().build()).unwrap();
        let mut damaged = flat_room()
            .static_prop(BARREL, Vec3::ZERO, Vec3::ZERO, 6)
            .build();
        let start = get_u32(&damaged, ENTRY);
        put_u32(&mut damaged, start, 1000);
        let damaged = Bsp::parse(&damaged).unwrap();

        assert!(damaged.static_props.unsupported.is_some());
        assert_eq!(damaged.entities, plain.entities);
        assert_eq!(damaged.brushes.len(), plain.brushes.len());
        let expected = mesh(&plain);
        assert!(!expected.areas.is_empty());
        assert_eq!(mesh(&damaged), expected);
    }

    #[test]
    fn lockdown_has_real_static_props() {
        let Some(bytes) = real_map() else { return };
        let sp = Bsp::parse(&bytes).unwrap().static_props;
        assert!(sp.unsupported.is_none());
        assert_eq!((sp.version, sp.props.len()), (5, 261));
        assert!(sp.props.iter().all(|p| p.model.starts_with("models/")
            && p.model.ends_with(".mdl")
            && p.origin.is_finite()
            && p.angles.is_finite()));
        let count = |solid| sp.props.iter().filter(|p| p.solid == solid).count();
        assert_eq!(count(PropSolid::Collision), 229);
        assert_eq!(count(PropSolid::None), 32);
        assert_eq!(count(PropSolid::BoundingBox), 0);
        let first = &sp.props[0];
        assert_eq!(
            first.model,
            "models/props_debris/concrete_spawnhole001a.mdl"
        );
        assert_eq!(first.origin, vec3(-2848.0, 4288.0, -1.392));
        assert_eq!(first.angles, vec3(0.0, 180.0, 0.0));
    }
}
