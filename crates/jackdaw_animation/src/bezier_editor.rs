//! A normalized time/progress plot in the track column. Pixels here are logical UI units.
use bevy::curve::cubic_splines::CubicSegment;
use bevy::picking::{
    events::PointerCancel,
    pointer::{PointerAction, PointerId, PointerInput},
};
use bevy::prelude::*;
use bevy::ui::{UiScale, ui_transform::UiTransform};
use jackdaw_feathers::tokens;

use crate::bezier::{BezierEdited, bounded};

const SIZE: Vec2 = Vec2::new(crate::sheet::TRACK_COLUMN_WIDTH - 44.0, 106.0);
const ORIGIN: Vec2 = Vec2::new(18.0, 32.0);
const STEPS: usize = 48;

#[derive(Component)]
struct Plot {
    track: Entity,
    original: Vec4,
    preview: Vec4,
    dragging: Option<(PointerId, usize)>,
}

#[derive(Component, Clone, Copy)]
enum Part {
    Handle(usize),
    Guide(usize),
    Segment(usize),
    Readout,
}

pub(crate) fn plugin(app: &mut App) {
    app.add_message::<BezierEdited>()
        .add_message::<PointerInput>()
        .add_observer(drag)
        .add_observer(cancel)
        .add_observer(release)
        .add_systems(Update, (cancel_inputs, redraw).chain());
}

/// Spawn the timing editor and address completed edits to the supplied target entity.
pub fn spawn(commands: &mut Commands, parent: Entity, track: Entity, points: Vec4) {
    let plot = commands
        .spawn((
            Plot {
                track,
                original: points,
                preview: bounded(points),
                dragging: None,
            },
            Node {
                width: Val::Percent(100.0),
                height: Val::Px(SIZE.y + ORIGIN.y + 15.0),
                flex_shrink: 0.0,
                ..default()
            },
            BackgroundColor(tokens::PANEL_BG),
            ChildOf(parent),
        ))
        .id();
    commands.spawn((
        Part::Readout,
        Text::new(""),
        TextColor(tokens::TEXT_SECONDARY),
        TextFont {
            font_size: tokens::TEXT_SIZE_SM,
            ..default()
        },
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(8.),
            top: Val::Px(3.),
            ..default()
        },
        Pickable::IGNORE,
        ChildOf(plot),
    ));
    for i in 0..=4 {
        let k = i as f32 / 4.;
        for (a, b) in [
            (Vec2::new(k, 0.), Vec2::new(k, 1.)),
            (Vec2::new(0., k), Vec2::new(1., k)),
        ] {
            let (node, transform) = line(a, b, 1.);
            commands.spawn((
                node,
                transform,
                BackgroundColor(tokens::BORDER_SUBTLE),
                Pickable::IGNORE,
                ChildOf(plot),
            ));
        }
    }
    for i in 0..STEPS {
        commands.spawn((
            Part::Segment(i),
            Node::default(),
            BackgroundColor(tokens::ACCENT_BLUE),
            Pickable::IGNORE,
            ChildOf(plot),
        ));
    }
    for (i, color) in [tokens::AXIS_X_COLOR, tokens::AXIS_Y_COLOR]
        .into_iter()
        .enumerate()
    {
        commands.spawn((
            Part::Guide(i),
            Node::default(),
            BackgroundColor(color),
            Pickable::IGNORE,
            ChildOf(plot),
        ));
        commands.spawn((
            Name::new(["Bezier outgoing handle", "Bezier incoming handle"][i]),
            Part::Handle(i),
            Node::default(),
            BackgroundColor(color),
            Pickable::default(),
            ChildOf(plot),
        ));
    }
}

fn screen(p: Vec2) -> Vec2 {
    ORIGIN + SIZE * Vec2::new(p.x, 1.0 - p.y)
}

fn line(a: Vec2, b: Vec2, width: f32) -> (Node, UiTransform) {
    let (a, b) = (screen(a), screen(b));
    let d = b - a;
    let middle = (a + b) * 0.5;
    let length = d.length() + 0.7;
    (
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(middle.x - length * 0.5),
            top: Val::Px(middle.y - width * 0.5),
            width: Val::Px(length),
            height: Val::Px(width),
            ..default()
        },
        UiTransform::from_rotation(Rot2::radians(d.to_angle())),
    )
}

