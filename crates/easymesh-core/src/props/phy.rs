//! The collision shape in a `.phy` file: convex pieces, grouped into solids.
//!
//! The SDK has the file's header (`phyfile.h`) and the two headers that a solid
//! starts with (declared again by its byte-swapping code). What follows them,
//! the physics engine's own ledges, triangles and points, is not in the SDK:
//! this is from the publicly documented layout.
//!
//! A map stores the shapes of its brush models as the same kind of solids, and
//! those of a real map are read correctly, including units and axes. No real
//! `.phy` file has been read yet, so for those this is unverified.
//!
//! After the solids comes text with masses and materials, which is not read.

use glam::Vec3;

use super::PropError;
use crate::bytes::{u16_at, u32_at, vec3_at};
use crate::content::MAX_CONTENT_FILE;

/// Size, id, number of solids and checksum.
const FILE_HEADER_SIZE: usize = 16;

/// How a solid starts. Before this header existed, solids started with what is
/// now the surface.
const SOLID_ID: &[u8; 4] = b"VPHY";
const MODEL_TYPE: usize = 6;
/// The model type of a solid made of ledges.
const CONVEX_PIECES: u16 = 0;
/// Where the surface starts, to which the other offsets in a solid relate.
const SOLID_HEADER_SIZE: usize = 28;

const LEDGE_TREE: usize = 32;
const SURFACE_HEADER_SIZE: usize = 48;

// A ledge is a convex piece: a header, then its triangles.
const LEDGE_FLAGS: usize = 8;
const LEDGE_TRIANGLES: usize = 12;
const LEDGE_HEADER_SIZE: usize = 16;
/// Set for a ledge that is a hull around others.
const HAS_CHILDREN: u32 = 0b11;

/// A number for the triangle, then its three edges.
const TRIANGLE_SIZE: usize = 16;
/// Three coordinates and padding.
const POINT_SIZE: usize = 16;

/// Collision is stored in metres. Multiplying by this, rather than dividing by
/// 0.0254, is one `f32` operation with the same result everywhere.
const UNITS_PER_METRE: f32 = 1.0 / 0.0254;

/// Models have a solid per bone, and the engine allows 128 bones.
const MAX_SOLIDS: usize = 4_096;
/// Everything solid in a whole map takes some thousands of pieces.
const MAX_PIECES: usize = 8_192;
/// The count is a signed 16-bit number.
const MAX_TRIANGLES: u16 = 32_767;
/// In a whole file. Pieces can share points, so that a small file could
/// otherwise expand into gigabytes. Takes 48 MB.
const MAX_POINTS: usize = 4_000_000;

/// A convex piece of a solid, in the model's space and in Source units.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConvexPiece {
    /// Finite, and at least four of them differ. In file order.
    pub points: Vec<Vec3>,
    /// The corners of the faces, as indices into `points`.
    ///
    /// In real data they are counterclockwise seen from outside. That is not
    /// checked, so code that must not go wrong on a damaged file has to work
    /// out for itself which way a face points.
    pub triangles: Vec<[u16; 3]>,
}

/// The collision shape of a model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Collision {
    /// The same as in the header of the model that this belongs to.
    pub checksum: i32,
    /// The pieces of each solid, in file order. Static props use solid 0; the
    /// others belong to the moving parts of ragdolls and the like.
    pub solids: Vec<Vec<ConvexPiece>>,
    /// How many pieces are left out of `solids` for having no faces, fewer than
    /// four different points, or coordinates that are not finite. Hulls around
    /// other pieces are left out too, but not counted.
    pub dropped_pieces: usize,
    /// How many solids after the first are of a kind that cannot be read. They
    /// have no pieces in `solids`.
    pub unsupported_solids: usize,
    /// How many solids are damaged or too large. They have the
    /// pieces from before that, which may be none. If the file ends within a
    /// solid after the first, that solid and any after it are missing from
    /// `solids` and count as one here.
    pub partly_read_solids: usize,
}

/// Reads a `.phy` file. Fails if there is no solid or if the first one, which is
/// all that static props need, cannot be read. What is wrong with later solids is
/// only counted.
///
/// Even the first solid may have pieces missing: see the counts in
/// [`Collision`].
pub fn read_collision(bytes: &[u8]) -> Result<Collision, PropError> {
    read_with_limit(bytes, MAX_POINTS)
}

