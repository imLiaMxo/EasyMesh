//! Writes small `.bsp` files so tests can run against purpose-built maps.

use glam::Vec3;

use super::lumps::*;
use crate::collision::CONTENTS_SOLID;

const VERSION: u32 = 20;

struct Brush {
    /// Outward normal and distance of each side.
    planes: Vec<(Vec3, f32)>,
    contents: u32,
    surface_flags: u32,
}

impl Brush {
    fn cuboid(mins: Vec3, maxs: Vec3, contents: u32, surface_flags: u32) -> Self {
        Brush {
            planes: vec![
                (Vec3::X, maxs.x),
                (Vec3::NEG_X, -mins.x),
                (Vec3::Y, maxs.y),
                (Vec3::NEG_Y, -mins.y),
                (Vec3::Z, maxs.z),
                (Vec3::NEG_Z, -mins.z),
            ],
            contents,
            surface_flags,
        }
    }

    /// Where three sides meet, leaving out points that another side cuts off.
    fn corners(&self) -> Vec<Vec3> {
        let mut corners = Vec::new();
        for (i, &(n1, d1)) in self.planes.iter().enumerate() {
            for (j, &(n2, d2)) in self.planes.iter().enumerate().skip(i + 1) {
                for &(n3, d3) in &self.planes[j + 1..] {
                    let det = n1.dot(n2.cross(n3));
                    if det.abs() < 1e-6 {
                        continue;
                    }
                    let point = (n2.cross(n3) * d1 + n3.cross(n1) * d2 + n1.cross(n2) * d3) / det;
                    if self.planes.iter().all(|(n, d)| n.dot(point) <= d + 0.01) {
                        corners.push(point);
                    }
                }
            }
        }
        corners
    }
}

struct Displacement {
    corners: [Vec3; 4],
    power: u32,
    heights: Vec<f32>,
}

struct StaticProp {
    model: String,
    origin: Vec3,
    angles: Vec3,
    solid: u8,
}

#[derive(Default)]
pub struct MapBuilder {
    /// Entities after `worldspawn`, in call order.
    entities: Vec<Vec<(String, String)>>,
    /// The brushes of model 0, the world.
    world: Vec<Brush>,
    /// The brushes of models 1 and up.
    models: Vec<Vec<Brush>>,
    displacements: Vec<Displacement>,
    /// Name and contents of each packed file.
    packed: Vec<(String, Vec<u8>)>,
    static_props: Vec<StaticProp>,
    /// The boxes that are not outside. Empty if the map is not sealed.
    inside: Vec<(Vec3, Vec3)>,
    compress: bool,
}

