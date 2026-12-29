//! The Graph state detail for a triangulated blend.
use crate::{
    graph_doc::AnimationGraphDoc,
    graph_window::{ParameterControl, choose_preview},
    triangle_edit::{ConfigureTriangleOp, EditTriangleSampleOp, PreviewTriangleOp},
};
use bevy::ui_widgets::{NumericValue, SliderValue, ValueChange};
use bevy::{
    math::DVec2,
    picking::events::{PointerCancel, PointerDrag, PointerDragEnd, PointerPress},
    prelude::*,
};
use jackdaw_animation_runtime::graph::{BlendPoint2d, BlendSpace2d};
use jackdaw_animation_runtime::{
    AnimationGraphBound, AnimationGraphPlayback, AnimationGraphRef, AnimationParams,
};
use jackdaw_api::{op::OperatorCommandsExt as _, prelude::*};
use jackdaw_editor_core::selection::Selection;
use jackdaw_feathers::{
    button::{ButtonOperatorCall, ButtonProps, ButtonSize, button},
    number_input::{NumberEdit, NumberEdits},
    options_bar::spawn_scrub_chip,
    slider_row::FieldKind,
    text_edit::{TextEditCommitEvent, TextEditProps, text_edit},
    tokens,
};

const INITIAL_SIZE: Vec2 = Vec2::new(300.0, 170.0);
fn label(index: usize) -> String {
    if index < 26 {
        char::from(b'A' + index as u8).to_string()
    } else {
        format!("#{}", index + 1)
    }
}

use crate::pose_curve::PoseCurve;

// Points stay in blend space. Only cursor display and preview drags cross
// between that space and the raw animation parameters.
pub(super) struct Response(Vec<(PoseCurve, PoseCurve)>);
impl Response {
    pub(super) fn new(curves: Vec<PoseCurve>) -> Self {
        Self(
            curves
                .into_iter()
                .map(|curve| {
                    // Monotone Bezier easing is inverted by exchanging the two axes.
                    let mut inverse = curve.clone();
                    inverse.handles = curve.handles.yxwz();
                    (curve, inverse)
                })
                .collect(),
        )
    }

    pub(super) fn display(&self, input: f32) -> f32 {
        self.0.iter().fold(input, |v, (curve, _)| curve.sample(v))
    }

    pub(super) fn input(&self, display: f32) -> f32 {
        self.0
            .iter()
            .rev()
            .fold(display, |v, (_, inverse)| inverse.sample(v))
    }
}

#[derive(Component)]
struct Plane {
    pose:Option<(String,u32)>,
    size: Vec2,
    clips: Vec<String>,
    state: String,
    axes: [String; 2],
    response: [Response; 2],
    saved: Vec<Vec2>,
    shown: Vec<Vec2>,
    edges: Vec<[usize; 2]>,
    low: DVec2,
    span: DVec2,
}
impl Plane {
    fn refresh_edges(&mut self) {
        self.edges = BlendSpace2d::from_positions(&self.shown)
            .map(|m| m.edges().to_vec())
            .unwrap_or_default();
    }

    fn pixel(&self, point: Vec2) -> Vec2 {
        let norm = ((point.as_dvec2() - self.low) / self.span).as_vec2();
        Vec2::new(norm.x, 1.0 - norm.y) * self.size
    }
    fn value(&self, pixel: Vec2) -> Vec2 {
        let norm = (pixel / self.size).clamp(Vec2::ZERO, Vec2::ONE);
        (self.low + self.span * Vec2::new(norm.x, 1.0 - norm.y).as_dvec2()).as_vec2()
    }
}