fn read_with_limit(bytes: &[u8], max_points: usize) -> Result<Collision, PropError> {
    if bytes.len() as u64 > MAX_CONTENT_FILE {
        return Err(PropError::TooMany("bytes"));
    }
    let (header, mut rest) = bytes
        .split_at_checked(FILE_HEADER_SIZE)
        .ok_or(PropError::Truncated)?;
    let field = |at| u32_at(header, at).ok_or(PropError::Truncated);
    if field(0)? as usize != FILE_HEADER_SIZE {
        return Err(PropError::NotCollision);
    }
    let count = field(8)? as usize;
    if count > MAX_SOLIDS {
        return Err(PropError::TooMany("solids"));
    }
    if count == 0 {
        return Err(PropError::UnsupportedCollision("no solids"));
    }

    let mut found = Collision {
        checksum: field(12)? as i32,
        ..Collision::default()
    };
    let mut points_left = max_points;
    for index in 0..count {
        let Some((solid, after)) = split_solid(rest) else {
            if index == 0 {
                return Err(PropError::Truncated);
            }
            found.partly_read_solids += 1;
            break;
        };
        rest = after;

        let mut pieces = Vec::new();
        let result = surface_of(solid)
            .and_then(|surface| read_pieces(surface, &mut points_left, &mut pieces, &mut found));
        match result {
            Ok(()) => {}
            Err(error) if index == 0 => return Err(error),
            Err(PropError::UnsupportedCollision(_)) => found.unsupported_solids += 1,
            Err(_) => found.partly_read_solids += 1,
        }
        found.solids.push(pieces);
    }
    Ok(found)
}

/// Splits a solid, which has its size before it, from what follows it.
fn split_solid(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let size = u32_at(bytes, 0)? as usize;
    bytes[4..].split_at_checked(size)
}

/// What a solid has after its header, if it is made of convex pieces.
fn surface_of(solid: &[u8]) -> Result<&[u8], PropError> {
    if !solid.starts_with(SOLID_ID) {
        return Err(PropError::UnsupportedCollision("legacy solid"));
    }
    if u16_at(solid, MODEL_TYPE).ok_or(PropError::Truncated)? != CONVEX_PIECES {
        return Err(PropError::UnsupportedCollision("not a convex mesh"));
    }
    match solid.get(SOLID_HEADER_SIZE..) {
        Some(surface) if surface.len() >= SURFACE_HEADER_SIZE => Ok(surface),
        _ => Err(PropError::Truncated),
    }
}

/// Adds the pieces of a solid to `pieces`, and counts in `found` what is wrong
/// with them. If this fails, `pieces` has those from before the error.
///
/// Nothing says how many ledges there are. They are back to back, up to the
/// points of the first one or up to the ledge tree, whichever is earlier.
fn read_pieces(
    surface: &[u8],
    points_left: &mut usize,
    pieces: &mut Vec<ConvexPiece>,
    found: &mut Collision,
) -> Result<(), PropError> {
    let tree = u32_at(surface, LEDGE_TREE).ok_or(PropError::Truncated)? as usize;
    let mut end = if (SURFACE_HEADER_SIZE + 1..surface.len()).contains(&tree) {
        tree
    } else {
        surface.len()
    };

    let mut ledges = 0;
    let mut at = SURFACE_HEADER_SIZE;
    while at < end {
        if ledges == MAX_PIECES {
            return Err(PropError::TooMany("pieces"));
        }
        ledges += 1;
        let Some(ledge) = ledge_at(surface, at, end) else {
            found.partly_read_solids += 1;
            break;
        };
        at += LEDGE_HEADER_SIZE + ledge.triangles.len();
        end = end.min(ledge.points);
        // The gaps between the pieces inside such a hull are not solid, and all
        // of the pieces have ledges of their own.
        if ledge.is_hull {
            continue;
        }
        match read_piece(surface, &ledge, points_left)? {
            Some(piece) => pieces.push(piece),
            None => found.dropped_pieces += 1,
        }
    }
    Ok(())
}

struct Ledge<'a> {
    /// The bytes of its triangles.
    triangles: &'a [u8],
    /// Where its points start in the surface.
    points: usize,
    is_hull: bool,
}

/// The ledge at `at`, if it makes sense and stops at or before `end`.
fn ledge_at(surface: &[u8], at: usize, end: usize) -> Option<Ledge<'_>> {
    let (header, rest) = surface.get(at..end)?.split_at_checked(LEDGE_HEADER_SIZE)?;
    let count = u16_at(header, LEDGE_TRIANGLES)?;
    if count > MAX_TRIANGLES {
        return None;
    }
    let triangles = rest.get(..usize::from(count) * TRIANGLE_SIZE)?;
    // Relative to the ledge. A negative one ends up past the end of the solid.
    let to_points = u32_at(header, 0)? as usize;
    let points = at.checked_add(to_points)?;
    if to_points < LEDGE_HEADER_SIZE + triangles.len() || points >= surface.len() {
        return None;
    }
    Some(Ledge {
        triangles,
        points,
        is_hull: u32_at(header, LEDGE_FLAGS)? & HAS_CHILDREN != 0,
    })
}