impl MapBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn solid_box(self, mins: Vec3, maxs: Vec3) -> Self {
        self.box_with(mins, maxs, CONTENTS_SOLID, 0)
    }

    pub fn box_with(mut self, mins: Vec3, maxs: Vec3, contents: u32, surface_flags: u32) -> Self {
        self.world
            .push(Brush::cuboid(mins, maxs, contents, surface_flags));
        self
    }

    /// A convex brush from the outward normal and distance of each side.
    pub fn brush(mut self, planes: &[(Vec3, f32)], contents: u32) -> Self {
        self.world.push(Brush {
            planes: planes.to_vec(),
            contents,
            surface_flags: 0,
        });
        self
    }

    pub fn entity(mut self, pairs: &[(&str, &str)]) -> Self {
        self.entities.push(owned(pairs));
        self
    }

    /// An entity with its own brush model, made of `(mins, maxs, contents)` boxes.
    pub fn brush_entity(mut self, pairs: &[(&str, &str)], boxes: &[(Vec3, Vec3, u32)]) -> Self {
        self.models.push(
            boxes
                .iter()
                .map(|&(mins, maxs, contents)| Brush::cuboid(mins, maxs, contents, 0))
                .collect(),
        );
        let mut pairs = owned(pairs);
        pairs.push(("model".to_owned(), format!("*{}", self.models.len())));
        self.entities.push(pairs);
        self
    }

    /// A solid displacement over the quad `corners`, whose first corner is the
    /// start position.
    ///
    /// `heights` holds `(2^power + 1)^2` upward offsets, one row after the
    /// other. Rows advance from corner 0 to corner 1. Within a row, vertices
    /// run from the edge between corners 0 and 1 to the edge between corners
    /// 3 and 2, so `heights[1]` is next to corner 0 on the way to corner 3.
    pub fn displacement(mut self, corners: [Vec3; 4], power: u32, heights: &[f32]) -> Self {
        let per_side = (1 << power) + 1;
        assert_eq!(heights.len(), per_side * per_side, "one height per vertex");
        self.displacements.push(Displacement {
            corners,
            power,
            heights: heights.to_vec(),
        });
        self
    }

    /// A file in the map's own archive, stored without compression.
    pub fn packed_file(mut self, path: &str, bytes: &[u8]) -> Self {
        self.packed.push((path.to_owned(), bytes.to_vec()));
        self
    }

    /// A static prop. `angles` are pitch, yaw and roll in degrees. `solid` is
    /// the value to store: 0 for not solid, 2 for its bounding box, 6 for its
    /// collision model.
    ///
    /// # Panics
    ///
    /// If `model` is longer than 127 bytes.
    pub fn static_prop(mut self, model: &str, origin: Vec3, angles: Vec3, solid: u8) -> Self {
        assert!(model.len() < 128, "model name too long");
        self.static_props.push(StaticProp {
            model: model.to_owned(),
            origin,
            angles,
            solid,
        });
        self
    }

    /// Makes everything outside a box one solid leaf, as in a map without leaks,
    /// and the box an empty one. Called again, it adds another such box, which must
    /// not overlap the others and is an area of its own: they count from 1. Maps
    /// without any have no nodes at all.
    pub fn sealed(mut self, mins: Vec3, maxs: Vec3) -> Self {
        self.inside.push((mins, maxs));
        self
    }

    /// Compresses every lump but the packed files, as the engine's tools do. Of
    /// the game lump they compress the parts instead of the whole.
    pub fn compress_lumps(mut self, yes: bool) -> Self {
        self.compress = yes;
        self
    }

    pub fn build(self) -> Vec<u8> {
        let mut lumps = vec![Vec::new(); HEADER_LUMPS];
        lumps[LUMP_ENTITIES] = self.entity_lump();
        let mut texinfo = TexinfoTable::default();
        self.write_models(&mut lumps, &mut texinfo);
        self.write_displacements(&mut lumps, &mut texinfo);
        lumps[LUMP_TEXINFO] = texinfo.lump();
        lumps[LUMP_GAME] = self.static_prop_lump();
        lumps[LUMP_PAKFILE] = zip_archive(&self.packed);
        write_file(&lumps, self.compress)
    }

    /// Every model gets one leaf that lists all of its brushes, so the map
    /// needs no nodes unless it is sealed.
    fn write_models(&self, lumps: &mut [Vec<u8>], texinfo: &mut TexinfoTable) {
        let ground: Vec<Vec3> = self.displacements.iter().flat_map(|d| d.corners).collect();
        let world = (&self.world, ground);
        let others = self.models.iter().map(|brushes| (brushes, Vec::new()));

        let mut plane_count = 0_u16;
        let mut side_count = 0;
        let mut brush_count = 0_u16;
        for (leaf, (brushes, mut points)) in std::iter::once(world).chain(others).enumerate() {
            let first_brush = brush_count;
            let mut leaf_contents = 0;
            for brush in brushes {
                let sides = brush.planes.len() as i32;
                put(&mut lumps[LUMP_BRUSHES], &[side_count, sides]);
                put(&mut lumps[LUMP_BRUSHES], &[brush.contents]);
                for &(normal, dist) in &brush.planes {
                    // Planes are stored in pairs that face opposite ways.
                    for (normal, dist) in [(normal, dist), (-normal, -dist)] {
                        put(&mut lumps[LUMP_PLANES], &normal.to_array());
                        put(&mut lumps[LUMP_PLANES], &[dist]);
                        // The axis type, which readers work out themselves.
                        put(&mut lumps[LUMP_PLANES], &[0_u32]);
                    }
                    // Plane, texinfo, no displacement, not a bevel.
                    let side = [plane_count, texinfo.index(brush.surface_flags), 0, 0];
                    put(&mut lumps[LUMP_BRUSHSIDES], &side);
                    plane_count += 2;
                }
                put(&mut lumps[LUMP_LEAFBRUSHES], &[brush_count]);
                side_count += sides;
                brush_count += 1;
                leaf_contents |= brush.contents;
                points.extend(brush.corners());
            }

            let mut record = [0; LEAF_SIZE];
            set(&mut record, 0, leaf_contents);
            set(&mut record, 24, first_brush);
            set(&mut record, 26, brush_count - first_brush);
            lumps[LUMP_LEAFS].extend(record);

            let first = points.first().copied().unwrap_or_default();
            let mins = points.iter().fold(first, |a, &b| a.min(b));
            let maxs = points.iter().fold(first, |a, &b| a.max(b));
            for corner in [mins, maxs, Vec3::ZERO] {
                put(&mut lumps[LUMP_MODELS], &corner.to_array());
            }
            // The leaf as head node, then no faces.
            put(&mut lumps[LUMP_MODELS], &[-(leaf as i32 + 1), 0, 0]);
        }
        if !self.inside.is_empty() {
            self.write_nodes(plane_count, lumps);
        }
    }

    /// Divides the world with a node for each side of the boxes. `first_plane` is
    /// the number of planes so far.
    fn write_nodes(&self, first_plane: u16, lumps: &mut [Vec<u8>]) {
        const CONTENTS_AT: usize = 0;
        const AREA_AT: usize = 6;
        const HEAD_NODE_AT: usize = 36;

        // The world's leaf, number 0, is the first box. The outside and the other
        // boxes come after the leaves of the models.
        set(&mut lumps[LUMP_LEAFS], CONTENTS_AT, 0_u32);
        set(&mut lumps[LUMP_LEAFS], AREA_AT, 1_u16);
        let mut outside = [0; LEAF_SIZE];
        set(&mut outside, CONTENTS_AT, CONTENTS_SOLID);
        lumps[LUMP_LEAFS].extend(outside);
        for area in 2..=self.inside.len() as u16 {
            let mut leaf = [0; LEAF_SIZE];
            set(&mut leaf, AREA_AT, area);
            lumps[LUMP_LEAFS].extend(leaf);
        }
        for &(mins, maxs) in &self.inside {
            for side in &Brush::cuboid(mins, maxs, 0, 0).planes {
                put(&mut lumps[LUMP_PLANES], &side.0.to_array());
                put(&mut lumps[LUMP_PLANES], &[side.1]);
                put(&mut lumps[LUMP_PLANES], &[0_u32]);
            }
        }
        self.write_nodes_of(0, first_plane.into(), &mut lumps[LUMP_NODES]);
        set(&mut lumps[LUMP_MODELS], HEAD_NODE_AT, 0_i32);
    }

    /// Adds the nodes that tell box `number` and those after it from the outside.
    /// Returns the child that stands for them. Nodes cannot be shared, so each side
    /// of a box has a copy of all that comes after it.
    fn write_nodes_of(&self, number: usize, first_plane: i32, nodes: &mut Vec<u8>) -> i32 {
        const SIDES: i32 = 6;

        let outside = -(self.models.len() as i32 + 2);
        if number == self.inside.len() {
            return outside;
        }
        let inside = match number {
            0 => -1,
            _ => outside - number as i32,
        };
        let first = nodes.len() / NODE_SIZE;
        nodes.resize(nodes.len() + SIDES as usize * NODE_SIZE, 0);
        for i in 0..SIDES {
            let beyond = self.write_nodes_of(number + 1, first_plane, nodes);
            let at = first as i32 + i;
            let node = &mut nodes[at as usize * NODE_SIZE..];
            set(node, 0, first_plane + number as i32 * SIDES + i);
            set(node, 4, beyond);
            set(node, 8, if i == SIDES - 1 { inside } else { at + 1 });
        }
        first as i32
    }

    /// Every displacement gets a face with four vertices and edges of its own.
    fn write_displacements(&self, lumps: &mut [Vec<u8>], texinfo: &mut TexinfoTable) {
        if !self.displacements.is_empty() {
            // Edge 0 is never used, because it has no negative.
            put(&mut lumps[LUMP_EDGES], &[0_u16; 2]);
        }
        let mut first_vert = 0;
        for (i, disp) in self.displacements.iter().enumerate() {
            let first = i as u16 * 4;
            for corner in 0..4 {
                put(
                    &mut lumps[LUMP_VERTEXES],
                    &disp.corners[usize::from(corner)].to_array(),
                );
                let edge = [first + corner, first + (corner + 1) % 4];
                put(&mut lumps[LUMP_EDGES], &edge);
                put(&mut lumps[LUMP_SURFEDGES], &[i32::from(first + corner) + 1]);
            }

            let mut face = [0; FACE_SIZE];
            set(&mut face, 4, u32::from(first));
            set(&mut face, 8, 4_u16);
            set(&mut face, 10, texinfo.index(0));
            set(&mut face, 12, i as u16);
            lumps[LUMP_FACES].extend(face);

            let mut info = [0; DISPINFO_SIZE];
            for (axis, value) in disp.corners[0].to_array().into_iter().enumerate() {
                set(&mut info, axis * 4, value);
            }
            set(&mut info, 12, first_vert);
            set(&mut info, 20, disp.power);
            // Collision flags are present, and none is set.
            set(&mut info, 24, 0x8000_0000_u32);
            set(&mut info, 32, CONTENTS_SOLID);
            set(&mut info, 36, i as u16);
            lumps[LUMP_DISPINFO].extend(info);

            for &height in &disp.heights {
                // Direction, distance, alpha.
                put(&mut lumps[LUMP_DISP_VERTS], &[0., 0., 1., height, 0.]);
            }
            first_vert += disp.heights.len() as u32;
        }
    }

    /// The contents of the static prop part of the game lump, version 6.
    fn static_prop_lump(&self) -> Vec<u8> {
        if self.static_props.is_empty() {
            return Vec::new();
        }
        let mut models: Vec<&str> = Vec::new();
        let mut records = Vec::new();
        for (i, prop) in self.static_props.iter().enumerate() {
            let known = models.iter().position(|&m| m == prop.model);
            let model = known.unwrap_or_else(|| {
                models.push(&prop.model);
                models.len() - 1
            });
            put(&mut records, &prop.origin.to_array());
            put(&mut records, &prop.angles.to_array());
            // Each prop has a leaf of its own: model, first leaf, leaf count.
            put(&mut records, &[model as u16, i as u16, 1]);
            // Flags.
            records.extend([prop.solid, 0]);
            // Skin, and two fade distances.
            put(&mut records, &[0_u32; 3]);
            // Lighting origin, then the fade scale.
            put(&mut records, &[0.0, 0.0, 0.0, 1.0]);
            // Lowest and highest DirectX level.
            put(&mut records, &[0_u16; 2]);
        }

        let mut lump = Vec::new();
        put(&mut lump, &[models.len() as u32]);
        for model in models {
            let mut name = model.as_bytes().to_vec();
            name.resize(128, 0);
            lump.extend(name);
        }
        let count = self.static_props.len();
        put(&mut lump, &[count as u32]);
        put(&mut lump, &vec![0_u16; count]);
        put(&mut lump, &[count as u32]);
        lump.extend(records);
        lump
    }

    fn entity_lump(&self) -> Vec<u8> {
        let worldspawn = owned(&[("classname", "worldspawn")]);
        let mut text = String::new();
        for pairs in std::iter::once(&worldspawn).chain(&self.entities) {
            text.push_str("{\n");
            for (key, value) in pairs {
                text.push_str(&format!("\"{key}\" \"{value}\"\n"));
            }
            text.push_str("}\n");
        }
        text.push('\0');
        text.into_bytes()
    }
}

