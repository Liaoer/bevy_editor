use super::AnimationClipRef;
use bevy::{math::DVec2, prelude::*};
use serde::{Deserialize, Serialize};
use spade::{DelaunayTriangulation, Point2, Triangulation};

/// One source pose and the parameter coordinate at which it plays alone.
#[derive(Reflect, Serialize, Deserialize, Default, Debug, Clone, PartialEq)]
#[reflect(Default)]
#[type_path = "jackdaw_animation_runtime::graph"]
pub struct BlendPoint2d {
    /// Position on the two parameter axes.
    pub position: Vec2,
    /// Named clip from the source glTF.
    pub clip: AnimationClipRef,
}

/// A validated triangle. Double precision keeps cross products and distances
/// well-defined even for large finite f32 coordinates.
#[derive(Debug)]
pub struct BlendTriangle {
    vertices: [DVec2; 3],
    area: f64,
}
impl BlendTriangle {
    /// Validate a set of authored samples before binding or committing an edit.
    pub fn from_points(points: &[BlendPoint2d]) -> Result<Self, &'static str> {
        let [a, b, c] = points else {
            return Err("A 2D blend needs exactly three samples.");
        };
        Self::from_vertices([a.position, b.position, c.position].map(|v| v.as_dvec2()))
    }

    fn from_vertices(vertices: [DVec2; 3]) -> Result<Self, &'static str> {
        if !vertices.iter().all(|p| p.is_finite()) {
            return Err("Sample coordinates must be finite.");
        }
        let [a, b, c] = vertices;
        let area = (b - a).perp_dot(c - a);
        let scale = a
            .distance_squared(b)
            .max(b.distance_squared(c))
            .max(c.distance_squared(a));
        if area.abs() <= 1e-7 * scale {
            return Err("The three samples must be distinct and form a triangle.");
        }
        Ok(Self { vertices, area })
    }

    /// Barycentric weights inside the triangle, or the nearest edge projection outside.
    pub fn weights(&self, position: Vec2) -> [f32; 3] {
        if !position.is_finite() {
            return [1.0, 0.0, 0.0];
        }
        let p = position.as_dvec2();
        if let Some(w) = self.inside(p) {
            return w;
        }
        let mut weights = [0.0; 3];
        project_to_hull(&self.vertices, &[[0, 1], [1, 2], [2, 0]], p, &mut weights);
        weights
    }
    fn inside(&self, p: DVec2) -> Option<[f32; 3]> {
        let [a, b, c] = self.vertices;
        let wb = (p - a).perp_dot(c - a) / self.area;
        let wc = (b - a).perp_dot(p - a) / self.area;
        let wa = 1.0 - wb - wc;
        if wa.min(wb).min(wc) < -8.0 * f64::EPSILON {
            return None;
        }
        let positive = [wa.max(0.0), wb.max(0.0), wc.max(0.0)];
        let sum = positive.iter().sum::<f64>();
        Some(positive.map(|w| (w / sum) as f32))
    }
}