#[derive(Component)]
struct Vertex {
    pad: Entity,
    index: usize,
}
#[derive(Component)]
struct Edge {
    pad: Entity,
    index: usize,
}
#[derive(Component)]
struct Cursor(Entity);
#[derive(Component)]
struct VertexCaption {
    pad: Entity,
    index: usize,
}
#[derive(Component)]
struct SampleDetails {
    pad: Entity,
    index: usize,
}
#[derive(Resource, Default)]
struct SelectedSample {
    path: Option<String>,
    state: String,
    index: usize,
}
fn select_sample(
    ev: On<PointerPress>,
    vertices: Query<&Vertex>,
    pads: Query<&Plane>,
    doc: Res<AnimationGraphDoc>,
    mut choice: ResMut<SelectedSample>,
) {
    if ev.button == PointerButton::Primary
        && let Ok(v) = vertices.get(ev.entity)
        && let Ok(p) = pads.get(v.pad)
    {
        *choice = SelectedSample {
            path: doc.path.clone(),
            state: p.state.clone(),
            index: v.index,
        };
    }
}
fn layout(
    mut pads: Query<(&mut Plane, &ComputedNode)>,
    doc: Res<AnimationGraphDoc>,
    choice: Res<SelectedSample>,
    mut rows: Query<(&SampleDetails, &mut Node)>,
) {
    for (mut p, n) in &mut pads {
        let size = n.size() * n.inverse_scale_factor();
        if size.min_element() > 0. && p.size != size {
            p.size = size;
        }
    }
    for (row, mut node) in &mut rows {
        let Ok((p, _)) = pads.get(row.pad) else {
            continue;
        };
        let index = if choice.path == doc.path && choice.state == p.state {
            choice.index.min(p.saved.len() - 1)
        } else {
            0
        };
        let display = if index == row.index {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
}
#[derive(Component)]
struct Readout(Entity);
#[derive(Component)]
struct Axis {
    state: String,
    key: &'static str,
}
#[derive(Component)]
struct Coordinate {
    state: String,
    index: usize,
    key: &'static str,
    saved: f32,
}

fn text(commands: &mut Commands, parent: Entity, label: impl Into<String>) -> Entity {
    commands
        .spawn((
            Text::new(label.into()),
            TextFont {
                font_size: tokens::TEXT_SIZE_SM,
                ..default()
            },
            TextColor(tokens::TEXT_SECONDARY),
            ChildOf(parent),
            Pickable::IGNORE,
        ))
        .id()
}
fn mark(position: Vec2, size: Vec2) -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: px(position.x - size.x / 2.0),
        top: px(position.y - size.y / 2.0),
        width: px(size.x),
        height: px(size.y),
        align_items: AlignItems::Center,
        justify_content: JustifyContent::Center,
        ..default()
    }
}
fn place(node: &mut Node, center: Vec2, extent: Vec2) {
    let left = px(center.x - extent.x / 2.0);
    let top = px(center.y - extent.y / 2.0);
    if node.left != left {
        node.left = left;
    }
    if node.top != top {
        node.top = top;
    }
}

pub(super) fn spawn(
    cmd: &mut Commands,
    parent: Entity,
    state: &str,
    axes: [&String; 2],
    points: &[BlendPoint2d],
    library: Option<&str>,
) {
    spawn_pad(
        cmd,
        parent,
        state,
        axes.map(|key| (key, Vec::new())),
        points,
        library,
        None,
    );
}