fn redraw(
    plots: Query<(&Plot, &Children), Changed<Plot>>,
    mut items: Query<(&Part, &mut Node, &mut UiTransform, Option<&mut Text>)>,
) {
    for (plot, children) in &plots {
        let p = plot.preview;
        let handles = [p.xy(), p.zw()];
        let curve = CubicSegment::new_bezier_easing(handles[0], handles[1]);
        for child in children {
            let Ok((part, mut node, mut transform, text)) = items.get_mut(*child) else {
                continue;
            };
            match *part {
                Part::Readout => {
                    if let Some(mut text) = text {
                        text.0 = format!(
                            "Time / progress    ({:.2}, {:.2})   ({:.2}, {:.2})",
                            p.x, p.y, p.z, p.w
                        );
                    }
                }
                Part::Handle(i) => {
                    let pos = screen(handles[i]);
                    *node = Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(pos.x - 6.),
                        top: Val::Px(pos.y - 6.),
                        width: Val::Px(12.),
                        height: Val::Px(12.),
                        border_radius: BorderRadius::all(Val::Px(6.)),
                        ..default()
                    };
                }
                Part::Guide(i) => {
                    (*node, *transform) = line([Vec2::ZERO, Vec2::ONE][i], handles[i], 1.5);
                }
                Part::Segment(i) => {
                    let point = |k: usize| curve.position(k as f32 / STEPS as f32);
                    (*node, *transform) = line(point(i), point(i + 1), 2.5);
                }
            }
        }
    }
}

fn moved(points: Vec4, handle: usize, distance: Vec2, scale: f32) -> Vec4 {
    let mut p = bounded(points);
    if !scale.is_finite() || scale <= 0.0 || !distance.is_finite() {
        return p;
    }
    let delta = distance / (SIZE * scale) * Vec2::new(1., -1.);
    p[handle * 2] += delta.x;
    p[handle * 2 + 1] += delta.y;
    bounded(p)
}

fn drag(
    mut event: On<PointerDrag>,
    parts: Query<(&Part, &ChildOf)>,
    mut plots: Query<&mut Plot>,
    scale: Res<UiScale>,
) {
    let Ok((Part::Handle(i), parent)) = parts.get(event.event_target()) else {
        return;
    };
    let Ok(mut plot) = plots.get_mut(parent.parent()) else {
        return;
    };
    if event.button == PointerButton::Primary {
        event.propagate(false);
        let owner = (event.pointer.id, *i);
        if plot.dragging.is_none() || plot.dragging == Some(owner) {
            plot.dragging = Some(owner);
            plot.preview = moved(plot.original, *i, event.distance, scale.0);
        }
    }
}

fn cancel_preview(mut plot: Mut<Plot>, pointer: PointerId) {
    if plot.dragging.is_some_and(|(id, _)| id == pointer) {
        plot.dragging = None;
        plot.preview = bounded(plot.original);
    }
}

// A canceled touch can disappear from the hover map before picking sends
// targeted events. Its raw input still identifies the owner of the preview.
fn cancel_inputs(mut inputs: MessageReader<PointerInput>, mut plots: Query<&mut Plot>) {
    for input in inputs.read() {
        if matches!(input.action, PointerAction::Cancel) {
            for plot in &mut plots {
                cancel_preview(plot, input.pointer_id);
            }
        }
    }
}

fn cancel(event: On<PointerCancel>, parts: Query<(&Part, &ChildOf)>, mut plots: Query<&mut Plot>) {
    if let Ok((Part::Handle(_), parent)) = parts.get(event.event_target())
        && let Ok(plot) = plots.get_mut(parent.parent())
    {
        cancel_preview(plot, event.pointer.id);
    }
}

fn release(
    mut event: On<PointerDragEnd>,
    parts: Query<(&Part, &ChildOf)>,
    mut plots: Query<&mut Plot>,
    scale: Res<UiScale>,
    mut edits: MessageWriter<BezierEdited>,
) {
    let Ok((Part::Handle(i), parent)) = parts.get(event.event_target()) else {
        return;
    };
    let Ok(mut plot) = plots.get_mut(parent.parent()) else {
        return;
    };
    if event.button == PointerButton::Primary {
        event.propagate(false);
        if plot.dragging != Some((event.pointer.id, *i)) {
            return;
        }
        plot.dragging = None;
        let after = moved(plot.original, *i, event.distance, scale.0);
        // Release can land at the origin without a final drag event.
        plot.preview = after;
        if after != plot.original {
            edits.write(BezierEdited {
                track: plot.track,
                before: plot.original,
                after,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_is_scaled_and_only_moves_the_chosen_handle() {
        let p = Vec4::new(0.25, 0.25, 0.75, 0.75);
        assert_eq!(moved(p, 1, SIZE * 0.5, 2.), Vec4::new(0.25, 0.25, 1.0, 0.5));
        assert_eq!(moved(p, 0, -SIZE, 1.), Vec4::new(0., 1., 0.75, 0.75));
        assert_eq!(moved(p, 0, SIZE, 0.), p);
        assert_eq!(moved(p, 1, Vec2::NAN, 1.), p);
    }
}
