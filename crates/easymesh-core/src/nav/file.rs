//! Version 16 `.nav` reader and writer. All values are little-endian.

use std::io::{self, Write};

use glam::Vec3;

use super::{
    Dir, HidingSpot, NavArea, NavAttr, NavError, NavLadder, NavMesh, SpotEncounter, SpotOrder,
    NAV_MAGIC, NAV_SUBVERSION, NAV_VERSION,
};

/// Hiding spot lists are counted with one byte; longer lists are cut off.
pub(super) const MAX_SPOTS: usize = u8::MAX as usize;

pub fn write_nav(mesh: &NavMesh, out: &mut impl Write) -> io::Result<()> {
    put_u32(out, NAV_MAGIC)?;
    put_u32(out, NAV_VERSION)?;
    put_u32(out, NAV_SUBVERSION)?;
    put_u32(out, mesh.bsp_size)?;
    put_u8(out, mesh.analyzed.into())?;

    put_u16(out, short(mesh.places.len())?)?;
    for place in &mesh.places {
        // The stored length counts the trailing NUL.
        put_u16(out, short(place.len() + 1)?)?;
        out.write_all(place.as_bytes())?;
        put_u8(out, 0)?;
    }
    put_u8(out, mesh.areas.iter().any(|area| area.place == 0).into())?;

    put_count(out, mesh.areas.len())?;
    for area in &mesh.areas {
        write_area(out, area)?;
    }
    put_count(out, mesh.ladders.len())?;
    for ladder in &mesh.ladders {
        write_ladder(out, ladder)?;
    }
    Ok(())
}

fn write_area(out: &mut impl Write, area: &NavArea) -> io::Result<()> {
    put_u32(out, area.id)?;
    put_u32(out, area.attributes.bits())?;
    put_vec3(out, area.nw)?;
    put_vec3(out, area.se)?;
    put_f32(out, area.ne_z)?;
    put_f32(out, area.sw_z)?;
    for targets in &area.connections {
        put_ids(out, targets)?;
    }

    let spots = &area.hiding_spots[..area.hiding_spots.len().min(MAX_SPOTS)];
    put_u8(out, spots.len() as u8)?;
    for spot in spots {
        put_u32(out, spot.id)?;
        put_vec3(out, spot.pos)?;
        put_u8(out, spot.flags)?;
    }

    put_count(out, area.encounters.len())?;
    for encounter in &area.encounters {
        put_u32(out, encounter.from_area)?;
        put_u8(out, encounter.from_dir)?;
        put_u32(out, encounter.to_area)?;
        put_u8(out, encounter.to_dir)?;
        let spots = &encounter.spots[..encounter.spots.len().min(MAX_SPOTS)];
        put_u8(out, spots.len() as u8)?;
        for order in spots {
            put_u32(out, order.spot_id)?;
            put_u8(out, order.t)?;
        }
    }

    put_u16(out, area.place)?;
    put_ids(out, &area.ladders_up)?;
    put_ids(out, &area.ladders_down)?;
    for time in area.earliest_occupy {
        put_f32(out, time)?;
    }
    for light in area.light {
        put_f32(out, light)?;
    }
    put_count(out, area.visible.len())?;
    for &(id, attributes) in &area.visible {
        put_u32(out, id)?;
        put_u8(out, attributes)?;
    }
    put_u32(out, area.inherit_visibility_from)
}

fn write_ladder(out: &mut impl Write, ladder: &NavLadder) -> io::Result<()> {
    put_u32(out, ladder.id)?;
    put_f32(out, ladder.width)?;
    put_vec3(out, ladder.top)?;
    put_vec3(out, ladder.bottom)?;
    put_f32(out, ladder.length)?;
    put_u32(out, ladder.dir as u32)?;
    put_u32(out, ladder.top_forward)?;
    put_u32(out, ladder.top_left)?;
    put_u32(out, ladder.top_right)?;
    put_u32(out, ladder.top_behind)?;
    put_u32(out, ladder.bottom_area)
}

fn put_u8(out: &mut impl Write, value: u8) -> io::Result<()> {
    out.write_all(&[value])
}

fn put_u16(out: &mut impl Write, value: u16) -> io::Result<()> {
    out.write_all(&value.to_le_bytes())
}

fn put_u32(out: &mut impl Write, value: u32) -> io::Result<()> {
    out.write_all(&value.to_le_bytes())
}