/// The same derived connectivity is used by the editor canvas and runtime.
/// Face indices always refer to the asset's point order.
#[derive(Debug)]
pub struct BlendSpace2d {
    vertices: Vec<DVec2>,
    faces: Vec<([usize; 3], BlendTriangle)>,
    edges: Vec<[usize; 2]>,
    hull: Vec<[usize; 2]>,
}
impl BlendSpace2d {
    /// Build once per committed shape. Coordinate-sorted insertion gives
    /// co-circular points a repeatable diagonal regardless of asset order.
    pub fn from_points(points: &[BlendPoint2d]) -> Result<Self, &'static str> {
        let positions: Vec<_> = points.iter().map(|p| p.position).collect();
        Self::from_positions(&positions)
    }

    /// Build the geometry of a draft edit without reading any clip assets.
    pub fn from_positions(positions: &[Vec2]) -> Result<Self, &'static str> {
        if positions.len() < 3 {
            return Err("A 2D blend needs at least three samples.");
        }
        let vertices: Vec<_> = positions.iter().map(|v| v.as_dvec2()).collect();
        if !vertices.iter().all(|p| p.is_finite()) {
            return Err("Sample coordinates must be finite.");
        }
        if let &[a, b, c] = vertices.as_slice() {
            let triangle = BlendTriangle::from_vertices([a, b, c])?;
            let edges = vec![[0, 1], [1, 2], [2, 0]];
            return Ok(Self {
                vertices,
                faces: vec![([0, 1, 2], triangle)],
                hull: edges.clone(),
                edges,
            });
        }
        let mut order: Vec<_> = (0..vertices.len()).collect();
        order.sort_by(|&i, &j| {
            let (a, b) = (vertices[i], vertices[j]);
            a.x.partial_cmp(&b.x)
                .unwrap()
                .then_with(|| a.y.partial_cmp(&b.y).unwrap())
        });
        let mut mesh = DelaunayTriangulation::<Point2<f64>>::new();
        for &index in &order {
            let p = vertices[index];
            // Exact power-of-two scaling admits even subnormal f32 inputs
            // into Spade's supported f64 coordinate range.
            let old = mesh.num_vertices();
            mesh.insert(Point2::new(p.x * 256.0, p.y * 256.0))
                .map_err(|_| "Unsupported sample coordinate.")?;
            if mesh.num_vertices() == old {
                return Err("Two samples occupy the same position.");
            }
        }
        let mut faces = Vec::new();
        for face in mesh.inner_faces() {
            let ids = face.vertices().map(|v| order[v.fix().index()]);
            let corners = ids.map(|i| vertices[i]);
            let area = (corners[1] - corners[0]).perp_dot(corners[2] - corners[0]);
            if area == 0.0 {
                return Err("A mesh face has no representable area.");
            }
            faces.push((
                ids,
                BlendTriangle {
                    vertices: corners,
                    area,
                },
            ));
        }
        if faces.is_empty() {
            return Err("The samples must span a two-dimensional area.");
        }
        let mut edges = Vec::new();
        let mut hull = Vec::new();
        for edge in mesh.undirected_edges() {
            let ids = edge.vertices().map(|v| order[v.fix().index()]);
            edges.push(ids);
            if edge.is_part_of_convex_hull() {
                hull.push(ids);
            }
        }
        Ok(Self {
            vertices,
            faces,
            edges,
            hull,
        })
    }

    /// Unique edges of the compiled triangulation in authored point indices.
    pub fn edges(&self) -> &[[usize; 2]] {
        &self.edges
    }

    /// Centre of the largest face, a free initial position for a new sample.
    pub fn insertion_point(&self) -> Vec2 {
        let (_, face) = self
            .faces
            .iter()
            .max_by(|a, b| a.1.area.abs().total_cmp(&b.1.area.abs()))
            .unwrap();
        (face.vertices.iter().sum::<DVec2>() / 3.0).as_vec2()
    }

    /// Fill a reusable weight buffer in authored order. Only the containing
    /// face contributes. Outside the mesh, only the closest hull edge contributes.
    pub fn write_weights(&self, position: Vec2, out: &mut [f32]) {
        assert_eq!(out.len(), self.vertices.len());
        out.fill(0.0);
        if !position.is_finite() {
            out[0] = 1.0;
            return;
        }
        let p = position.as_dvec2();
        for (indices, face) in &self.faces {
            if let Some(weights) = face.inside(p) {
                for (&i, w) in indices.iter().zip(weights) {
                    out[i] = w;
                }
                return;
            }
        }
        project_to_hull(&self.vertices, &self.hull, p, out);
    }
}
// Compare squared distances without the common squared length of a
// far-away query. Translating relative to vertex zero also avoids cancellation.
fn project_to_hull(vertices: &[DVec2], hull: &[[usize; 2]], p: DVec2, out: &mut [f32]) {
    let anchor = vertices[0];
    let mut nearest = (f64::INFINITY, 0, 0, 0.0);
    for &[i, j] in hull {
        let a = vertices[i];
        let edge = vertices[j] - a;
        let t = ((p - a).dot(edge) / edge.length_squared()).clamp(0.0, 1.0);
        let q = (a - anchor) + edge * t;
        let score = q.length_squared() - 2.0 * (p - anchor).dot(q);
        if score < nearest.0 {
            nearest = (score, i, j, t);
        }
    }
    let (_, i, j, t) = nearest;
    out[i] = (1.0 - t) as f32;
    out[j] = t as f32;
}