pub(super) fn spawn_pad(
    cmd: &mut Commands,
    parent: Entity,
    state: &str,
    bindings: [(&String, Vec<PoseCurve>); 2],
    points: &[BlendPoint2d],
    library: Option<&str>,
    pose: Option<(String, u32)>,
) {
    let axes = bindings.each_ref().map(|b| b.0);
    let node_inspector=pose.is_some();
    let mesh = match BlendSpace2d::from_points(points) {
        Ok(mesh) => mesh,
        Err(reason) => {
            text(cmd, parent, reason);
            return;
        }
    };
    let saved: Vec<_> = points.iter().map(|p| p.position).collect();
    let min = saved
        .iter()
        .fold(DVec2::splat(f64::INFINITY), |v, p| v.min(p.as_dvec2()));
    let max = saved
        .iter()
        .fold(DVec2::splat(f64::NEG_INFINITY), |v, p| v.max(p.as_dvec2()));
    let padding = (max - min) * 0.2;
    let plane = Plane {
        pose,
        size: INITIAL_SIZE,
        clips: points.iter().map(|p| p.clip.clip.clone()).collect(),
        state: state.into(),
        axes: axes.map(Clone::clone),
        response: bindings.map(|(_, curves)| Response::new(curves)),
        saved: saved.clone(),
        shown: saved,
        edges: mesh.edges().to_vec(),
        low: min - padding,
        span: max - min + 2.0 * padding,
    };
    let parent = cmd
        .spawn((
            Node {
                width: percent(100),
                align_items: AlignItems::Start,
                flex_wrap: FlexWrap::Wrap,
                column_gap: px(8.0),
                row_gap: px(3.0),
                ..default()
            },
            ChildOf(parent),
        ))
        .id();
    let pad = cmd
        .spawn((
            Name::new("2D blend field"),
            Node {
                width: percent(56),
                min_width: px(180),
                max_width: px(640),
                height: px(INITIAL_SIZE.y),
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(tokens::PANEL_BORDER),
            Pickable::default(),
            ChildOf(parent),
        ))
        .id();
    // The convex hull can change while dragging. A planar triangulation
    // uses at most 3n - 6 edges. Spare edge widgets stay hidden.
    for i in 0..3 * points.len() - 6 {
        cmd.spawn((
            Edge { pad, index: i },
            mark(Vec2::ZERO, Vec2::ZERO),
            UiTransform::default(),
            BackgroundColor(tokens::TEXT_SECONDARY),
            Pickable::IGNORE,
            ChildOf(pad),
        ));
    }
    for (i, &point) in plane.saved.iter().enumerate() {
        let handle = cmd
            .spawn((
                Name::new(format!("Blend vertex {}", label(i))),
                Vertex { pad, index: i },
                mark(plane.pixel(point), Vec2::splat(18.0)),
                BackgroundColor(tokens::ACCENT_BLUE),
                Pickable::default(),
                ChildOf(pad),
            ))
            .id();
        text(cmd, handle, label(i));
        let caption = text(cmd, handle, "");
        cmd.entity(caption).insert((
            VertexCaption { pad, index: i },
            Node {
                position_type: PositionType::Absolute,
                top: px(17),
                ..default()
            },
            TextLayout::default().with_no_wrap(),
            BackgroundColor(tokens::PANEL_BORDER),
        ));
    }
    cmd.spawn((
        Cursor(pad),
        mark(Vec2::ZERO, Vec2::splat(7.0)),
        BackgroundColor(tokens::ACCENT_YELLOW),
        Pickable::IGNORE,
        ChildOf(pad),
    ));
    cmd.entity(pad).insert(plane);
    let details = cmd
        .spawn((
            Node {
                flex_direction: FlexDirection::Column,
                row_gap: px(2),
                ..default()
            },
            ChildOf(parent),
        ))
        .id();
    let readout = text(cmd, details, "");
    cmd.entity(readout).insert(Readout(pad));
    if node_inspector {return;}
    let axes_row = cmd
        .spawn((
            Node {
                align_items: AlignItems::Center,
                column_gap: px(3),
                ..default()
            },
            ChildOf(details),
        ))
        .id();
    for (axis, key, value) in [("X", "x_parameter", axes[0]), ("Y", "y_parameter", axes[1])] {
        cmd.spawn((
            Axis {
                state: state.into(),
                key,
            },
            text_edit(
                TextEditProps::default()
                    .with_label(axis)
                    .with_default_value(value.clone()),
            ),
            ChildOf(axes_row),
        ));
    }
    for (index, p) in points.iter().enumerate() {
        let row = cmd
            .spawn((
                Node {
                    align_items: AlignItems::Center,
                    column_gap: px(3),
                    ..default()
                },
                ChildOf(details),
            ))
            .id();
        cmd.entity(row).insert(SampleDetails { pad, index });
        text(cmd, row, format!("{}  {}", label(index), p.clip.clip));
        for (key, value) in [("x", p.position.x), ("y", p.position.y)] {
            spawn_scrub_chip(
                cmd,
                row,
                key,
                "Sample coordinate",
                value,
                value.min(-1.0)..value.max(1.0),
                FieldKind::Continuous,
                Coordinate {
                    state: state.into(),
                    index,
                    key,
                    saved: value,
                },
            );
        }
        if points.len() > 3 {
            cmd.spawn((
                button(
                    ButtonProps::new(format!("Remove {}", label(index))).with_size(ButtonSize::MD),
                ),
                ButtonOperatorCall::new(EditTriangleSampleOp::ID)
                    .with_param("name", state.to_owned())
                    .with_param("action", "remove")
                    .with_param("index", index as i64),
                ChildOf(row),
            ));
        }
        if let Some(spec) = library {
            cmd.spawn((
                button(
                    ButtonProps::new(format!("Use {}", spec.rsplit('#').next().unwrap_or(spec)))
                        .with_size(ButtonSize::MD),
                ),
                ButtonOperatorCall::new(EditTriangleSampleOp::ID)
                    .with_param("name", state.to_owned())
                    .with_param("index", index as i64)
                    .with_param("clip", spec.to_owned()),
                ChildOf(row),
            ));
        }
    }
    if let Some(spec) = library {
        cmd.spawn((
            button(
                ButtonProps::new(format!(
                    "Add {} as sample",
                    spec.rsplit('#').next().unwrap_or(spec)
                ))
                .with_size(ButtonSize::MD),
            ),
            ButtonOperatorCall::new(EditTriangleSampleOp::ID)
                .with_param("name", state.to_owned())
                .with_param("action", "add")
                .with_param("clip", spec.to_owned()),
            ChildOf(details),
        ));
    } else {
        text(cmd, details, "Choose a Library clip to add a sample.");
    }
    text(
        cmd,
        details,
        "Drag a vertex to edit · drag the field to preview",
    );
}

fn axis_commit(e: On<TextEditCommitEvent>, q: Query<&Axis>, mut cmd: Commands) {
    if let Ok(a) = q.get(e.entity) {
        cmd.operator(ConfigureTriangleOp::ID)
            .param("name", a.state.clone())
            .param(a.key, e.text.clone())
            .call();
    }
}
fn coordinate_commit(
    e: On<ValueChange<f32>>,
    q: Query<&Coordinate>,
    edits: NumberEdits,
    mut cmd: Commands,
) {
    if let Ok(c) = q.get(e.source) {
        cmd.entity(e.source)
            .insert(NumericValue::F32(if e.is_final {
                c.saved
            } else {
                e.value
            }));
        if edits.read(e.source, f64::from(e.value), e.is_final) == NumberEdit::Commit
            && c.saved != e.value
        {
            cmd.operator(EditTriangleSampleOp::ID)
                .param("name", c.state.clone())
                .param("index", c.index as i64)
                .param(c.key, f64::from(e.value))
                .call();
        }
    }
}

type PadInfo<'a> = (
    &'a Plane,
    &'a ComputedNode,
    &'a UiGlobalTransform,
    &'a ComputedUiRenderTargetInfo,
);
fn preview_at(pad: PadInfo<'_>, position: Vec2, scale: f32, cmd: &mut Commands) {
    let (p, node, transform, info) = pad;
    if let Some(norm) = node.normalize_point(*transform, position * info.scale_factor() / scale) {
        let pixel = (norm + Vec2::splat(0.5)) * p.size;
        // Land exactly on the vertex when pointer/layout conversion differs
        // by a fraction of a pixel on a scaled display.
        let value = p
            .shown
            .iter()
            .copied()
            .map(|point| (p.pixel(point).distance_squared(pixel), point))
            .filter(|(d, _)| *d <= 0.25 * 0.25)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map_or_else(|| p.value(pixel), |(_, point)| point);
        if p.pose.is_some() {
            for (i, axis) in p.axes.iter().enumerate() {
                cmd.operator("animation.graph.set_param")
                    .param("name", axis.clone())
                    .param("value", f64::from(p.response[i].input(value[i])))
                    .call();
            }
            return;
        }
        cmd.operator(PreviewTriangleOp::ID)
            .param("name", p.state.clone())
            .param("x", f64::from(value.x))
            .param("y", f64::from(value.y))
            .call();
    }
}
fn press(ev: On<PointerPress>, pads: Query<PadInfo>, scale: Res<UiScale>, mut cmd: Commands) {
    if ev.button == PointerButton::Primary
        && let Ok(pad) = pads.get(ev.entity)
    {
        preview_at(pad, ev.pointer.position, scale.0, &mut cmd);
    }
}
fn drag(
    ev: On<PointerDrag>,
    vertices: Query<&Vertex>,
    mut pads: Query<(
        &mut Plane,
        &ComputedNode,
        &UiGlobalTransform,
        &ComputedUiRenderTargetInfo,
    )>,
    scale: Res<UiScale>,
    mut cmd: Commands,
) {
    if ev.button != PointerButton::Primary {
        return;
    }
    if let Ok(v) = vertices.get(ev.entity)
        && let Ok((mut p, node, _, _)) = pads.get_mut(v.pad)
    {
        let logical = node.size() * node.inverse_scale_factor();
        if logical.min_element() > 0.0 {
            let value = p.value(p.pixel(p.saved[v.index]) + ev.distance / logical * p.size);
            p.shown[v.index] = value;
            p.refresh_edges();
        }
    } else if let Ok((p, n, t, i)) = pads.get(ev.entity) {
        preview_at((p, n, t, i), ev.pointer.position, scale.0, &mut cmd);
    }
}
fn finish(
    ev: On<PointerDragEnd>,
    vertices: Query<&Vertex>,
    mut pads: Query<(
        &mut Plane,
        &ComputedNode,
        &UiGlobalTransform,
        &ComputedUiRenderTargetInfo,
    )>,
    scale: Res<UiScale>,
    mut cmd: Commands,
) {
    if ev.button != PointerButton::Primary {
        return;
    }
    let Ok(v) = vertices.get(ev.entity) else {
        if let Ok((p, n, t, i)) = pads.get(ev.entity) {
            preview_at((p, n, t, i), ev.pointer.position, scale.0, &mut cmd);
        }
        return;
    };
    let Ok((mut p, node, ..)) = pads.get_mut(v.pad) else {
        return;
    };
    let logical = node.size() * node.inverse_scale_factor();
    if logical.min_element() <= 0.0 {
        return;
    }
    let value = p.value(p.pixel(p.saved[v.index]) + ev.distance / logical * p.size);
    p.shown = p.saved.clone();
    p.refresh_edges();
    if ev.distance != Vec2::ZERO {
        if let Some((graph,id))=p.pose.clone(){
            let index=v.index;cmd.queue(move|world:&mut World|{
                super::graph_doc::commit_graph_edit(world,"Move pose sample",|def| {
                    if let Some(node)=def.pose_graphs.iter_mut().find(|g|g.name==graph).and_then(|g|g.nodes.iter_mut().find(|n|n.id==id))
                        && let jackdaw_animation_runtime::graph::pose::PoseNodeKind::Blend2d(points)=&mut node.kind
                        && let Some(point)=points.get_mut(index){point.position=value;}
                });
            });return;
        }
        cmd.operator(EditTriangleSampleOp::ID)
            .param("name", p.state.clone())
            .param("index", v.index as i64)
            .param("x", f64::from(value.x))
            .param("y", f64::from(value.y))
            .call();
    }
}
fn cancel(ev: On<PointerCancel>, vertices: Query<&Vertex>, mut pads: Query<&mut Plane>) {
    if let Ok(v) = vertices.get(ev.entity)
        && let Ok(mut p) = pads.get_mut(v.pad)
    {
        p.shown = p.saved.clone();
        p.refresh_edges();
    }
}
fn draw_geometry(
    pads: Query<&Plane, Changed<Plane>>,
    mut vertices: Query<(&Vertex, &mut Node), Without<Edge>>,
    mut edges: Query<(&Edge, &mut Node, &mut UiTransform)>,
) {
    for (v, mut node) in &mut vertices {
        if let Ok(p) = pads.get(v.pad) {
            place(&mut node, p.pixel(p.shown[v.index]), Vec2::splat(18.0));
        }
    }
    for (e, mut node, mut transform) in &mut edges {
        if let Ok(p) = pads.get(e.pad) {
            let Some(&[i, j]) = p.edges.get(e.index) else {
                node.display = Display::None;
                continue;
            };
            node.display = Display::Flex;
            let a = p.pixel(p.shown[i]);
            let b = p.pixel(p.shown[j]);
            let span = b - a;
            let extent = Vec2::new(span.length(), 1.5);
            place(&mut node, (a + b) * 0.5, extent);
            node.width = px(extent.x);
            node.height = px(extent.y);
            transform.rotation = Rot2::radians(span.y.atan2(span.x));
        }
    }
}
fn live(
    pads: Query<&Plane>,
    doc: Res<AnimationGraphDoc>,
    selection: Res<Selection>,
    rigs: Query<(Entity, &AnimationGraphRef)>,
    data: Query<(
        &AnimationParams,
        &AnimationGraphPlayback,
        &AnimationGraphBound,
    )>,
    players: Query<(&AnimationPlayer, &BlendGraphHandle)>,
    sliders: Query<(Entity, &ParameterControl, &SliderValue)>,
    mut commands: Commands,
    mut cursors: Query<(&Cursor, &mut Node)>,
    mut labels: Query<(&Readout, &mut Text), Without<VertexCaption>>,
    mut captions: Query<(&VertexCaption, &mut Text, &mut Node), Without<Cursor>>,
) {
    if pads.is_empty() {
        return;
    }
    let rig = doc
        .path
        .as_deref()
        .and_then(|path| choose_preview(rigs.iter(), selection.primary(), path))
        .and_then(|e| data.get(e).ok());
    if let Some((params, ..)) = rig {
        for (entity, control, shown) in &sliders {
            if pads.iter().any(|p| p.axes.contains(&control.name)) {
                let value = params.float(&control.name);
                if shown.0 != value {
                    commands.entity(entity).insert(SliderValue(value));
                }
            }
        }
    }
    for (c, mut node) in &mut cursors {
        let Ok(p) = pads.get(c.0) else { continue };
        if let Some((params, ..)) = rig {
            let xy = Vec2::new(
                p.response[0].display(params.float(&p.axes[0])),
                p.response[1].display(params.float(&p.axes[1])),
            );
            place(
                &mut node,
                p.pixel(xy).clamp(Vec2::ZERO, p.size),
                Vec2::splat(7.0),
            );
            node.display = Display::Flex;
        } else {
            node.display = Display::None;
        }
    }
    for (r, mut text) in &mut labels {
        let Ok(p) = pads.get(r.0) else { continue };
        let weights = rig.and_then(|(_, play, bound)| {
            let (player, handle) = players.get(bound.player).ok()?;
            if play.state != p.state || handle.0 != bound.graph {
                return None;
            }
            if let Some((g,id))=&p.pose{bound.pose_weights(player,&p.state,g,*id)}else{bound.sample_weights_2d(player, &p.state)}
        });
        for (c, mut caption, mut node) in &mut captions {
            if c.pad != r.0 {
                continue;
            }
            let w = weights
                .as_ref()
                .and_then(|ws| ws.get(c.index))
                .copied()
                .unwrap_or_default();
            let visible = (!doc.dirty || p.pose.is_some()) && w > 0.;
            let display = if visible {
                Display::Flex
            } else {
                Display::None
            };
            if node.display != display {
                node.display = display;
            }
            if visible {
                let share = if w == 1.0 {
                    "100%".to_owned()
                } else if w < 0.001 {
                    "<0.1%".to_owned()
                } else {
                    format!("{:.1}%", w * 100.)
                };
                let message = format!("{} {share}", p.clips[c.index]);
                if caption.0 != message {
                    caption.0 = message;
                }
                let (left, right) = if p.pixel(p.shown[c.index]).x > p.size.x * 0.5 {
                    (Val::Auto, px(0))
                } else {
                    (px(0), Val::Auto)
                };
                if node.left != left || node.right != right {
                    node.left = left;
                    node.right = right;
                }
            }
        }
        let message = if doc.dirty && p.pose.is_none() {
            "Save to preview edited samples".to_owned()
        } else if let Some(weights) = weights {
            weights
                .iter()
                .enumerate()
                .filter(|(_, w)| weights.len() == 3 || **w > 0.0)
                .map(|(i, w)| format!("{} {:.1}%", label(i), 100.0 * w))
                .collect::<Vec<_>>()
                .join("   ")
        } else {
            "No rig playing this state".to_owned()
        };
        if text.0 != message {
            text.0 = message;
        }
    }
}
pub(super) fn plugin(app: &mut App) {
    app.init_resource::<SelectedSample>()
        .add_observer(select_sample)
        .add_observer(press)
        .add_observer(drag)
        .add_observer(finish)
        .add_observer(cancel)
        .add_observer(axis_commit)
        .add_observer(coordinate_commit)
        .add_systems(
            Update,
            (
                layout,
                draw_geometry,
                live.after(jackdaw_animation_runtime::AnimationSetSystems),
            )
                .chain()
                .run_if(in_state(jackdaw_editor_core::AppState::Editor)),
        );
}