fn put_f32(out: &mut impl Write, value: f32) -> io::Result<()> {
    out.write_all(&value.to_le_bytes())
}

fn put_vec3(out: &mut impl Write, value: Vec3) -> io::Result<()> {
    put_f32(out, value.x)?;
    put_f32(out, value.y)?;
    put_f32(out, value.z)
}

fn put_count(out: &mut impl Write, count: usize) -> io::Result<()> {
    put_u32(out, u32::try_from(count).map_err(|_| too_long())?)
}

fn put_ids(out: &mut impl Write, ids: &[u32]) -> io::Result<()> {
    put_count(out, ids.len())?;
    ids.iter().try_for_each(|&id| put_u32(out, id))
}

fn short(length: usize) -> io::Result<u16> {
    u16::try_from(length).map_err(|_| too_long())
}

fn too_long() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "too long for the nav format")
}

/// Reads a nav file as written by [`write_nav`]. References between areas and
/// ladders are not checked; see [`NavMesh::validate`].
pub fn read_nav(bytes: &[u8]) -> Result<NavMesh, NavError> {
    let mut input = Reader(bytes);
    if input.u32()? != NAV_MAGIC {
        return Err(NavError::BadMagic);
    }
    let version = input.u32()?;
    if version != NAV_VERSION || input.u32()? != NAV_SUBVERSION {
        return Err(NavError::UnsupportedVersion(version));
    }
    let bsp_size = input.u32()?;
    let analyzed = input.u8()? != 0;

    let place_count = input.u16()?.into();
    let places = input.list(place_count, |input| {
        let length = input.u16()?.into();
        let name = input.take(length)?;
        let name = name.strip_suffix(&[0]).unwrap_or(name);
        Ok(String::from_utf8_lossy(name).into_owned())
    })?;
    // "Has unnamed areas" is derived from the areas when writing.
    input.u8()?;

    let areas = input.counted(read_area)?;
    let ladders = input.counted(read_ladder)?;
    Ok(NavMesh {
        bsp_size,
        analyzed,
        places,
        areas,
        ladders,
    })
}

// Struct fields are evaluated in the order written, which is the file order.
fn read_area(input: &mut Reader) -> Result<NavArea, NavError> {
    Ok(NavArea {
        id: input.u32()?,
        attributes: NavAttr::from_bits_retain(input.u32()?),
        nw: input.vec3()?,
        se: input.vec3()?,
        ne_z: input.f32()?,
        sw_z: input.f32()?,
        connections: [input.ids()?, input.ids()?, input.ids()?, input.ids()?],
        hiding_spots: {
            let count = input.u8()?.into();
            input.list(count, |input| {
                Ok(HidingSpot {
                    id: input.u32()?,
                    pos: input.vec3()?,
                    flags: input.u8()?,
                })
            })?
        },
        encounters: input.counted(read_encounter)?,
        place: input.u16()?,
        ladders_up: input.ids()?,
        ladders_down: input.ids()?,
        earliest_occupy: [input.f32()?, input.f32()?],
        light: [input.f32()?, input.f32()?, input.f32()?, input.f32()?],
        visible: input.counted(|input| Ok((input.u32()?, input.u8()?)))?,
        inherit_visibility_from: input.u32()?,
    })
}

fn read_encounter(input: &mut Reader) -> Result<SpotEncounter, NavError> {
    Ok(SpotEncounter {
        from_area: input.u32()?,
        from_dir: input.u8()?,
        to_area: input.u32()?,
        to_dir: input.u8()?,
        spots: {
            let count = input.u8()?.into();
            input.list(count, |input| {
                Ok(SpotOrder {
                    spot_id: input.u32()?,
                    t: input.u8()?,
                })
            })?
        },
    })
}

fn read_ladder(input: &mut Reader) -> Result<NavLadder, NavError> {
    Ok(NavLadder {
        id: input.u32()?,
        width: input.f32()?,
        top: input.vec3()?,
        bottom: input.vec3()?,
        length: input.f32()?,
        dir: {
            let value = input.u32()?;
            *Dir::ALL
                .get(value as usize)
                .ok_or(NavError::BadLadderDir(value))?
        },
        top_forward: input.u32()?,
        top_left: input.u32()?,
        top_right: input.u32()?,
        top_behind: input.u32()?,
        bottom_area: input.u32()?,
    })
}