/// The piece that a ledge describes, or `None` if it is degenerate.
fn read_piece(
    surface: &[u8],
    ledge: &Ledge,
    points_left: &mut usize,
) -> Result<Option<ConvexPiece>, PropError> {
    // The low half of an edge is the number of the point that it starts at.
    let corners = ledge
        .triangles
        .chunks_exact(TRIANGLE_SIZE)
        .map(|t| [4, 8, 12].map(|edge| u16::from_le_bytes([t[edge], t[edge + 1]])));
    let mut used: Vec<u16> = corners.clone().flatten().collect();
    used.sort_unstable();
    used.dedup();

    *points_left = points_left
        .checked_sub(used.len())
        .ok_or(PropError::TooMany("points"))?;
    let points = used
        .iter()
        .map(|&number| {
            let start = ledge.points + usize::from(number) * POINT_SIZE;
            let stored = surface
                .get(start..start + POINT_SIZE)
                .and_then(|point| vec3_at(point, 0))
                .ok_or(PropError::Truncated)?;
            // The physics engine has Y pointing down and Z forward.
            Ok(Vec3::new(stored.x, stored.z, -stored.y) * UNITS_PER_METRE)
        })
        .collect::<Result<Vec<_>, PropError>>()?;
    if !points.iter().all(|point| point.is_finite()) || !has_four_places(&points) {
        return Ok(None);
    }

    let own_number = |number: u16| used.partition_point(|&other| other < number) as u16;
    let triangles = corners.map(|triangle| triangle.map(own_number)).collect();
    Ok(Some(ConvexPiece { points, triangles }))
}

/// Whether at least four of `points` differ.
fn has_four_places(points: &[Vec3]) -> bool {
    let mut places = Vec::with_capacity(4);
    for point in points {
        if !places.contains(point) {
            places.push(*point);
            if places.len() == 4 {
                return true;
            }
        }
    }
    false
}

/// Writes a `.phy` file of `solids`, whose pieces are in Source units. Pieces
/// are written as given, even if they are no valid pieces. As in real files, the
/// pieces of a solid share one array of points, without duplicates. There is no
/// ledge tree after it, and no text after the solids.
///
/// # Panics
///
/// If a solid has more than 65,536 different points.
#[cfg(any(test, feature = "test-support"))]
pub fn write_phy(checksum: i32, solids: &[Vec<ConvexPiece>]) -> Vec<u8> {
    fn ints(bytes: &mut Vec<u8>, values: &[i32]) {
        for value in values {
            bytes.extend(value.to_le_bytes());
        }
    }

    let mut file = Vec::new();
    ints(&mut file, &[16, 0, solids.len() as i32, checksum]);
    for pieces in solids {
        let ledges_size: usize = pieces.iter().map(|p| 16 + p.triangles.len() * 16).sum();
        let points_at = 48 + ledges_size;

        let mut numbers = std::collections::HashMap::new();
        let mut points = Vec::new();
        let mut ledges = Vec::new();
        for (i, piece) in pieces.iter().enumerate() {
            let shared: Vec<u16> = piece
                .points
                .iter()
                .map(|p| {
                    let next = numbers.len();
                    *numbers
                        .entry(p.to_array().map(f32::to_bits))
                        .or_insert_with(|| {
                            for metres in [p.x * 0.0254, -p.z * 0.0254, p.y * 0.0254] {
                                points.extend(metres.to_le_bytes());
                            }
                            points.extend([0; 4]);
                            u16::try_from(next).expect("too many points in a solid")
                        })
                })
                .collect();

            let count = piece.triangles.len() as i32;
            let to_points = points_at - 48 - ledges.len();
            let in_16_bytes = 1 + count + piece.points.len() as i32;
            // Compact, and without children.
            ints(
                &mut ledges,
                &[to_points as i32, i as i32, in_16_bytes << 8 | 0b0100, count],
            );
            for (number, triangle) in piece.triangles.iter().enumerate() {
                ints(&mut ledges, &[number as i32 & 0xfff]);
                for &corner in triangle {
                    ledges.extend(shared[usize::from(corner)].to_le_bytes());
                    ledges.extend([0; 2]); // The opposite edge.
                }
            }
        }

        let surface_size = (points_at + points.len()) as i32;
        ints(&mut file, &[28 + surface_size]);
        file.extend(b"VPHY");
        file.extend(256_i16.to_le_bytes()); // Version.
        file.extend(0_i16.to_le_bytes()); // Model type.
        ints(&mut file, &[surface_size]);
        for area in [1.0_f32; 3] {
            file.extend(area.to_le_bytes());
        }
        ints(&mut file, &[0]); // Axis map size.

        // Mass centre, inertia and radius.
        for value in [0.0_f32, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0] {
            file.extend(value.to_le_bytes());
        }
        // The tree would start at the end of the points.
        ints(&mut file, &[surface_size << 8, surface_size, 0, 0]);
        file.extend(b"IVPS");
        file.extend(ledges);
        file.extend(points);
    }
    file
}

#[cfg(test)]
pub(super) mod tests {
    use std::time::{Duration, Instant};

    use glam::vec3;

    use super::*;
    use crate::testmaps::real_map;
    use crate::Bsp;