/// The distinct surface flags in use, one texinfo record each.
#[derive(Default)]
struct TexinfoTable(Vec<u32>);

impl TexinfoTable {
    fn index(&mut self, surface_flags: u32) -> u16 {
        let index = self.0.iter().position(|&f| f == surface_flags);
        index.unwrap_or_else(|| {
            self.0.push(surface_flags);
            self.0.len() - 1
        }) as u16
    }

    fn lump(&self) -> Vec<u8> {
        let mut lump = Vec::new();
        for &flags in &self.0 {
            let mut record = [0; TEXINFO_SIZE];
            set(&mut record, 64, flags);
            lump.extend(record);
        }
        lump
    }
}

/// A number stored little-endian in a lump.
trait Field: Copy {
    fn bytes(self) -> impl AsRef<[u8]>;
}

macro_rules! fields {
    ($($number:ty),*) => {$(
        impl Field for $number {
            fn bytes(self) -> impl AsRef<[u8]> {
                self.to_le_bytes()
            }
        }
    )*};
}
fields!(u16, i32, u32, f32);

/// Appends `values` to a lump.
fn put<T: Field>(lump: &mut Vec<u8>, values: &[T]) {
    for value in values {
        lump.extend_from_slice(value.bytes().as_ref());
    }
}

/// Overwrites the field at byte `at` of a record.
fn set<T: Field>(record: &mut [u8], at: usize, value: T) {
    let bytes = value.bytes();
    let bytes = bytes.as_ref();
    record[at..at + bytes.len()].copy_from_slice(bytes);
}

fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|&(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

/// A game lump whose only part is `static_props`, for byte `start` of the file.
fn game_lump(static_props: &[u8], start: usize, compress: bool) -> Vec<u8> {
    // The engine's tools end the directory with an entry of zeros when they
    // compress.
    let entries = if compress { 2 } else { 1 };
    let mut lump = vec![0; 4 + entries * GAME_ENTRY_SIZE];
    set(&mut lump, 0, entries as u32);
    lump[4..8].copy_from_slice(b"prps");
    set(
        &mut lump,
        8,
        if compress { GAME_FLAG_COMPRESSED } else { 0 },
    );
    // Version, offset and length. The offset counts from the start of the file
    // and the length is that before compression.
    set(&mut lump, 10, 6_u16);
    let offset = start + lump.len();
    set(&mut lump, 12, offset as u32);
    set(&mut lump, 16, static_props.len() as u32);
    if compress {
        lump.extend(compressed(static_props));
    } else {
        lump.extend(static_props);
    }
    lump
}

/// Lays out the header and then each non-empty lump on a four-byte boundary.
/// Of the game lump, `lumps` has the static props.
fn write_file(lumps: &[Vec<u8>], compress: bool) -> Vec<u8> {
    let mut file = vec![0; HEADER_SIZE];
    file[..4].copy_from_slice(IDENT);
    file[4..8].copy_from_slice(&VERSION.to_le_bytes());

    for (i, lump) in lumps.iter().enumerate() {
        if lump.is_empty() {
            continue;
        }
        file.resize(file.len().next_multiple_of(4), 0);
        let (stored, uncompressed_size) = if i == LUMP_GAME {
            (game_lump(lump, file.len(), compress), 0)
        } else if compress && i != LUMP_PAKFILE {
            (compressed(lump), lump.len() as u32)
        } else {
            (lump.clone(), 0)
        };
        // The leaf and face formats written here are version 1 of theirs.
        let version = u32::from(matches!(i, LUMP_LEAFS | LUMP_FACES));
        let entry = [
            file.len() as u32,
            stored.len() as u32,
            version,
            uncompressed_size,
        ];
        for (field, value) in entry.iter().enumerate() {
            let at = 8 + i * 16 + field * 4;
            file[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        file.extend_from_slice(&stored);
    }
    file
}

/// A zip archive of stored `files`, or nothing if there are none.
fn zip_archive(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    if files.is_empty() {
        return Vec::new();
    }
    let mut archive = Vec::new();
    let mut directory = Vec::new();
    for (name, bytes) in files {
        let header_offset = archive.len() as u32;
        // The fields that both kinds of header have: version needed (1.0),
        // flags, method, time, date, checksum, both sizes, length of the name
        // and of the extra field.
        let mut common = Vec::new();
        put(&mut common, &[10_u16, 0, 0, 0, 0]);
        put(&mut common, &[crc32(bytes)]);
        put(&mut common, &[bytes.len() as u32; 2]);
        put(&mut common, &[name.len() as u16, 0]);

        archive.extend(b"PK\x03\x04");
        archive.extend(&common);
        archive.extend(name.as_bytes());
        archive.extend(bytes);

        directory.extend(b"PK\x01\x02");
        // Version made by.
        put(&mut directory, &[10_u16]);
        directory.extend(&common);
        // Comment length, disk, internal and external attributes.
        put(&mut directory, &[0_u16, 0, 0]);
        put(&mut directory, &[0, header_offset]);
        directory.extend(name.as_bytes());
    }

    let directory_offset = archive.len() as u32;
    archive.extend(&directory);
    archive.extend(b"PK\x05\x06");
    // This disk, the directory's disk, entries on this disk and in total.
    let count = files.len() as u16;
    put(&mut archive, &[0, 0, count, count]);
    put(&mut archive, &[directory.len() as u32, directory_offset]);
    // Comment length.
    put(&mut archive, &[0_u16]);
    archive
}

/// The CRC-32 that zip uses.
fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0xedb8_8320 * (crc & 1))
        })
    })
}

/// Wraps `data` the way Source stores a compressed lump.
fn compressed(data: &[u8]) -> Vec<u8> {
    let mut lzma = Vec::new();
    lzma_rs::lzma_compress(&mut &data[..], &mut lzma).expect("writing to a Vec cannot fail");
    // Five property bytes, a 64-bit size, then the stream.
    let (header, stream) = lzma.split_at(13);

    let mut out = LZMA_ID.to_vec();
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(stream.len() as u32).to_le_bytes());
    out.extend_from_slice(&header[..5]);
    out.extend_from_slice(stream);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The value that every description of this checksum gives as its check.
    #[test]
    fn crc32_gives_the_published_check_value() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32(b""), 0);
    }
}