/// The unread remainder of a file.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], NavError> {
        let (head, tail) = self.0.split_at_checked(length).ok_or(NavError::Truncated)?;
        self.0 = tail;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], NavError> {
        let (head, tail) = self.0.split_first_chunk().ok_or(NavError::Truncated)?;
        self.0 = tail;
        Ok(*head)
    }

    fn u8(&mut self) -> Result<u8, NavError> {
        self.array().map(u8::from_le_bytes)
    }

    fn u16(&mut self) -> Result<u16, NavError> {
        self.array().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Result<u32, NavError> {
        self.array().map(u32::from_le_bytes)
    }

    fn f32(&mut self) -> Result<f32, NavError> {
        self.array().map(f32::from_le_bytes)
    }

    fn vec3(&mut self) -> Result<Vec3, NavError> {
        Ok(Vec3::new(self.f32()?, self.f32()?, self.f32()?))
    }

    /// Reads `count` items. The count is untrusted, so nothing is reserved up
    /// front: a false count runs out of input first.
    fn list<T>(
        &mut self,
        count: u32,
        mut item: impl FnMut(&mut Self) -> Result<T, NavError>,
    ) -> Result<Vec<T>, NavError> {
        let mut items = Vec::new();
        for _ in 0..count {
            items.push(item(self)?);
        }
        Ok(items)
    }

    /// Reads a 32-bit count followed by that many items.
    fn counted<T>(
        &mut self,
        item: impl FnMut(&mut Self) -> Result<T, NavError>,
    ) -> Result<Vec<T>, NavError> {
        let count = self.u32()?;
        self.list(count, item)
    }

    fn ids(&mut self) -> Result<Vec<u32>, NavError> {
        self.counted(Self::u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nav::*;
    use glam::{vec3, Vec3};

    fn empty() -> NavMesh {
        NavMesh {
            bsp_size: 0x1234,
            analyzed: false,
            places: vec![],
            areas: vec![],
            ladders: vec![],
        }
    }

    fn bytes(mesh: &NavMesh) -> Vec<u8> {
        let mut out = Vec::new();
        write_nav(mesh, &mut out).unwrap();
        out
    }

    fn square(id: u32) -> NavArea {
        NavArea::new(id, Vec3::ZERO, vec3(25., 25., 0.), 0., 0.)
    }

    fn ladder(id: u32) -> NavLadder {
        NavLadder {
            id,
            width: 32.,
            top: vec3(1., 2., 128.),
            bottom: vec3(1., 2., 0.),
            length: 128.,
            dir: Dir::West,
            top_forward: 1,
            top_left: 0,
            top_right: 0,
            top_behind: 2,
            bottom_area: 2,
        }
    }

    /// Every field holds a value that differs from its default.
    fn full() -> NavMesh {
        let mut a = NavArea::new(1, vec3(-10., -20., 3.), vec3(40., 30., 4.), 5., 6.);
        a.attributes = NavAttr::CROUCH | NavAttr::CLIFF;
        a.connections[Dir::East as usize].push(2);
        a.hiding_spots.push(HidingSpot {
            id: 7,
            pos: vec3(1.5, 2.5, 3.5),
            flags: 9,
        });
        a.encounters.push(SpotEncounter {
            from_area: 2,
            from_dir: 1,
            to_area: 2,
            to_dir: 3,
            spots: vec![SpotOrder { spot_id: 7, t: 128 }],
        });
        a.place = 1;
        a.ladders_up.push(3);
        a.earliest_occupy = [11., 12.];
        a.light = [0.1, 0.2, 0.3, 0.4];
        a.visible.push((2, 2));
        a.inherit_visibility_from = 2;

        let mut b = square(2);
        b.connections[Dir::West as usize].push(1);
        b.ladders_down.push(3);

        NavMesh {
            bsp_size: 99,
            analyzed: true,
            places: vec!["BombsiteA".to_string()],
            areas: vec![a, b],
            ladders: vec![ladder(3)],
        }
    }

    #[test]
    fn empty_mesh_bytes_are_exact() {
        assert_eq!(
            bytes(&empty()),
            [
                0xCE, 0xFA, 0xED, 0xFE, 16, 0, 0, 0, 0, 0, 0, 0, 0x34, 0x12, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0
            ]
        );
    }

    #[test]
    fn one_bare_area_is_103_bytes() {
        let mut mesh = empty();
        mesh.areas.push(NavArea::new(
            1,
            vec3(0., 0., 0.),
            vec3(50., 50., 0.),
            0.,
            0.,
        ));
        let out = bytes(&mesh);
        assert_eq!(out.len(), 28 + 103);
        assert_eq!(out[19], 1); // has unnamed areas
        assert_eq!(&out[20..24], &1u32.to_le_bytes()); // area count
        assert_eq!(&out[24..28], &1u32.to_le_bytes()); // area id
    }

    #[test]
    fn one_ladder_is_60_bytes() {
        let mut mesh = empty();
        mesh.ladders.push(ladder(3));
        assert_eq!(bytes(&mesh).len(), 28 + 60);
    }

    /// The bytes are worked out by hand from what the engine saves, field by
    /// field, and every field has a value of its own.
    #[test]
    fn a_full_area_and_ladder_have_the_engines_bytes() {
        let mut area = NavArea::new(0x0102_0304, vec3(1., 2., 3.), vec3(4., 5., 6.), 7., 8.);
        area.attributes = NavAttr::CROUCH | NavAttr::CLIFF;
        area.connections = [vec![0x11], vec![0x12, 0x13], vec![0x14], vec![0x15]];
        area.hiding_spots = vec![HidingSpot {
            id: 0x21,
            pos: vec3(9., 10., 11.),
            flags: 0x22,
        }];
        area.encounters = vec![SpotEncounter {
            from_area: 0x23,
            from_dir: 1,
            to_area: 0x24,
            to_dir: 3,
            spots: vec![SpotOrder {
                spot_id: 0x25,
                t: 0x26,
            }],
        }];
        area.place = 2;
        area.ladders_up = vec![0x31];
        area.ladders_down = vec![0x32, 0x33];
        area.earliest_occupy = [12., 13.];
        area.light = [14., 15., 16., 17.];
        area.visible = vec![(0x41, 0x42)];
        area.inherit_visibility_from = 0x43;
        let ladder = NavLadder {
            id: 0x51,
            width: 18.,
            top: vec3(19., 20., 21.),
            bottom: vec3(22., 23., 24.),
            length: 25.,
            dir: Dir::West,
            top_forward: 0x61,
            top_left: 0x62,
            top_right: 0x63,
            top_behind: 0x64,
            bottom_area: 0x65,
        };
        let mesh = NavMesh {
            bsp_size: 0x0A0B_0C0D,
            analyzed: true,
            places: vec!["A".to_owned(), "Bc".to_owned()],
            areas: vec![area],
            ladders: vec![ladder],
        };

        #[rustfmt::skip]
        let expected: &[&[u8]] = &[
            // Magic, version, sub-version, size of the map, analyzed.
            &[0xCE, 0xFA, 0xED, 0xFE], &[16, 0, 0, 0], &[0, 0, 0, 0],
            &[0x0D, 0x0C, 0x0B, 0x0A], &[1],
            // Two places, each with its length. No area is without one.
            &[2, 0], &[2, 0], b"A\0", &[3, 0], b"Bc\0", &[0],
            // One area: id, flags, two corners, the heights of the others.
            &[1, 0, 0, 0],
            &[4, 3, 2, 1], &[0x01, 0x80, 0, 0],
            &[0, 0, 0x80, 0x3F], &[0, 0, 0x00, 0x40], &[0, 0, 0x40, 0x40],
            &[0, 0, 0x80, 0x40], &[0, 0, 0xA0, 0x40], &[0, 0, 0xC0, 0x40],
            &[0, 0, 0xE0, 0x40], &[0, 0, 0x00, 0x41],
            // Links to the north, east, south and west.
            &[1, 0, 0, 0], &[0x11, 0, 0, 0],
            &[2, 0, 0, 0], &[0x12, 0, 0, 0], &[0x13, 0, 0, 0],
            &[1, 0, 0, 0], &[0x14, 0, 0, 0],
            &[1, 0, 0, 0], &[0x15, 0, 0, 0],
            // Hiding spots, with a short count: id, position, flags.
            &[1], &[0x21, 0, 0, 0],
            &[0, 0, 0x10, 0x41], &[0, 0, 0x20, 0x41], &[0, 0, 0x30, 0x41], &[0x22],
            // Encounters: from and to, then spots, with a short count.
            &[1, 0, 0, 0], &[0x23, 0, 0, 0], &[1], &[0x24, 0, 0, 0], &[3],
            &[1], &[0x25, 0, 0, 0], &[0x26],
            // Place, ladders up, ladders down.
            &[2, 0],
            &[1, 0, 0, 0], &[0x31, 0, 0, 0],
            &[2, 0, 0, 0], &[0x32, 0, 0, 0], &[0x33, 0, 0, 0],
            // Occupy times of two teams, light at four corners.
            &[0, 0, 0x40, 0x41], &[0, 0, 0x50, 0x41],
            &[0, 0, 0x60, 0x41], &[0, 0, 0x70, 0x41],
            &[0, 0, 0x80, 0x41], &[0, 0, 0x88, 0x41],
            // Visible areas with their flags, and whose list is inherited.
            &[1, 0, 0, 0], &[0x41, 0, 0, 0], &[0x42], &[0x43, 0, 0, 0],
            // One ladder: id, width, top, bottom, length, direction.
            &[1, 0, 0, 0],
            &[0x51, 0, 0, 0], &[0, 0, 0x90, 0x41],
            &[0, 0, 0x98, 0x41], &[0, 0, 0xA0, 0x41], &[0, 0, 0xA8, 0x41],
            &[0, 0, 0xB0, 0x41], &[0, 0, 0xB8, 0x41], &[0, 0, 0xC0, 0x41],
            &[0, 0, 0xC8, 0x41], &[3, 0, 0, 0],
            // Areas at the top ahead, left, right and behind, then the bottom.
            &[0x61, 0, 0, 0], &[0x62, 0, 0, 0], &[0x63, 0, 0, 0],
            &[0x64, 0, 0, 0], &[0x65, 0, 0, 0],
        ];
        assert_eq!(bytes(&mesh), expected.concat());
        assert_eq!(read_nav(&expected.concat()), Ok(mesh));
    }

    #[test]
    fn round_trip_preserves_everything() {
        let mesh = full();
        mesh.validate().unwrap();
        assert_eq!(read_nav(&bytes(&mesh)).unwrap(), mesh);
    }

    #[test]
    fn unknown_attribute_bits_survive() {
        let mut mesh = empty();
        let mut area = square(1);
        area.attributes = NavAttr::from_bits_retain(0x8000_0001);
        mesh.areas.push(area);
        assert_eq!(read_nav(&bytes(&mesh)).unwrap(), mesh);
    }

    #[test]
    fn lists_longer_than_255_are_truncated_like_the_engine() {
        let mut mesh = empty();
        let mut area = square(1);
        let spot = HidingSpot {
            id: 1,
            pos: Vec3::ZERO,
            flags: 0,
        };
        area.hiding_spots = vec![spot; 300];
        area.encounters.push(SpotEncounter {
            from_area: 1,
            from_dir: 0,
            to_area: 1,
            to_dir: 2,
            spots: vec![SpotOrder { spot_id: 1, t: 0 }; 300],
        });
        mesh.areas.push(area);
        let read = read_nav(&bytes(&mesh)).unwrap();
        assert_eq!(read.areas[0].hiding_spots.len(), 255);
        assert_eq!(read.areas[0].encounters[0].spots.len(), 255);
    }

    #[test]
    fn read_rejects_bad_magic_and_truncation() {
        let good = bytes(&full());
        let mut bad = good.clone();
        bad[0] ^= 0xFF;
        assert_eq!(read_nav(&bad), Err(NavError::BadMagic));
        for len in 0..good.len() {
            assert_eq!(
                read_nav(&good[..len]),
                Err(NavError::Truncated),
                "length {len}"
            );
        }
    }

    #[test]
    fn read_rejects_other_versions() {
        let mut old = bytes(&empty());
        old[4] = 15;
        assert_eq!(read_nav(&old), Err(NavError::UnsupportedVersion(15)));
        let mut derived = bytes(&empty());
        derived[8] = 1;
        assert_eq!(read_nav(&derived), Err(NavError::UnsupportedVersion(16)));
    }

    #[test]
    fn read_rejects_bad_ladder_direction() {
        let mut mesh = empty();
        mesh.ladders.push(ladder(3));
        let mut out = bytes(&mesh);
        // 28 header and count bytes, then 36 bytes of ladder before the direction.
        out[28 + 36] = 4;
        assert_eq!(read_nav(&out), Err(NavError::BadLadderDir(4)));
    }

    #[test]
    fn read_survives_huge_counts() {
        let mut out = bytes(&empty());
        out[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(read_nav(&out), Err(NavError::Truncated));
    }

    #[test]
    fn validate_rejects_dangling_connection() {
        let mut a = square(1);
        a.connections[Dir::East as usize].push(99);
        let mesh = NavMesh {
            areas: vec![a],
            ..empty()
        };
        assert!(matches!(
            mesh.validate(),
            Err(NavError::DanglingArea { from: 1, to: 99 })
        ));
    }

    #[test]
    fn validate_rejects_every_other_dangling_area_reference() {
        let dangling = |from| Err(NavError::DanglingArea { from, to: 99 });
        let breaks: [fn(&mut NavArea); 4] = [
            |a| a.inherit_visibility_from = 99,
            |a| a.visible.push((99, 0)),
            |a| a.encounters[0].from_area = 99,
            |a| a.encounters[0].to_area = 99,
        ];
        for (i, break_it) in breaks.into_iter().enumerate() {
            let mut mesh = full();
            break_it(&mut mesh.areas[0]);
            assert_eq!(mesh.validate(), dangling(1), "case {i}");
        }
        let breaks: [fn(&mut NavLadder); 5] = [
            |l| l.top_forward = 99,
            |l| l.top_left = 99,
            |l| l.top_right = 99,
            |l| l.top_behind = 99,
            |l| l.bottom_area = 99,
        ];
        for (i, break_it) in breaks.into_iter().enumerate() {
            let mut mesh = full();
            break_it(&mut mesh.ladders[0]);
            assert_eq!(mesh.validate(), dangling(3), "case {i}");
        }
    }

    #[test]
    fn validate_rejects_encounters_from_or_to_nowhere() {
        let breaks: [fn(&mut SpotEncounter); 2] = [|e| e.from_area = 0, |e| e.to_area = 0];
        for (i, break_it) in breaks.into_iter().enumerate() {
            let mut mesh = full();
            break_it(&mut mesh.areas[0].encounters[0]);
            let expected = Err(NavError::DanglingArea { from: 1, to: 0 });
            assert_eq!(mesh.validate(), expected, "case {i}");
        }
    }

    #[test]
    fn validate_rejects_an_area_that_inherits_from_itself() {
        let mut mesh = full();
        mesh.areas[0].inherit_visibility_from = 1;
        assert_eq!(mesh.validate(), Err(NavError::InheritsFromItself(1)));
    }

    fn spot(id: u32) -> HidingSpot {
        HidingSpot {
            id,
            pos: vec3(0., 0., 0.),
            flags: 1,
        }
    }

    #[test]
    fn validate_rejects_zero_and_repeated_hiding_spot_ids() {
        let mut mesh = full();
        mesh.areas[1].hiding_spots = vec![spot(0)];
        assert_eq!(mesh.validate(), Err(NavError::ZeroSpotId(2)));
        // Area 1 has a spot 7 too.
        mesh.areas[1].hiding_spots = vec![spot(8), spot(7)];
        assert_eq!(mesh.validate(), Err(NavError::DuplicateSpotId(7)));
        mesh.areas[1].hiding_spots = vec![spot(8), spot(9)];
        assert_eq!(mesh.validate(), Ok(()));
    }

    #[test]
    fn validate_rejects_more_hiding_spots_than_fit() {
        let mut mesh = full();
        mesh.areas[1].hiding_spots = (100..355).map(spot).collect();
        assert_eq!(mesh.validate(), Ok(()));
        mesh.areas[1].hiding_spots.push(spot(355));
        assert_eq!(mesh.validate(), Err(NavError::TooManyHidingSpots(2)));
    }

    #[test]
    fn validate_rejects_more_encounter_spots_than_fit() {
        let mut mesh = full();
        let order = SpotOrder { spot_id: 7, t: 0 };
        mesh.areas[0].encounters[0].spots = vec![order.clone(); 255];
        assert_eq!(mesh.validate(), Ok(()));
        mesh.areas[0].encounters[0].spots.push(order);
        assert_eq!(mesh.validate(), Err(NavError::TooManyEncounterSpots(1)));
    }

    #[test]
    fn validate_rejects_dangling_encounter_spot() {
        let mut mesh = full();
        mesh.areas[0].encounters[0].spots[0].spot_id = 99;
        let expected = Err(NavError::DanglingSpot { area: 1, spot: 99 });
        assert_eq!(mesh.validate(), expected);
        // A spot may be in a later area.
        mesh.areas[1].hiding_spots = vec![spot(99)];
        assert_eq!(mesh.validate(), Ok(()));
    }

    #[test]
    fn validate_rejects_dangling_ladder() {
        for up in [true, false] {
            let mut a = square(1);
            if up {
                a.ladders_up.push(5);
            } else {
                a.ladders_down.push(5);
            }
            let mesh = NavMesh {
                areas: vec![a],
                ..empty()
            };
            assert_eq!(
                mesh.validate(),
                Err(NavError::DanglingLadder { area: 1, ladder: 5 })
            );
        }
    }

    #[test]
    fn validate_rejects_duplicate_and_zero_ids() {
        let mut mesh = NavMesh {
            areas: vec![square(1), square(1)],
            ..empty()
        };
        assert_eq!(mesh.validate(), Err(NavError::DuplicateAreaId(1)));
        mesh.areas = vec![square(0)];
        assert_eq!(mesh.validate(), Err(NavError::ZeroId));
        mesh.areas = vec![];
        let unconnected = |id| NavLadder {
            top_forward: 0,
            top_behind: 0,
            bottom_area: 0,
            ..ladder(id)
        };
        mesh.ladders = vec![unconnected(0)];
        assert_eq!(mesh.validate(), Err(NavError::ZeroId));
        mesh.ladders = vec![unconnected(1), unconnected(2), unconnected(1)];
        assert_eq!(mesh.validate(), Err(NavError::DuplicateLadderId(1)));
        mesh.ladders.pop();
        assert_eq!(mesh.validate(), Ok(()));
    }

    #[test]
    fn validate_rejects_numbers_that_make_no_sense() {
        let of_area = |change: fn(&mut NavArea, f32), value| {
            let mut mesh = full();
            change(&mut mesh.areas[0], value);
            mesh.validate()
        };
        let of_ladder = |change: fn(&mut NavLadder, f32), value| {
            let mut mesh = full();
            change(&mut mesh.ladders[0], value);
            mesh.validate()
        };
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let changes: [fn(&mut NavArea, f32); 8] = [
                |a, v| a.nw.x = v,
                |a, v| a.nw.y = v,
                |a, v| a.nw.z = v,
                |a, v| a.se.x = v,
                |a, v| a.se.y = v,
                |a, v| a.se.z = v,
                |a, v| a.ne_z = v,
                |a, v| a.sw_z = v,
            ];
            for (i, change) in changes.into_iter().enumerate() {
                let found = of_area(change, value);
                assert_eq!(found, Err(NavError::NonFiniteArea(1)), "{i} {value}");
            }
            let changes: [fn(&mut NavLadder, f32); 8] = [
                |l, v| l.top.x = v,
                |l, v| l.top.y = v,
                |l, v| l.top.z = v,
                |l, v| l.bottom.x = v,
                |l, v| l.bottom.y = v,
                |l, v| l.bottom.z = v,
                |l, v| l.width = v,
                |l, v| l.length = v,
            ];
            for (i, change) in changes.into_iter().enumerate() {
                let found = of_ladder(change, value);
                assert_eq!(found, Err(NavError::NonFiniteLadder(3)), "{i} {value}");
            }
        }
        // The area is from (-10, -20) to (40, 30).
        for (corner, valid) in [(-9.9, true), (-10.0, false), (-11.0, false)] {
            let expected = if valid {
                Ok(())
            } else {
                Err(NavError::EmptyArea(1))
            };
            assert_eq!(of_area(|a, v| a.se.x = v, corner), expected);
            assert_eq!(of_area(|a, v| a.se.y = v - 10.0, corner), expected);
        }
    }

    #[test]
    fn directions_turn_like_a_compass() {
        use Dir::*;
        assert_eq!(Dir::ALL, [North, East, South, West]);
        assert_eq!(Dir::ALL.map(Dir::opposite), [South, West, North, East]);
        assert_eq!(Dir::ALL.map(Dir::left), [West, North, East, South]);
        assert_eq!(Dir::ALL.map(Dir::right), [East, South, West, North]);
    }
}
