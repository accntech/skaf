//! Decode and place display meshes with separate limits on input and output.

use crate::{RenderError, raster::channel};
use craft_prc::{Matrix, PrcError, PrcFile, Rgba, Tessellation, TriangleMesh};

pub const MAX_ASSEMBLED_TRIANGLES: usize = 1 << 24;
pub const MAX_ASSEMBLED_VERTICES: usize = 1 << 24;
const VERTEX_BYTES: usize = size_of::<[f64; 3]>();
const SLOT_VERTICES: usize = size_of::<Tessellation>().div_ceil(VERTEX_BYTES);
const POLYLINE_VERTICES: usize = size_of::<Vec<[f64; 3]>>().div_ceil(VERTEX_BYTES);
const COLOURS_PER_VERTEX: usize = VERTEX_BYTES / size_of::<[u8; 4]>();

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorldMesh {
    pub mesh: TriangleMesh,
    pub colour: Option<[u8; 4]>,
    pub triangle_colours: Option<Vec<Option<[u8; 4]>>>,
}

impl WorldMesh {
    pub fn new(mesh: TriangleMesh) -> Self {
        Self { mesh, ..Self::default() }
    }

    pub(crate) fn colour_of(&self, t: usize) -> Option<[u8; 4]> {
        match self.triangle_colours.as_deref().and_then(|faces| faces.get(t)) {
            Some(Some(rgba)) => Some(*rgba),
            _ => self.colour,
        }
    }
}

/// Transform positions and normals into the occurrence's coordinate system.
pub fn place(mesh: &TriangleMesh, matrix: &Matrix, colour: Option<[u8; 4]>, triangle_colours: Option<Vec<Option<[u8; 4]>>>) -> WorldMesh {
    let mesh = if matrix == &Matrix::IDENTITY { mesh.clone() } else { mesh.transformed(matrix) };
    WorldMesh { mesh, colour, triangle_colours }
}

pub fn assemble(prc: &PrcFile) -> Result<Vec<WorldMesh>, RenderError> {
    let structures = prc.file_structures.iter().map(|fs| fs.tessellations());
    let mut out = Vec::new();
    if !prc.stores_tree() {
        // Without occurrences every decoded mesh is used once in its own
        // coordinates. Move it directly into the result and release wires
        // and unsupported tessellations before reading the next structure.
        let mut input_limit = Budget::default();
        for section in structures {
            let section = section?;
            input_limit.section(&section)?;
            out.extend(section.into_iter().filter_map(|item| match item {
                Tessellation::Mesh(mesh) => Some(WorldMesh::new(mesh)),
                _ => None,
            }));
        }
        return Ok(out);
    }
    let decoded = decode(structures, Budget::default())?;
    let mut assembly_limit = Budget::default();
    for occurrence in prc.placements()? {
        let address = [occurrence.file_structure, occurrence.tessellation];
        if let Some(mesh) =
            placed(&decoded, address, &occurrence.matrix, occurrence.colour, &mut assembly_limit, |mesh| occurrence.triangle_colours(mesh))?
        {
            out.push(mesh);
        }
    }
    Ok(out)
}

fn placed(
    decoded: &[Vec<Tessellation>],
    address: [usize; 2],
    matrix: &Matrix,
    colour: Option<Rgba>,
    limit: &mut Budget,
    material: impl FnOnce(&TriangleMesh) -> Option<Vec<Option<Rgba>>>,
) -> Result<Option<WorldMesh>, RenderError> {
    let Some(mesh) = lookup(decoded, address)? else { return Ok(None) };
    limit.spend(mesh)?;
    let colours = material(mesh).map(convert_faces);
    Ok(Some(place(mesh, matrix, colour.map(bytes), colours)))
}

fn lookup(sections: &[Vec<Tessellation>], [section, index]: [usize; 2]) -> Result<Option<&TriangleMesh>, RenderError> {
    match sections.get(section).and_then(|items| items.get(index)) {
        Some(Tessellation::Mesh(mesh)) => Ok(Some(mesh)),
        Some(_) => Ok(None),
        None => Err(PrcError::Malformed(format!("tessellation {index} is missing from file structure {section}")).into()),
    }
}

fn convert_faces(faces: Vec<Option<Rgba>>) -> Vec<Option<[u8; 4]>> {
    faces.into_iter().map(|face| face.map(bytes)).collect()
}

fn bytes(c: Rgba) -> [u8; 4] {
    [c.r, c.g, c.b, c.a].map(|x| channel(x * 255.0))
}

fn decode(
    structures: impl IntoIterator<Item = Result<Vec<Tessellation>, PrcError>>,
    mut budget: Budget,
) -> Result<Vec<Vec<Tessellation>>, RenderError> {
    structures
        .into_iter()
        .map(|item| {
            let section = item?;
            budget.section(&section)?;
            Ok(section)
        })
        .collect()
}

#[derive(Debug, Default)]
struct Budget {
    triangles: usize,
    vertices: usize,
}

impl Budget {
    fn section(&mut self, section: &[Tessellation]) -> Result<(), RenderError> {
        // Charge the array itself even when its entries have no geometry.
        self.vertices =
            take(self.vertices, section.len().saturating_mul(SLOT_VERTICES), MAX_ASSEMBLED_VERTICES).ok_or(RenderError::TooManyVertices)?;
        for item in section {
            match item {
                Tessellation::Mesh(mesh) => self.spend(mesh)?,
                Tessellation::Wire(wire) => {
                    let vertices = wire.polylines.iter().map(|line| POLYLINE_VERTICES.saturating_add(line.len()));
                    let colours = wire.colours.iter().map(|line| POLYLINE_VERTICES.saturating_add(line.len().div_ceil(COLOURS_PER_VERTEX)));
                    let used = vertices.chain(colours).fold(self.vertices, usize::saturating_add);
                    if used > MAX_ASSEMBLED_VERTICES {
                        return Err(RenderError::TooManyVertices);
                    }
                    self.vertices = used;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn spend(&mut self, mesh: &TriangleMesh) -> Result<(), RenderError> {
        let triangles = take(self.triangles, mesh.triangles.len(), MAX_ASSEMBLED_TRIANGLES).ok_or(RenderError::TooManyTriangles)?;
        let entries = mesh.positions.len().saturating_add(mesh.normals.len()).saturating_add(mesh.uvs.len());
        let vertices = take(self.vertices, entries, MAX_ASSEMBLED_VERTICES).ok_or(RenderError::TooManyVertices)?;
        *self = Self { triangles, vertices };
        Ok(())
    }
}

fn take(used: usize, adding: usize, limit: usize) -> Option<usize> {
    let total = used.checked_add(adding)?;
    (total <= limit).then_some(total)
}

#[cfg(test)]
mod tests;
