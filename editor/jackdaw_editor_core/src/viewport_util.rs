use bevy::{
    asset::RenderAssetUsages,
    image::ImageSampler,
    picking::prelude::Pickable,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    sprite::{BorderRect, SliceScaleMode, TextureSlicer},
    ui::{UiGlobalTransform, widget::NodeImageMode},
};

use crate::default_style;
use crate::viewport::{SceneViewport, ViewportCursor};

pub use jackdaw_api_internal::viewport::ViewportRemap;

const MARQUEE_CORNER: u32 = 2;
const MARQUEE_DASH: u32 = 5;
const MARQUEE_TILE: u32 = MARQUEE_DASH + 4;

#[derive(Resource)]
pub(crate) struct MarqueeTexture(Handle<Image>);

pub(crate) fn init_marquee_texture(mut images: ResMut<Assets<Image>>, mut commands: Commands) {
    let dimension = 2 * MARQUEE_CORNER + MARQUEE_TILE;
    let mut pixels = Vec::with_capacity((dimension * dimension * 4) as usize);
    for y in 0..dimension {
        for x in 0..dimension {
            let on_edge = |p: u32| p < MARQUEE_CORNER || p >= dimension - MARQUEE_CORNER;
            let on_dash = |p: u32| on_edge(p) || p < MARQUEE_CORNER + MARQUEE_DASH;
            let visible = (on_edge(y) && on_dash(x)) || (on_edge(x) && on_dash(y));
            pixels.extend_from_slice(&[255, 255, 255, if visible { 255 } else { 0 }]);
        }
    }
    let mut image = Image::new(
        Extent3d {
            width: dimension,
            height: dimension,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    image.sampler = ImageSampler::nearest();
    commands.insert_resource(MarqueeTexture(images.add(image)));
}

fn clip_marquee(start: Vec2, current: Vec2, size: Vec2) -> Option<Rect> {
    let min = start.min(current).max(Vec2::ZERO);
    let max = start.max(current).min(size);
    (max.cmpge(min).all() && size.cmpgt(Vec2::ZERO).all()).then_some(Rect { min, max })
}

/// Use the same clipped range for the overlay and the selection hit-test.
fn marquee_bounds(
    camera: &Camera,
    computed: &ComputedNode,
    transform: &UiGlobalTransform,
    start: Vec2,
    current: Vec2,
) -> Option<(Rect, ViewportRemap)> {
    let map = ViewportRemap::new(camera, computed, transform);
    let rect = clip_marquee(start - map.top_left, current - map.top_left, map.vp_size)?;
    Some((rect, map))
}

pub(crate) fn sync_marquee<T: Component + Default>(
    drag: Option<(Entity, Entity, Vec2, Vec2)>,
    vp: &ViewportCursor,
    overlays: &Query<Entity, With<T>>,
    texture: &MarqueeTexture,
    commands: &mut Commands,
) {
    let bounds = drag.and_then(|(camera, viewport, start, current)| {
        let (camera, _) = vp.camera_for(camera)?;
        let (computed, transform) = vp.viewport_for(viewport)?;
        marquee_bounds(camera, computed, transform, start, current)
    });
    if let Some((rect, map)) = bounds {
        let size = rect.size().max(Vec2::splat(1.0));
        let origin = (rect.min + map.top_left).min(map.top_left + map.vp_size - size);
        let node = Node {
            position_type: PositionType::Absolute,
            left: Val::Px(origin.x),
            top: Val::Px(origin.y),
            width: Val::Px(size.x),
            height: Val::Px(size.y),
            ..default()
        };
        if let Some(entity) = overlays.iter().next() {
            commands.entity(entity).insert(node);
        } else {
            commands.spawn((
                T::default(),
                crate::EditorEntity,
                node,
                BackgroundColor(default_style::SELECTION_MARQUEE_BG),
                ImageNode {
                    image: texture.0.clone(),
                    color: default_style::SELECTION_MARQUEE_BORDER,
                    image_mode: NodeImageMode::Sliced(TextureSlicer {
                        border: BorderRect::all(MARQUEE_CORNER as f32),
                        sides_scale_mode: SliceScaleMode::Tile { stretch_value: 1.0 },
                        ..default()
                    }),
                    ..default()
                },
                GlobalZIndex(50),
                Pickable::IGNORE,
            ));
        }
    } else {
        for entity in overlays {
            commands.entity(entity).despawn();
        }
    }
}

/// Viewport-local `(min, max)` rectangle in render-target pixels for a
/// box-select that spanned `start`..`current` in window pixels. The caller
/// resolves the captured camera + viewport node and passes them in.
pub(crate) fn box_select_rect(
    camera: &Camera,
    vp_computed: &ComputedNode,
    vp_tf: &UiGlobalTransform,
    start: Vec2,
    current: Vec2,
) -> Option<Rect> {
    let (rect, map) = marquee_bounds(camera, vp_computed, vp_tf, start, current)?;
    Some(Rect {
        min: rect.min * map.remap,
        max: rect.max * map.remap,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marquee_clips_to_originating_viewport_in_either_drag_direction() {
        let size = Vec2::new(100.0, 60.0);
        let inside = Vec2::new(25.0, 40.0);
        let outside = Vec2::new(120.0, -8.0);
        let expected = Some(Rect::from_corners(
            Vec2::new(25.0, 0.0),
            Vec2::new(100.0, 40.0),
        ));
        assert_eq!(clip_marquee(inside, outside, size), expected);
        assert_eq!(clip_marquee(outside, inside, size), expected);
        assert_eq!(clip_marquee(outside, outside + Vec2::X, size), None);
    }
}

/// Convert a window cursor position to camera-space viewport coordinates,
/// remapping the cursor against a specific viewport UI-node entity rather
/// than assuming there's only one. Used by hover-routed systems that
/// already know which viewport the cursor is over (via `ActiveViewport`)
/// and by modal operators that captured a viewport at start.
///
/// Positions outside the pane are still remapped, so a captured-viewport
/// drag can keep updating over adjacent UI. Returns `None` only if
/// `viewport_entity` is no longer a `SceneViewport`.
///
/// The camera renders to an off-screen image whose logical size may differ
/// from the UI node's logical size (they diverge on `HiDPI` / fractional
/// scaling displays). This remaps UI-logical space into camera viewport
/// space so `camera.viewport_to_world()` / `camera.world_to_viewport()`
/// produce correct results.
pub(crate) fn window_to_viewport_cursor_for(
    cursor_pos: Vec2,
    camera: &Camera,
    viewport_entity: Entity,
    viewport_query: &Query<(&ComputedNode, &UiGlobalTransform), With<SceneViewport>>,
) -> Option<Vec2> {
    let Ok((computed, vp_transform)) = viewport_query.get(viewport_entity) else {
        return None;
    };
    let map = ViewportRemap::new(camera, computed, vp_transform);
    Some((cursor_pos - map.top_left) * map.remap)
}

/// Test whether a 2D point lies inside a convex or concave polygon (ray-casting algorithm).
#[doc(hidden)]
pub fn point_in_polygon_2d(point: Vec2, polygon: &[Vec2]) -> bool {
    let n = polygon.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let pi = polygon[i];
        let pj = polygon[j];
        if ((pi.y > point.y) != (pj.y > point.y))
            && (point.x < (pj.x - pi.x) * (point.y - pi.y) / (pj.y - pi.y) + pi.x)
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Signed world distance along `axis_dir` matching cursor motion from `start`
/// to `current`. Uses a camera-facing plane containing the axis so perspective
/// drags stay under the pointer. Returns `None` when the axis points at the
/// camera or a ray misses.
pub(crate) fn drag_along_axis(
    camera: &Camera,
    cam_tf: &GlobalTransform,
    start: Vec2,
    current: Vec2,
    pivot: Vec3,
    axis_dir: Vec3,
) -> Option<f32> {
    let start_ray = camera.viewport_to_world(cam_tf, start).ok()?;
    let current_ray = camera.viewport_to_world(cam_tf, current).ok()?;
    let cam_pos = cam_tf.translation();
    let a = jackdaw_geometry::ray_axis_param(
        start_ray.origin,
        *start_ray.direction,
        pivot,
        axis_dir,
        cam_pos,
    )?;
    let b = jackdaw_geometry::ray_axis_param(
        current_ray.origin,
        *current_ray.direction,
        pivot,
        axis_dir,
        cam_pos,
    )?;
    Some(b - a)
}

/// World delta on the plane through `plane_point` matching cursor motion from
/// `start` to `current`. Returns `None` when a ray is parallel to the plane.
pub(crate) fn drag_on_plane(
    camera: &Camera,
    cam_tf: &GlobalTransform,
    start: Vec2,
    current: Vec2,
    plane_point: Vec3,
    plane_normal: Vec3,
) -> Option<Vec3> {
    let start_ray = camera.viewport_to_world(cam_tf, start).ok()?;
    let current_ray = camera.viewport_to_world(cam_tf, current).ok()?;
    let a = jackdaw_geometry::ray_plane_intersection(
        start_ray.origin,
        *start_ray.direction,
        plane_point,
        plane_normal,
    )?;
    let b = jackdaw_geometry::ray_plane_intersection(
        current_ray.origin,
        *current_ray.direction,
        plane_point,
        plane_normal,
    )?;
    Some(b - a)
}

/// Distance from a point to a line segment.
pub(crate) fn point_to_segment_dist(point: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let ap = point - a;
    let t = (ap.dot(ab) / ab.length_squared()).clamp(0.0, 1.0);
    let closest = a + ab * t;
    (point - closest).length()
}
