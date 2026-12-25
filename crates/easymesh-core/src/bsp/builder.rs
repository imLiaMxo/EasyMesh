//! Writes small `.bsp` files so tests can run against purpose-built maps.

use glam::Vec3;

use super::lumps::{HEADER_LUMPS, HEADER_SIZE, IDENT, LUMP_ENTITIES, LZMA_ID};

const VERSION: u32 = 20;
const CONTENTS_SOLID: u32 = 0x1;

// The geometry is stored here but not written to the file yet.
#[allow(dead_code)]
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
}

#[allow(dead_code)]
struct Displacement {
    corners: [Vec3; 4],
    power: u32,
    heights: Vec<f32>,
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

    pub fn displacement(mut self, corners: [Vec3; 4], power: u32, heights: &[f32]) -> Self {
        self.displacements.push(Displacement {
            corners,
            power,
            heights: heights.to_vec(),
        });
        self
    }

    pub fn compress_lumps(mut self, yes: bool) -> Self {
        self.compress = yes;
        self
    }

    pub fn build(self) -> Vec<u8> {
        let mut lumps = vec![Vec::new(); HEADER_LUMPS];
        lumps[LUMP_ENTITIES] = self.entity_lump();
        write_file(&lumps, self.compress)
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

fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|&(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

/// Lays out the header and then each non-empty lump on a four-byte boundary.
fn write_file(lumps: &[Vec<u8>], compress: bool) -> Vec<u8> {
    let mut file = vec![0; HEADER_SIZE];
    file[..4].copy_from_slice(IDENT);
    file[4..8].copy_from_slice(&VERSION.to_le_bytes());

    for (i, lump) in lumps.iter().enumerate() {
        if lump.is_empty() {
            continue;
        }
        let (stored, uncompressed_size) = if compress {
            (compressed(lump), lump.len() as u32)
        } else {
            (lump.clone(), 0)
        };
        file.resize(file.len().next_multiple_of(4), 0);
        let entry = [file.len() as u32, stored.len() as u32, 0, uncompressed_size];
        for (field, value) in entry.iter().enumerate() {
            let at = 8 + i * 16 + field * 4;
            file[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        file.extend_from_slice(&stored);
    }
    file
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