    /// Where the parts of the first solid are in a file from [`write_phy`].
    const SOLID: usize = 20;
    const SURFACE: usize = SOLID + 28;
    const FIRST_LEDGE: usize = SURFACE + 48;

    pub fn box_piece(min: Vec3, max: Vec3) -> ConvexPiece {
        let corner = |i: u16| {
            let axis = |bit: u16, a: f32, b: f32| if i & bit == 0 { a } else { b };
            vec3(
                axis(1, min.x, max.x),
                axis(2, min.y, max.y),
                axis(4, min.z, max.z),
            )
        };
        ConvexPiece {
            points: (0..8).map(corner).collect(),
            triangles: vec![
                [0, 2, 1],
                [1, 2, 3],
                [4, 5, 6],
                [5, 7, 6],
                [0, 1, 4],
                [1, 5, 4],
                [2, 6, 3],
                [3, 6, 7],
                [0, 4, 2],
                [2, 4, 6],
                [1, 3, 5],
                [3, 7, 5],
            ],
        }
    }

    fn cube(at: f32) -> ConvexPiece {
        box_piece(Vec3::splat(at), Vec3::splat(at + 8.0))
    }

    pub fn tetrahedron(points: [Vec3; 4]) -> ConvexPiece {
        ConvexPiece {
            points: points.to_vec(),
            triangles: vec![[0, 1, 2], [0, 3, 1], [1, 3, 2], [2, 3, 0]],
        }
    }

    fn no_faces() -> ConvexPiece {
        ConvexPiece {
            points: vec![Vec3::Z],
            triangles: vec![],
        }
    }