#[cfg(test)]
mod tests {
    use super::*;
    fn triangle(coords: [Vec2; 3]) -> Result<BlendTriangle, &'static str> {
        BlendTriangle::from_points(&coords.map(|position| BlendPoint2d {
            position,
            ..default()
        }))
    }
    #[test]
    fn vertices_edges_centroid_and_nearest_boundary_are_continuous() {
        let make = [Vec2::ZERO, Vec2::new(2.0, 0.0), Vec2::new(0.0, 2.0)];
        for vertices in [make, [make[0], make[2], make[1]]] {
            let tri = triangle(vertices).unwrap();
            for i in 0..3 {
                let expected = std::array::from_fn(|j| if i == j { 1.0 } else { 0.0 });
                assert_eq!(tri.weights(vertices[i]), expected);
                let j = (i + 1) % 3;
                let middle = (vertices[i] + vertices[j]) * 0.5;
                let expected = std::array::from_fn(|k| if k == i || k == j { 0.5 } else { 0.0 });
                assert_eq!(tri.weights(middle), expected);
                let centre = vertices.iter().sum::<Vec2>() / 3.0;
                let normal = (centre - middle).normalize();
                let a = Vec3::from_array(tri.weights(middle + normal * 0.0001));
                let b = Vec3::from_array(tri.weights(middle - normal * 0.0001));
                assert!(a.distance(b) < 0.0003);
            }
            assert!(
                Vec3::from_array(tri.weights(Vec2::splat(2.0 / 3.0)))
                    .distance(Vec3::splat(1.0 / 3.0))
                    < 1e-6
            );
            assert_eq!(tri.weights(Vec2::splat(5.0)), [0.0, 0.5, 0.5]);
            assert_eq!(tri.weights(Vec2::splat(-5.0)), [1.0, 0.0, 0.0]);
        }
        assert!(triangle([Vec2::ZERO, Vec2::X, Vec2::X]).is_err());
        assert!(triangle([Vec2::ZERO, Vec2::X, 2.0 * Vec2::X]).is_err());
    }
    #[test]
    fn multi_point_shared_edge_and_outer_projection_use_the_authored_indices() {
        let coords = [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::new(1.0, 1.25)];
        let mesh = BlendSpace2d::from_positions(&coords).unwrap();
        assert_eq!(mesh.faces.len(), 2);
        assert!(mesh.edges().iter().any(|e| *e == [1, 2] || *e == [2, 1]));
        let weights = |p| {
            let mut w = [0.; 4];
            mesh.write_weights(p, &mut w);
            w
        };
        for (i, pt) in coords.into_iter().enumerate() {
            assert_eq!(
                weights(pt),
                std::array::from_fn(|j| if i == j { 1.0 } else { 0.0 })
            );
        }
        for n in 0..=16 {
            let t = n as f32 / 16.;
            let edge = Vec2::X.lerp(Vec2::Y, t);
            let expected = [0., 1. - t, t, 0.];
            assert_eq!(weights(edge), expected);
            for other in [coords[0], coords[3]] {
                let w = weights(edge.lerp(other, 0.0001));
                assert!(
                    w.iter()
                        .zip(expected)
                        .all(|(a, b)| (*a - b).abs() <= 0.00011)
                );
            }
        }
        assert_eq!(weights(Vec2::new(2., 0.625)), [0., 0.5, 0., 0.5]);
        assert_eq!(weights(Vec2::splat(-10.)), [1., 0., 0., 0.]);
    }

    #[test]
    fn multi_point_mesh_uses_interior_samples_and_has_a_repeatable_diagonal() {
        let square = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y];
        let edges = |coords: &[Vec2]| {
            let mesh = BlendSpace2d::from_positions(coords).unwrap();
            let mut edges: Vec<_> = mesh
                .edges()
                .iter()
                .map(|e| {
                    let mut pair = e.map(|i| square.iter().position(|p| *p == coords[i]).unwrap());
                    pair.sort();
                    pair
                })
                .collect();
            edges.sort();
            edges
        };
        assert_eq!(
            edges(&square),
            edges(&[square[2], square[3], square[1], square[0]])
        );
        let mut pts = square.to_vec();
        pts.extend([Vec2::splat(0.5), Vec2::new(0.5, 0.)]);
        let mesh = BlendSpace2d::from_positions(&pts).unwrap();
        for (i, &p) in pts.iter().enumerate() {
            let mut w = vec![0.; pts.len()];
            mesh.write_weights(p, &mut w);
            assert_eq!(w[i], 1.0);
        }
        pts.push(Vec2::new(-0.0, 0.0));
        assert!(BlendSpace2d::from_positions(&pts).is_err());
        assert!(
            BlendSpace2d::from_positions(&[Vec2::ZERO, Vec2::X, Vec2::X * 2., Vec2::X * 3.])
                .is_err()
        );
    }
}
