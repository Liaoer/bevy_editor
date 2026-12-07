use bevy::{input_focus::InputFocus, prelude::*};

use super::cursor_dragged_past_threshold;
use crate::{
    active_tool::ActiveTool,
    modal_inputs::PointerInputs,
    viewport::{InteractionGuards, MainViewportCamera, ViewportCursor},
    viewport_util::drag_on_plane,
};

const MIN_GROUND_TILT: f32 = 0.2;

#[derive(Resource, Default)]
pub(crate) struct ViewportPan {
    drag: Option<PanDrag>,
    pub(super) clicked: bool,
}

impl ViewportPan {
    pub(crate) fn owns_press(&self) -> bool {
        self.drag.is_some()
    }
}

struct PanDrag {
    camera: Entity,
    viewport: Entity,
    previous: Vec2,
    dragging: bool,
}

impl PanDrag {
    fn advance(&mut self, cursor: Vec2) -> Option<Vec2> {
        if !self.dragging && !cursor_dragged_past_threshold(self.previous, cursor) {
            return None;
        }
        self.dragging = true;
        Some(std::mem::replace(&mut self.previous, cursor))
    }
}

pub(super) fn clear_viewport_pan(mut pan: ResMut<ViewportPan>) {
    *pan = ViewportPan::default();
}

pub(super) fn update_viewport_pan(
    mut pan: ResMut<ViewportPan>,
    pointer: PointerInputs,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    tool: Res<ActiveTool>,
    vp: ViewportCursor,
    guards: InteractionGuards,
    mut focus: ResMut<InputFocus>,
    mut transforms: Query<&mut Transform, With<MainViewportCamera>>,
) {
    pan.clicked = false;
    if *tool != ActiveTool::Select
        || guards.is_any_interaction_active()
        || guards.gizmo_hover.hovered_axis.is_some()
        || guards.terrain_edit_mode.brush_active()
        || mouse.pressed(MouseButton::Right)
        || keys.just_pressed(KeyCode::Escape)
        || !vp.windows.single().is_ok_and(|window| window.focused)
    {
        pan.drag = None;
        return;
    }
    let Some(cursor) = vp.cursor() else {
        pan.drag = None;
        return;
    };

    if let Some(drag) = &mut pan.drag {
        let Some((camera, camera_tf)) = vp.camera_for(drag.camera) else {
            pan.drag = None;
            return;
        };
        if !mouse.pressed(MouseButton::Left) {
            pan.clicked = mouse.just_released(MouseButton::Left)
                && !drag.dragging
                && !cursor_dragged_past_threshold(drag.previous, cursor)
                && vp.viewport_entity() == Some(drag.viewport)
                && vp.viewport_pointer().is_some();
            pan.drag = None;
            return;
        }
        let Some(previous) = drag.advance(cursor) else {
            return;
        };
        let viewport = drag.viewport;
        if let Some(previous) = vp.viewport_cursor_for(camera, viewport, previous)
            && let Some(current) = vp.viewport_cursor_for(camera, viewport, cursor)
            && previous != current
            && let Some(offset) = pan_offset(camera, camera_tf, current - previous)
            && let Ok(mut transform) = transforms.get_mut(drag.camera)
        {
            transform.translation += offset;
        }
        return;
    }

    if mouse.just_pressed(MouseButton::Left)
        && pointer.pointer_primary_just_pressed()
        && !keys.any_pressed([
            KeyCode::ShiftLeft,
            KeyCode::ShiftRight,
            KeyCode::ControlLeft,
            KeyCode::ControlRight,
            KeyCode::AltLeft,
            KeyCode::AltRight,
            KeyCode::SuperLeft,
            KeyCode::SuperRight,
        ])
        && vp.viewport_pointer().is_some()
        && let (Some(camera), Some(viewport)) = (vp.camera_entity(), vp.viewport_entity())
    {
        focus.clear();
        pan.drag = Some(PanDrag {
            camera,
            viewport,
            previous: cursor,
            dragging: false,
        });
    }
}

/// Convert the pointer delta at the center of the view to a world delta.
/// A centered reference avoids a large jump when the pointer nears the horizon.
fn pan_offset(camera: &Camera, transform: &GlobalTransform, delta: Vec2) -> Option<Vec3> {
    let forward = transform.forward().as_vec3();
    let position = transform.translation();
    let ground_depth = -position.y / forward.y;
    let depth = if forward.y.abs() >= MIN_GROUND_TILT && ground_depth > 0.0 {
        ground_depth.clamp(1.0, 10_000.0)
    } else {
        position.y.abs().max(8.0)
    };
    let center = camera.logical_viewport_size()? * 0.5;
    let offset = -drag_on_plane(
        camera,
        transform,
        center,
        center + delta,
        position + forward * depth,
        forward,
    )?;
    Some(pan_in_view_plane(transform, offset))
}

/// Angled and top-down views follow the XZ ground plane. A level view
/// keeps both screen axes, so front and side views can still pan vertically.
fn pan_in_view_plane(transform: &GlobalTransform, offset: Vec3) -> Vec3 {
    let tilt = transform.forward().y.abs();
    if tilt < MIN_GROUND_TILT {
        return offset;
    }
    let up = transform.up().as_vec3();
    let right = transform.right().as_vec3();
    right.with_y(0.0).normalize_or_zero() * offset.dot(right)
        + up.with_y(0.0).normalize_or_zero() * (offset.dot(up) / tilt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pan_ignores_click_jitter_then_uses_each_drag_delta() {
        let mut drag = PanDrag {
            camera: Entity::PLACEHOLDER,
            viewport: Entity::PLACEHOLDER,
            previous: Vec2::new(20.0, 30.0),
            dragging: false,
        };
        assert_eq!(drag.advance(Vec2::new(21.0, 32.0)), None);
        assert_eq!(
            drag.advance(Vec2::new(23.0, 34.0)),
            Some(Vec2::new(20.0, 30.0))
        );
        assert_eq!(
            drag.advance(Vec2::new(22.0, 34.0)),
            Some(Vec2::new(23.0, 34.0))
        );
    }

    #[test]
    fn angled_pan_traverses_both_ground_axes_without_changing_height() {
        let transform = GlobalTransform::from(
            Transform::from_xyz(3.0, 4.0, 8.0).looking_at(Vec3::ZERO, Vec3::Y),
        );
        let offset = transform.right().as_vec3() + transform.up().as_vec3();
        let delta = pan_in_view_plane(&transform, offset);
        assert_eq!(delta.y, 0.0);
        assert!(delta.dot(transform.right().as_vec3()) > 0.9);
        assert!(delta.dot(transform.up().as_vec3()) > 0.9);
        assert_eq!(
            pan_in_view_plane(&GlobalTransform::IDENTITY, Vec3::Y),
            Vec3::Y
        );
    }
}