    fn bounds<'a>(pieces: impl IntoIterator<Item = &'a ConvexPiece>) -> (Vec3, Vec3) {
        let points = pieces.into_iter().flat_map(|piece| &piece.points);
        points.fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(*p), hi.max(*p))
        })
    }

    /// The same faces in the same order, however the points are numbered.
    fn assert_same_piece(found: &ConvexPiece, expected: &ConvexPiece) {
        assert_eq!(found.points.len(), expected.points.len());
        assert_eq!(found.triangles.len(), expected.triangles.len());
        for (a, b) in found.triangles.iter().zip(&expected.triangles) {
            for (&a, &b) in a.iter().zip(b) {
                let a = found.points[usize::from(a)];
                let b = expected.points[usize::from(b)];
                assert!(a.abs_diff_eq(b, 1e-3), "{a} is not {b}");
            }
        }
    }

    fn assert_solid(found: &[ConvexPiece], expected: &[ConvexPiece]) {
        assert_eq!(found.len(), expected.len());
        for (found, expected) in found.iter().zip(expected) {
            assert_same_piece(found, expected);
        }
    }

    fn put(file: &mut [u8], at: usize, value: i32) {
        file[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn get(file: &[u8], at: usize) -> i32 {
        u32_at(file, at).unwrap() as i32
    }

    /// Where the second solid starts, at its size.
    fn second_solid(file: &[u8]) -> usize {
        SOLID + get(file, 16) as usize
    }

    #[test]
    fn a_box_piece_reads_back_in_source_units() {
        let (min, max) = (vec3(-16.0, -16.0, 0.0), vec3(16.0, 16.0, 72.0));
        let piece = box_piece(min, max);
        let found = read_collision(&write_phy(-77, &[vec![piece.clone()]])).unwrap();
        assert_eq!((found.checksum, found.solids.len()), (-77, 1));
        assert_solid(&found.solids[0], &[piece]);
        let found = &found.solids[0][0];
        assert_eq!((found.points.len(), found.triangles.len()), (8, 12));
        let (lo, hi) = bounds([found]);
        assert!(lo.abs_diff_eq(min, 1e-3) && hi.abs_diff_eq(max, 1e-3));
    }

    /// Against bytes made by hand, not by the writer.
    #[test]
    fn axes_are_converted() {
        let far = vec3(100.0, 20.0, 3.0);
        let piece = tetrahedron([Vec3::ZERO, Vec3::X, Vec3::Y, far]);
        let mut file = write_phy(0, &[vec![piece]]);
        let last = file.len() - POINT_SIZE;
        for (i, metres) in [2.54_f32, -0.0762, 0.508].into_iter().enumerate() {
            let stored = f32::from_le_bytes(file[last + i * 4..][..4].try_into().unwrap());
            assert!((stored - metres).abs() < 1e-6);
            file[last + i * 4..][..4].copy_from_slice(&metres.to_le_bytes());
        }
        let found = read_collision(&file).unwrap();
        let points = &found.solids[0][0].points;
        assert!(points.iter().any(|p| p.abs_diff_eq(far, 1e-3)));
    }

    #[test]
    fn several_pieces_and_solids_read_back() {
        let solids = [
            vec![cube(0.0), cube(100.0), cube(-50.0)],
            vec![],
            vec![tetrahedron([Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z])],
        ];
        let found = read_collision(&write_phy(5, &solids)).unwrap();
        assert_eq!(found.solids.len(), 3);
        for (found, expected) in found.solids.iter().zip(&solids) {
            assert_solid(found, expected);
        }
        assert_eq!(found.dropped_pieces, 0);
        assert_eq!(found.unsupported_solids, 0);
        assert_eq!(found.partly_read_solids, 0);
    }

    #[test]
    fn pieces_that_share_points_get_their_own() {
        // The two have a face in common.
        let low = box_piece(Vec3::ZERO, Vec3::splat(8.0));
        let high = box_piece(vec3(0.0, 0.0, 8.0), vec3(8.0, 8.0, 20.0));
        let file = write_phy(0, &[vec![low.clone(), high.clone()]]);
        assert_eq!(file.len(), FIRST_LEDGE + 2 * (16 + 12 * 16) + 12 * 16);
        let found = read_collision(&file).unwrap();
        assert_solid(&found.solids[0], &[low, high]);
        // Four of the second one's are the last four of the first one's.
        let points: Vec<_> = found.solids[0].iter().map(|p| &p.points).collect();
        assert_eq!(points[0][4..], points[1][..4]);
    }

    #[test]
    fn reading_is_deterministic() {
        let file = write_phy(5, &[vec![cube(3.3), cube(1.7)], vec![cube(9.1)]]);
        assert_eq!(read_collision(&file), read_collision(&file));
    }

    #[test]
    fn other_files_are_refused() {
        let good = write_phy(0, &[vec![cube(0.0)]]);
        for size in [0, 15, 17, -16] {
            let mut bad = good.clone();
            put(&mut bad, 0, size);
            assert_eq!(read_collision(&bad), Err(PropError::NotCollision));
        }
        assert_eq!(
            read_collision(&write_phy(0, &[])),
            Err(PropError::UnsupportedCollision("no solids"))
        );
    }

    #[test]
    fn legacy_and_non_convex_solids_are_unsupported() {
        let good = write_phy(0, &[vec![cube(0.0)]]);
        let mut legacy = good.clone();
        legacy[SOLID] = b'v';
        assert_eq!(
            read_collision(&legacy),
            Err(PropError::UnsupportedCollision("legacy solid"))
        );
        let mut other = good;
        other[SOLID + 6] = 1;
        assert_eq!(
            read_collision(&other),
            Err(PropError::UnsupportedCollision("not a convex mesh"))
        );
    }

    #[test]
    fn later_unsupported_solids_do_not_fail_the_file() {
        let (first, last) = (vec![cube(0.0)], vec![cube(40.0)]);
        let good = write_phy(0, &[first.clone(), vec![cube(20.0)], last.clone()]);
        let second = second_solid(&good) + 4;
        // Its id, and its model type.
        for (at, value) in [(second, b'v'), (second + 6, 1)] {
            let mut file = good.clone();
            file[at] = value;
            let found = read_collision(&file).unwrap();
            assert_eq!(found.solids.len(), 3);
            assert_solid(&found.solids[0], &first);
            assert!(found.solids[1].is_empty());
            assert_solid(&found.solids[2], &last);
            assert_eq!(found.unsupported_solids, 1);
        }
    }

    #[test]
    fn text_after_the_solids_is_ignored() {
        let good = write_phy(0, &[vec![cube(0.0)], vec![cube(20.0)]]);
        let expected = read_collision(&good);
        assert!(expected.is_ok());
        for text in [
            &b"solid {\n\"index\" \"0\"\n\"mass\" \"20.0\"\n}\n\0"[..],
            b"}}{\"",
            &[0xff; 99],
            &write_phy(0, &[vec![cube(1.0)]]),
        ] {
            assert_eq!(read_collision(&[&good, text].concat()), expected);
        }
    }

    #[test]
    fn degenerate_pieces_are_dropped_not_fatal() {
        let three = ConvexPiece {
            points: vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            triangles: vec![[0, 1, 2], [2, 1, 0]],
        };
        let spread = |last| tetrahedron([Vec3::ZERO, Vec3::X, Vec3::Y, last]);
        // Finite in the file, but not once converted.
        let huge = spread(vec3(f32::MAX, 0.0, 0.0));
        let mut file = write_phy(
            0,
            &[vec![
                cube(0.0),
                three,
                spread(vec3(0.0, f32::NAN, 0.0)),
                no_faces(),
                spread(vec3(0.0, 0.0, f32::INFINITY)),
                huge,
                cube(20.0),
            ]],
        );
        for at in (FIRST_LEDGE..file.len()).step_by(4) {
            if file[at..at + 4] == (f32::MAX * 0.0254).to_le_bytes() {
                file[at..at + 4].copy_from_slice(&f32::MAX.to_le_bytes());
            }
        }
        let found = read_collision(&file).unwrap();
        assert_solid(&found.solids[0], &[cube(0.0), cube(20.0)]);
        assert_eq!((found.dropped_pieces, found.partly_read_solids), (5, 0));
    }

    #[test]
    fn pieces_without_faces_do_not_hide_others() {
        let (a, b) = (cube(0.0), cube(20.0));
        for pieces in [
            [no_faces(), a.clone(), b.clone()],
            [a.clone(), no_faces(), b.clone()],
            [a.clone(), b.clone(), no_faces()],
        ] {
            let found = read_collision(&write_phy(0, &[pieces.to_vec()])).unwrap();
            assert_solid(&found.solids[0], &[a.clone(), b.clone()]);
            assert_eq!((found.dropped_pieces, found.partly_read_solids), (1, 0));
        }
        let found = read_collision(&write_phy(0, &[vec![no_faces()]])).unwrap();
        assert!(found.solids[0].is_empty());
        assert_eq!((found.dropped_pieces, found.partly_read_solids), (1, 0));
    }

    /// Different numbers do not make points different.
    #[test]
    fn points_in_the_same_place_count_once() {
        let mut file = write_phy(
            0,
            &[vec![tetrahedron([Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z])]],
        );
        let points = file.len() - 4 * POINT_SIZE;
        file.copy_within(points..points + POINT_SIZE, points + 3 * POINT_SIZE);
        let found = read_collision(&file).unwrap();
        assert_eq!((found.solids[0].len(), found.dropped_pieces), (0, 1));
    }

    /// Such a ledge would fill the gaps between the pieces it is around.
    #[test]
    fn hulls_around_other_pieces_are_left_out() {
        let pieces = [cube(0.0), cube(40.0)];
        let hull = box_piece(Vec3::ZERO, Vec3::splat(48.0));
        let mut file = write_phy(0, &[vec![pieces[0].clone(), pieces[1].clone(), hull]]);
        file[FIRST_LEDGE + 2 * (16 + 12 * 16) + 8] |= 1;
        let found = read_collision(&file).unwrap();
        assert_solid(&found.solids[0], &pieces);
        assert_eq!((found.dropped_pieces, found.partly_read_solids), (0, 0));
    }

    #[test]
    fn point_index_outside_the_solid_is_truncated() {
        // Another solid follows, so the points would still be in the file.
        let mut file = write_phy(0, &[vec![cube(0.0)], vec![cube(20.0); 9]]);
        let edge = FIRST_LEDGE + 16 + 4;
        file[edge] = 7;
        assert!(read_collision(&file).is_ok());
        file[edge] = 8;
        assert_eq!(read_collision(&file), Err(PropError::Truncated));
        file[edge..edge + 2].fill(0xff);
        assert_eq!(read_collision(&file), Err(PropError::Truncated));
    }

    #[test]
    fn a_damaged_ledge_ends_its_solid() {
        let solids = [vec![cube(0.0), cube(20.0), cube(40.0)], vec![cube(60.0)]];
        let good = write_phy(0, &solids);
        let ledge_size = 16 + 12 * 16;
        let ledge = FIRST_LEDGE + ledge_size as usize;
        let solid_size = get(&good, 16) - 28;
        // Points before the end of its triangles, before itself and past the
        // end of the solid; triangles past the end of the ledges; fewer than no
        // triangles.
        for (at, value) in [
            (0, ledge_size - 1),
            (0, 0),
            (0, -1),
            (0, i32::MIN),
            (0, solid_size),
            (0, i32::MAX),
            (12, 26),
            (12, 32_767),
            (12, 0xffff),
        ] {
            let mut file = good.clone();
            put(&mut file, ledge + at, value);
            let found = read_collision(&file).unwrap();
            assert_solid(&found.solids[0], &solids[0][..1]);
            assert_solid(&found.solids[1], &solids[1]);
            assert_eq!((found.dropped_pieces, found.partly_read_solids), (0, 1));
        }
    }

    #[test]
    fn ledges_end_where_the_ledge_tree_starts() {
        let mut file = write_phy(0, &[vec![cube(0.0), cube(20.0)]]);
        let tree = SURFACE + 32;
        put(&mut file, tree, 48 + 16 + 12 * 16);
        let found = read_collision(&file).unwrap();
        // The first ledge is followed by the tree.
        assert_solid(&found.solids[0], &[cube(0.0)]);
        assert_eq!(found.partly_read_solids, 0);
        // An offset that cannot be right is not used.
        for offset in [i32::MIN, -1, 0, 48, i32::MAX] {
            put(&mut file, tree, offset);
            assert_eq!(read_collision(&file).unwrap().solids[0].len(), 2);
        }
    }

    #[test]
    fn a_first_solid_outside_the_file_is_truncated() {
        let good = write_phy(0, &[vec![cube(0.0)]]);
        for size in [get(&good, 16) + 1, i32::MAX, i32::MIN, -1] {
            let mut bad = good.clone();
            put(&mut bad, 16, size);
            assert_eq!(read_collision(&bad), Err(PropError::Truncated));
        }
    }

    #[test]
    fn a_later_solid_outside_the_file_keeps_those_before_it() {
        let solids = [vec![cube(0.0)], vec![cube(20.0)], vec![cube(40.0)]];
        let good = write_phy(0, &solids);
        let second = second_solid(&good);
        for size in [good.len() as i32, i32::MAX, i32::MIN, -1] {
            let mut bad = good.clone();
            put(&mut bad, second, size);
            let found = read_collision(&bad).unwrap();
            assert_eq!(found.solids.len(), 1);
            assert_solid(&found.solids[0], &solids[0]);
            assert_eq!(found.partly_read_solids, 1);
        }
        // More solids than there are.
        let mut bad = good;
        put(&mut bad, 8, 4_096);
        let found = read_collision(&bad).unwrap();
        assert_eq!((found.solids.len(), found.partly_read_solids), (3, 1));
    }

    #[test]
    fn defects_in_a_later_solid_do_not_fail_the_file() {
        let sliver = ConvexPiece {
            points: vec![Vec3::ZERO],
            triangles: vec![[0; 3]],
        };
        let (first, last) = (vec![cube(0.0)], vec![cube(40.0)]);

        // A point index outside the solid, in the second of its pieces.
        let mut bad_index = write_phy(
            0,
            &[first.clone(), vec![cube(20.0), cube(30.0)], last.clone()],
        );
        let ledge = second_solid(&bad_index) + 4 + 28 + 48 + 16 + 12 * 16;
        bad_index[ledge + 16 + 4..][..2].fill(0xff);
        let too_many = write_phy(0, &[first.clone(), vec![sliver; 8_193], last.clone()]);
        // One that ends within its header.
        let mut short = write_phy(0, std::slice::from_ref(&first));
        put(&mut short, 8, 3);
        short.extend(6_i32.to_le_bytes());
        short.extend(b"VPHY\0\0");
        short.extend(&write_phy(0, std::slice::from_ref(&last))[16..]);

        // What comes before the defect is kept.
        for (file, kept) in [
            (bad_index, vec![cube(20.0)]),
            (too_many, vec![]),
            (short, vec![]),
        ] {
            let found = read_collision(&file).unwrap();
            assert_eq!(found.solids.len(), 3);
            assert_solid(&found.solids[0], &first);
            assert_solid(&found.solids[1], &kept);
            assert_solid(&found.solids[2], &last);
            assert_eq!((found.partly_read_solids, found.unsupported_solids), (1, 0));
        }
    }

    #[test]
    fn every_truncation_and_byte_flip_of_a_collision_file_is_handled() {
        let good = write_phy(5, &[vec![cube(0.0), cube(20.0)], vec![cube(4.0)]]);
        let first = read_collision(&good).unwrap().solids.swap_remove(0);
        let second = second_solid(&good);
        for n in 0..good.len() {
            let result = read_collision(&good[..n]);
            if n < second {
                assert_eq!(result, Err(PropError::Truncated), "length {n}");
            } else {
                let found = result.unwrap();
                assert_eq!(found.solids, std::slice::from_ref(&first), "length {n}");
                assert_eq!(found.partly_read_solids, 1, "length {n}");
            }
        }
        for i in 0..good.len() {
            for flip in [0x01, 0x80, 0xff] {
                let mut bad = good.clone();
                bad[i] ^= flip;
                let result = read_collision(&bad);
                if i >= second {
                    assert_eq!(result.as_ref().unwrap().solids[0], first, "byte {i}");
                }
                let Ok(found) = result else { continue };
                for piece in found.solids.iter().flatten() {
                    assert!(piece.points.iter().all(|p| p.is_finite()));
                    let corners = piece.triangles.as_flattened();
                    assert!(corners.iter().all(|&c| usize::from(c) < piece.points.len()));
                }
                let triangles: usize = found
                    .solids
                    .iter()
                    .flatten()
                    .map(|p| p.triangles.len())
                    .sum();
                assert!(triangles * TRIANGLE_SIZE < bad.len());
            }
        }
    }

    #[test]
    fn too_many_solids_or_bytes_are_refused() {
        let mut file = write_phy(0, &[vec![cube(0.0)]]);
        for count in [4_097, i32::MAX, -1] {
            put(&mut file, 8, count);
            assert_eq!(read_collision(&file), Err(PropError::TooMany("solids")));
        }
        let huge = vec![0; MAX_CONTENT_FILE as usize + 1];
        assert_eq!(read_collision(&huge), Err(PropError::TooMany("bytes")));
    }

    #[test]
    fn too_many_pieces_is_refused_quickly() {
        let start = Instant::now();
        // The smallest pieces, which are dropped but count all the same.
        let sliver = ConvexPiece {
            points: vec![Vec3::ZERO],
            triangles: vec![[0; 3]],
        };
        let found = read_collision(&write_phy(0, &[vec![sliver.clone(); 8_192]])).unwrap();
        assert_eq!(found.dropped_pieces, 8_192);
        assert_eq!(
            read_collision(&write_phy(0, &[vec![sliver; 8_193]])),
            Err(PropError::TooMany("pieces"))
        );
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    /// Although all pieces have the same eight, which are stored once.
    #[test]
    fn points_are_limited_over_all_solids() {
        let file = write_phy(0, &[vec![cube(0.0); 3], vec![cube(0.0); 2]]);
        assert!(read_with_limit(&file, 40).is_ok());
        assert_eq!(
            read_with_limit(&file, 23),
            Err(PropError::TooMany("points"))
        );
        // Past the first solid, only what is too much is left out.
        let found = read_with_limit(&file, 39).unwrap();
        assert_eq!((found.solids[0].len(), found.solids[1].len()), (3, 1));
        assert_eq!(found.partly_read_solids, 1);
    }

    /// Checks that `piece` is closed and convex, with its faces counterclockwise
    /// from outside. Returns how many faces are too small to have a direction.
    fn check_shape(piece: &ConvexPiece) -> usize {
        /// Twice the area, in square units.
        const SLIVER: f64 = 0.1;
        /// In units. Coordinates of some thousands are exact to about 0.0005.
        const TOLERANCE: f64 = 0.01;

        let mut edges = std::collections::HashSet::new();
        for &[a, b, c] in &piece.triangles {
            for edge in [(a, b), (b, c), (c, a)] {
                assert!(edges.insert(edge), "two faces have the edge {edge:?}");
            }
        }
        assert!(edges.iter().all(|&(a, b)| edges.contains(&(b, a))));

        let points: Vec<_> = piece.points.iter().map(|p| p.as_dvec3()).collect();
        let mut slivers = 0;
        let mut volume = 0.0;
        for triangle in &piece.triangles {
            let [a, b, c] = triangle.map(|corner| points[usize::from(corner)]);
            let (to_b, to_c) = (b - a, c - a);
            let normal = to_b.cross(to_c);
            volume += (a - points[0]).dot(normal) / 6.0;
            if normal.length() < SLIVER {
                slivers += 1;
                continue;
            }
            let normal = normal.normalize();
            for p in &points {
                let outside = (*p - a).dot(normal);
                assert!(outside < TOLERANCE, "{p} is {outside} outside");
            }
        }
        assert!(volume > 0.0);
        slivers
    }

    /// The collision shape of every brush model of the real map, with the number
    /// of the model, or `None` if the map is not there.
    pub fn real_collisions() -> Option<Vec<(usize, Collision)>> {
        const LUMP_PHYSICS: usize = 29;
        let map = real_map()?;
        let mut rest = &map[get(&map, 8 + LUMP_PHYSICS * 16) as usize..];
        let mut all = Vec::new();
        loop {
            // The model, size of the solids, size of the text, number of solids.
            let [model, size, text, count] = [0, 4, 8, 12].map(|at| get(rest, at));
            if size <= 0 {
                return Some(all);
            }
            let end = 16 + (size + text) as usize;
            let mut file = [16, 0, count, 0].map(i32::to_le_bytes).concat();
            file.extend(&rest[16..end]);
            rest = &rest[end..];

            let found = read_collision(&file).unwrap();
            assert_eq!(found.solids.len(), count as usize);
            all.push((model as usize, found));
        }
    }

    /// The solids that a real map has for its brush models were written by the
    /// same function of the physics engine as those of `.phy` files.
    #[test]
    fn solids_of_a_real_map_match_its_brush_models() {
        let Some(collisions) = real_collisions() else {
            return;
        };
        let models = Bsp::parse(&real_map().unwrap()).unwrap().models;
        let (mut faces, mut slivers) = (0, 0);
        for (model, found) in &collisions {
            assert_eq!((found.dropped_pieces, found.partly_read_solids), (0, 0));
            // The world's displacements are not made of convex pieces.
            assert_eq!(found.unsupported_solids, if *model == 0 { 3 } else { 0 });

            for piece in found.solids.iter().flatten() {
                faces += piece.triangles.len();
                slivers += check_shape(piece);
            }

            // Brush models are made half a unit smaller, but not the world.
            let expected = &models[*model];
            let slack = if *model == 0 { 0.01 } else { 1.5 };
            let (lo, hi) = bounds(found.solids.iter().flatten());
            assert!(lo.abs_diff_eq(expected.mins, slack), "model {model}: {lo}");
            assert!(hi.abs_diff_eq(expected.maxs, slack), "model {model}: {hi}");
            // Those with several pieces also have a hull around all of them.
            let pieces = found.solids[0].len();
            assert_eq!(
                pieces,
                match model {
                    0 => 2_066,
                    1 => 5,
                    11 | 31 => 2,
                    17 | 33 => 15,
                    18 => 4,
                    _ => 1,
                },
                "model {model}"
            );
        }
        assert!(collisions.len() > 30);
        assert!(slivers * 100 < faces, "{slivers} of {faces} faces");
    }
}
