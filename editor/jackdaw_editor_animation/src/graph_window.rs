//! The Graph window: the open animation graph drawn on the node canvas.
//!
//! The canvas itself comes from [`jackdaw_node_graph`]; this module hosts it,
//! puts the graph's parameters and its selected state beside it, and lights
//! whichever state the rig is actually in.

use bevy::feathers::controls::FeathersCheckbox;
use bevy::feathers::theme::ThemedText;
use bevy::prelude::*;
use bevy::ui::Checked;
use bevy::ui_widgets::{NumericValue, SliderValue, ValueChange};
use jackdaw_animation_runtime::{
    AnimationGraphPlayback, AnimationGraphRef, AnimationGraphState, AnimationMotion,
    AnimationParameterKind, AnimationParams,
};
use jackdaw_api::op::OperatorCommandsExt as _;
use jackdaw_api::prelude::*;
use jackdaw_feathers::{
    button::{ButtonOperatorCall, ButtonProps, ButtonSize, ButtonVariant, button},
    slider_row::{SliderRowProps, spawn_slider_row},
    text_edit::{TextEditCommitEvent, TextEditProps, text_edit},
    tokens,
};
use jackdaw_node_graph::{
    Connection, GraphCanvasWorld, GraphNode, GraphNodeBody, GraphNodeView, GraphSelection,
};

use crate::blend_edit::{EditBlendPointOp, SetBlendParameterOp};
use crate::graph_doc::{
    AnimationGraphDoc, GraphAnyStateNode, GraphStateNode, motion_summary, transition_summary,
};
use crate::graph_ops::{
    AnimationGraphAddParamOp, AnimationGraphAddStateOp, AnimationGraphRemoveStateOp,
    AnimationGraphSaveOp, AnimationGraphSetEntryOp, AnimationGraphSetParamOp,
    AnimationGraphSetStateOp,
};
use jackdaw_feathers::{
    number_input::{NumberEdit, NumberEdits}, options_bar::spawn_scrub_chip, slider_row::FieldKind,
};

/// Catalog id of the dock window this module builds.
pub use jackdaw_editor_core::animation_mode::GRAPH_WINDOW_ID;

/// How far a wire's annotation sits from the ends it joins.
const NODE_CENTRE: Vec2 = Vec2::new(80.0, 40.0);

/// Colour of the state the rig is in.
const RUNNING_STATE_BG: Color = Color::srgb(0.16, 0.34, 0.24);

/// Colour of a state standing still.
const IDLE_STATE_BG: Color = Color::srgb(0.14, 0.15, 0.17);

/// Colour of the annotation on a transition that is running.
const RUNNING_WIRE_BG: Color = Color::srgba(0.30, 0.65, 0.45, 0.85);

/// Colour of the annotation on a transition standing still.
const IDLE_WIRE_BG: Color = Color::srgba(0.0, 0.0, 0.0, 0.55);

/// Marker for the window's toolbar row.
#[derive(Component)]
struct GraphToolbar;

/// Marker for the window's parameter strip.
#[derive(Component)]
struct GraphParameterStrip;

/// Marker for the strip showing whichever state is selected.
#[derive(Component)]
struct GraphStateStrip;

/// Marker for the container the canvas is built into.
#[derive(Component)]
struct GraphCanvasHost;

/// Marker on everything this window spawns, so a part left with no parent when
/// the dock rebuilt the window is dropped rather than drawn over the editor.
#[derive(Component)]
struct GraphWindowPart;

/// The state name a rename field is editing.
#[derive(Component)]
struct StateNameField(String);

/// The parameter a control writes.
#[derive(Component)]
pub(super) struct ParameterControl {
    pub(super) name: String,
    kind: AnimationParameterKind,
}

/// The label drawn beside one wire.
#[derive(Component)]
struct TransitionLabel(Entity);

/// What one node's body was last filled with.
#[derive(Component)]
struct StateBodySummary(String);

/// What the graph is doing, as the canvas draws it.
#[derive(Debug, Default, PartialEq)]
pub struct GraphHighlight {
    /// The state driving the rig.
    pub state: String,
    /// The state being faded out, while a transition is still running.
    pub fading_from: Option<String>,
}

/// What a playback says the canvas should light.
pub fn highlight_of(playback: &AnimationGraphPlayback) -> GraphHighlight {
    GraphHighlight {
        state: playback.state.clone(),
        fading_from: playback
            .transition
            .as_ref()
            .filter(|transition| transition.remaining_secs > 0.0)
            .map(|transition| transition.from.clone()),
    }
}

/// The entity the open graph previews on.
///
/// The selection wins when it plays this graph, so a scene holding several
/// rigs follows the one being worked on. Use a stable fallback because swapping
/// a draft changes archetypes and can reorder the query on the next frame.
pub fn graph_preview_target(world: &mut World) -> Option<Entity> {
    let path = world.resource::<AnimationGraphDoc>().path.clone()?;
    let selected = world
        .resource::<jackdaw_editor_core::selection::Selection>()
        .primary();
    let mut playing = world.query::<(Entity, &AnimationGraphRef)>();
    choose_preview(playing.iter(world), selected, &path)
}

pub(super) fn choose_preview<'a>(
    rigs: impl Iterator<Item = (Entity, &'a AnimationGraphRef)>,
    selected: Option<Entity>,
    path: &str,
) -> Option<Entity> {
    rigs.filter(|(_, r)| r.path == path)
        .map(|(entity, _)| entity)
        .min_by_key(|&entity| (Some(entity) != selected, entity))
}

/// Builds the Graph window: a toolbar over a parameter strip, a state strip
/// and the canvas. The systems in this module fill all four.
pub fn animation_graph_window_content() -> impl Bundle {
    (
        Node {
            width: percent(100),
            height: percent(100),
            overflow: Overflow::scroll_y(),
            flex_direction: FlexDirection::Column,
            ..default()
        },
        BackgroundColor(tokens::PANEL_BG),
        bevy::ui_widgets::ScrollArea,
        children![
            (GraphToolbar, strip_node()),
            (
                GraphParameterStrip,
                Node {
                    align_items: AlignItems::FlexEnd,
                    ..strip_node()
                },
            ),
            (GraphStateStrip, strip_node()),
            (crate::pose_editor::Inspector, strip_node()),
            (
                GraphCanvasHost,
                Node {
                    width: percent(100),
                    flex_grow: 1.0,
                    min_height: px(100),
                    ..default()
                },
            ),
        ],
    )
}

fn strip_node() -> Node {
    Node {
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        column_gap: px(tokens::SPACING_SM),
        padding: UiRect::axes(px(tokens::SPACING_SM), px(tokens::SPACING_XS)),
        width: percent(100),
        flex_shrink: 0.0,
        flex_wrap: FlexWrap::Wrap,
        row_gap: px(tokens::SPACING_XS),
        ..default()
    }
}

fn despawn_children(commands: &mut Commands, children: Option<&Children>) {
    for child in children.into_iter().flatten() {
        commands.entity(*child).despawn();
    }
}

fn hint(commands: &mut Commands, parent: Entity, text: &str) {
    commands.spawn((
        GraphWindowPart,
        Text::new(text.to_string()),
        TextFont {
            font_size: tokens::TEXT_SIZE_SM,
            ..default()
        },
        TextColor(tokens::TEXT_SECONDARY),
        ChildOf(parent),
    ));
}

/// Build the canvas into the window body once a graph is open.
fn toggle_pose_inspector(
    ws: Res<crate::pose_editor::Workspace>,
    mut strips: Query<
        (&mut Node, Has<GraphStateStrip>),
        Or<(With<GraphStateStrip>, With<crate::pose_editor::Inspector>)>,
    >,
) {
    for (mut node, state) in &mut strips {
        let display = if state == ws.root.is_none() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
}
fn build_graph_canvas(
    workspace: Res<crate::pose_editor::Workspace>,
    mut commands: Commands,
    doc: Res<AnimationGraphDoc>,
    hosts: Query<(Entity, Option<&Children>), With<GraphCanvasHost>>,
    worlds: Query<&GraphCanvasWorld>,
) {
    let target = workspace.root.or(doc.graph);
    let showing = worlds.iter().any(|world| Some(world.graph) == target);
    for (host, children) in &hosts {
        match target {
            Some(graph) if !showing => {
                despawn_children(&mut commands, children);
                let canvas = commands
                    .spawn((
                        GraphWindowPart,
                        jackdaw_node_graph::canvas(graph),
                        ChildOf(host),
                    ))
                    .id();
                commands.spawn((
                    GraphWindowPart,
                    jackdaw_node_graph::canvas_world(graph),
                    ChildOf(canvas),
                ));
            }
            None if children.is_some_and(|kids| !kids.is_empty()) => {
                despawn_children(&mut commands, children);
                hint(
                    &mut commands,
                    host,
                    "No graph is open. Pick one in the Animation panel's Graph tab.",
                );
            }
            _ => {}
        }
    }
}

/// What the toolbar was last drawn for.
#[derive(PartialEq)]
struct ToolbarSignature {
    path: Option<String>,
    entry: String,
    dirty: bool,
    states: usize,
}

fn update_graph_toolbar(
    mut commands: Commands,
    doc: Res<AnimationGraphDoc>,
    bars: Query<(Entity, Option<&Children>), With<GraphToolbar>>,
    mut last: Local<Option<ToolbarSignature>>,
) {
    let signature = ToolbarSignature {
        path: doc.path.clone(),
        entry: doc.def.entry.clone(),
        dirty: doc.dirty,
        states: doc.def.states.len(),
    };
    if last.as_ref() == Some(&signature) && bars.iter().all(|(_, kids)| filled(kids)) {
        return;
    }
    *last = Some(signature);

    for (bar, children) in &bars {
        despawn_children(&mut commands, children);
        let title = match &doc.path {
            Some(path) if doc.dirty => format!("{path} (unsaved)"),
            Some(path) => path.clone(),
            None => "No graph open".to_string(),
        };
        commands.spawn((
            GraphWindowPart,
            Text::new(title),
            TextFont {
                font_size: tokens::TEXT_SIZE_SM,
                ..default()
            },
            TextColor(tokens::TEXT_SECONDARY),
            ChildOf(bar),
        ));
        if doc.path.is_none() {
            continue;
        }
        commands.spawn((
            GraphWindowPart,
            button(ButtonProps::new("Add state").with_size(ButtonSize::MD)),
            ButtonOperatorCall::new(AnimationGraphAddStateOp::ID),
            ChildOf(bar),
        ));
        commands.spawn((
            GraphWindowPart,
            button(
                ButtonProps::new("Save")
                    .with_size(ButtonSize::MD)
                    .with_variant(ButtonVariant::Default),
            ),
            ButtonOperatorCall::new(AnimationGraphSaveOp::ID),
            ChildOf(bar),
        ));
        commands.spawn((
            GraphWindowPart,
            button(ButtonProps::new("Add parameter").with_size(ButtonSize::MD)),
            ButtonOperatorCall::new(AnimationGraphAddParamOp::ID),
            ChildOf(bar),
        ));
        let entry = if doc.def.entry.is_empty() {
            "no entry state".to_string()
        } else {
            format!("entry: {}", doc.def.entry)
        };
        commands.spawn((
            GraphWindowPart,
            Text::new(entry),
            TextFont {
                font_size: tokens::TEXT_SIZE_XS,
                ..default()
            },
            TextColor(tokens::TEXT_MUTED_COLOR.into()),
            ChildOf(bar),
        ));
    }
}

fn filled(children: Option<&Children>) -> bool {
    children.is_some_and(|kids| !kids.is_empty())
}

/// What the parameter strip was last drawn for.
#[derive(PartialEq)]
struct ParameterSignature {
    path: Option<String>,
    parameters: Vec<(String, AnimationParameterKind, f32, f32, f32, bool)>,
    target: Option<(Entity, String)>,
}

fn update_parameter_strip(
    mut commands: Commands,
    doc: Res<AnimationGraphDoc>,
    selection: Res<jackdaw_editor_core::selection::Selection>,
    rigs: Query<(Entity, &AnimationGraphRef)>,
    rig_details: Query<(Option<&Name>, Option<&AnimationParams>)>,
    strips: Query<(Entity, Option<&Children>), With<GraphParameterStrip>>,
    mut last: Local<Option<ParameterSignature>>,
) {
    let target = doc
        .path
        .as_deref()
        .and_then(|path| choose_preview(rigs.iter(), selection.primary(), path));
    let details = target.and_then(|e| rig_details.get(e).ok());
    let target_label = target.map(|entity| {
        let label = details
            .and_then(|(n, _)| n)
            .map_or_else(|| format!("{entity:?}"), |n| format!("{n} ({entity:?})"));
        (entity, label)
    });
    if !doc.is_changed()
        && last.as_ref().is_some_and(|s| s.target == target_label)
        && strips.iter().all(|(_, kids)| filled(kids))
    {
        return;
    }
    let signature = ParameterSignature {
        target: target_label,
        path: doc.path.clone(),
        parameters: doc
            .def
            .parameters
            .iter()
            .map(|p| {
                let mut low = 0.0_f32.min(p.default);
                let is_layer = doc.def.states.iter().any(|s| {
                    s.overlay_settings()
                        .is_some_and(|(_, _, weight)| weight == p.name)
                });
                let mut high = if is_layer {
                    1.0
                } else {
                    p.default.abs().max(1.0) * 10.0
                };
                for state in &doc.def.states {
                    if let AnimationMotion::Blend2d {
                        x_parameter,
                        y_parameter,
                        points,
                    } = &state.motion
                    {
                        for point in points {
                            let coord = if p.name == *x_parameter {
                                point.position.x
                            } else if p.name == *y_parameter {
                                point.position.y
                            } else {
                                continue;
                            };
                            low = low.min(coord);
                            high = high.max(coord);
                        }
                    }
                    if let AnimationMotion::Blend1d { parameter, points } = &state.motion
                        && parameter == &p.name
                    {
                        for point in points {
                            low = low.min(point.threshold);
                            high = high.max(point.threshold);
                        }
                    }
                }
                (p.name.clone(), p.kind, p.default, low, high, is_layer)
            })
            .collect(),
    };
    if last.as_ref() == Some(&signature) && strips.iter().all(|(_, kids)| filled(kids)) {
        return;
    }

    for (strip, children) in &strips {
        despawn_children(&mut commands, children);
        if doc.path.is_none() {
            continue;
        }
        if doc.def.parameters.is_empty() {
            hint(
                &mut commands,
                strip,
                "This graph declares no parameters yet.",
            );
            continue;
        }
        hint(
            &mut commands,
            strip,
            &signature.target.as_ref().map_or_else(
                || "No preview rig".to_owned(),
                |(_, name)| format!("Preview: {name}"),
            ),
        );
        if target.is_some() {
            commands.spawn((
                GraphWindowPart,
                FocusPreview,
                button(ButtonProps::new("Focus").with_size(ButtonSize::MD)),
                Name::new("Focus preview rig"),
                ChildOf(strip),
            ));
        }
        for (name, kind, initial, low, high, is_layer) in &signature.parameters {
            let value = details
                .and_then(|(_, p)| p)
                .map(|p| p.float(name))
                .unwrap_or(*initial);
            let control = ParameterControl {
                name: name.clone(),
                kind: *kind,
            };
            match *kind {
                AnimationParameterKind::Trigger => {
                    commands.spawn((
                        GraphWindowPart,
                        button(ButtonProps::new(name.clone()).with_size(ButtonSize::MD)),
                        ButtonOperatorCall::new(AnimationGraphSetParamOp::ID)
                            .with_param("name", name.clone())
                            .with_param("value", 1.0),
                        ChildOf(strip),
                    ));
                }
                AnimationParameterKind::Bool => {
                    let caption = name.clone();
                    let mut checkbox = commands.spawn_scene(bsn! {
                        @FeathersCheckbox {
                            @caption: bsn! { Text(caption) ThemedText }
                        }
                    });
                    checkbox.insert((GraphWindowPart, control, ChildOf(strip)));
                    if value != 0.0 {
                        checkbox.insert(Checked);
                    }
                }
                AnimationParameterKind::Float => {
                    let row = commands
                        .spawn((
                            GraphWindowPart,
                            Node {
                                width: px(220.0),
                                ..default()
                            },
                            ChildOf(strip),
                        ))
                        .id();
                    spawn_slider_row(
                        &mut commands,
                        row,
                        SliderRowProps::new(name.clone(), value, *low..*high),
                        control,
                    );
                    if *is_layer {
                        let meter = commands
                            .spawn((
                                GraphWindowPart,
                                Node {
                                    width: px(108),
                                    height: px(20),
                                    align_items: AlignItems::Center,
                                    justify_content: JustifyContent::Center,
                                    ..default()
                                },
                                BackgroundColor(tokens::PANEL_BORDER),
                                ChildOf(strip),
                                Pickable::IGNORE,
                            ))
                            .id();
                        let fill = commands
                            .spawn((
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: px(0),
                                    bottom: px(0),
                                    width: px(0),
                                    height: px(3),
                                    ..default()
                                },
                                BackgroundColor(tokens::ACCENT_BLUE),
                                ChildOf(meter),
                                Pickable::IGNORE,
                            ))
                            .id();
                        commands.spawn((
                            AppliedWeight {
                                parameter: name.clone(),
                                meter,
                                fill,
                            },
                            Text::new(""),
                            TextFont {
                                font_size: tokens::TEXT_SIZE_SM,
                                ..default()
                            },
                            ChildOf(meter),
                            Pickable::IGNORE,
                        ));
                    }
                }
            }
        }
    }
    *last = Some(signature);
}

#[derive(Component)]
struct FocusPreview;
fn focus_preview(
    ev: On<bevy::ui_widgets::Activate>,
    buttons: Query<(), With<FocusPreview>>,
    mut cmds: Commands,
) {
    if !buttons.contains(ev.entity) {
        return;
    }
    cmds.queue(|w: &mut World| {
        if let Some(rig) = graph_preview_target(w) {
            if w.resource::<jackdaw_editor_core::selection::Selection>()
                .primary()
                != Some(rig)
            {
                jackdaw_editor_core::selection::select_only(w, rig);
            }
            let _ = w
                .operator("view.frame_selected")
                .param("fit_animated", true)
                .call();
        }
    });
}

#[derive(Component)]
struct AppliedWeight {
    parameter: String,
    meter: Entity,
    fill: Entity,
}
fn sync_applied_weight(
    doc: Res<AnimationGraphDoc>,
    selection: Res<jackdaw_editor_core::selection::Selection>,
    rigs: Query<(Entity, &AnimationGraphRef)>,
    live: Query<(
        &AnimationGraphPlayback,
        &jackdaw_animation_runtime::AnimationGraphBound,
    )>,
    players: Query<(&AnimationPlayer, &BlendGraphHandle)>,
    mut labels: Query<(&AppliedWeight, &mut Text)>,
    mut nodes: Query<&mut Node>,
) {
    if labels.is_empty() {
        return;
    }
    let current = doc
        .path
        .as_deref()
        .and_then(|path| choose_preview(rigs.iter(), selection.primary(), path))
        .and_then(|rig| live.get(rig).ok());
    for (m, mut label) in &mut labels {
        let layer = current.and_then(|(play, bound)| {
            let (_, _, param) = doc.state(&play.state)?.overlay_settings()?;
            if param != m.parameter {
                return None;
            }
            let (player, graph) = players.get(bound.player).ok()?;
            if graph.0 != bound.graph {
                return None;
            }
            Some((
                bound.overlay_weight(player, &play.state),
                bound.overlay_diagnostic(&play.state).is_some(),
            ))
        });
        let (value, caption) = match layer {
            Some((Some(v), _)) => (v, format!("Applied {v:.2}")),
            Some((None, true)) => (0., "Base only".into()),
            _ => (0., "".into()),
        };
        let display = if caption.is_empty() {
            Display::None
        } else {
            Display::Flex
        };
        if let Ok(mut n) = nodes.get_mut(m.meter)
            && n.display != display
        {
            n.display = display;
        }
        let width = percent(value * 100.);
        if let Ok(mut n) = nodes.get_mut(m.fill)
            && n.width != width
        {
            n.width = width;
        }
        if label.0 != caption {
            label.0 = caption;
        }
    }
}

/// A game or preview can change either layered parameter while the dock is open.
fn sync_layer_sliders(
    doc: Res<AnimationGraphDoc>,
    selection: Res<jackdaw_editor_core::selection::Selection>,
    rigs: Query<(Entity, &AnimationGraphRef)>,
    playback: Query<(&AnimationParams, &AnimationGraphPlayback)>,
    controls: Query<(Entity, &ParameterControl, &SliderValue)>,
    mut commands: Commands,
) {
    let Some(path) = doc.path.as_deref() else {
        return;
    };
    let Some(target) = choose_preview(rigs.iter(), selection.primary(), path) else {
        return;
    };
    let Ok((params, playing)) = playback.get(target) else {
        return;
    };
    let Some(state) = doc.state(&playing.state) else {
        return;
    };
    let graph_parameters = matches!(state.motion, AnimationMotion::PoseGraph(_));
    for (e, control, shown) in &controls {
        if graph_parameters
            || state.motion.uses_blend_axis(&control.name)
            || state
                .overlay_settings()
                .is_some_and(|(_, _, weight)| weight == control.name)
        {
            let value = params.float(&control.name);
            if value != shown.0 {
                commands.entity(e).insert(SliderValue(value));
            }
        }
    }
}

/// Write a bool parameter as its checkbox is clicked.
fn on_parameter_toggle(
    change: On<ValueChange<bool>>,
    controls: Query<&ParameterControl>,
    mut commands: Commands,
) {
    let Ok(control) = controls.get(change.source) else {
        return;
    };
    jackdaw_feathers::utils::set_marker_if_alive::<Checked>(
        &mut commands,
        change.source,
        change.value,
    );
    commands
        .operator(AnimationGraphSetParamOp::ID)
        .param("name", control.name.clone())
        .param("value", if change.value { 1.0 } else { 0.0 })
        .call();
}

/// Write a float parameter as its slider moves.
fn on_parameter_slide(
    change: On<ValueChange<f32>>,
    controls: Query<&ParameterControl>,
    mut commands: Commands,
) {
    let Ok(control) = controls.get(change.source) else {
        return;
    };
    if control.kind != AnimationParameterKind::Float {
        return;
    }
    commands
        .entity(change.source)
        .insert(SliderValue(change.value));
    commands
        .operator(AnimationGraphSetParamOp::ID)
        .param("name", control.name.clone())
        .param("value", f64::from(change.value))
        .call();
}

/// The state the canvas selection names, if it names one.
fn selected_state(selection: &GraphSelection, nodes: &Query<&GraphStateNode>) -> Option<String> {
    selection
        .entities
        .iter()
        .find_map(|entity| nodes.get(*entity).ok())
        .map(|state| state.0.clone())
}

#[derive(PartialEq)]
struct StateStripSignature {
    path: Option<String>,
    state: Option<AnimationGraphState>,
    floats: Vec<String>,
    library_clip: Option<String>,
}

#[derive(Component)]
struct BlendNumberField {
    stride: bool,
    state: String,
    index: usize,
    saved: f32,
}

#[derive(Component)]
struct ContactField {
    state: String,
    index: usize,
    contacts: jackdaw_animation_runtime::graph::GaitContacts,
    left: bool,
}

fn commit_contact(
    change: On<ValueChange<f32>>,
    fields: Query<&ContactField>,
    edits: NumberEdits,
    mut commands: Commands,
) {
    let Ok(field) = fields.get(change.source) else {
        return;
    };
    let mut contacts = field.contacts;
    let side = if field.left {
        &mut contacts.left
    } else {
        &mut contacts.right
    };
    let old = *side * 100.0;
    commands
        .entity(change.source)
        .insert(NumericValue::F32(if change.is_final {
            old
        } else {
            change.value
        }));
    if edits.read(change.source, f64::from(change.value), change.is_final) == NumberEdit::Commit
        && old != change.value {
        *side = change.value / 100.0;
        commands
            .operator(EditBlendPointOp::ID)
            .param("name", field.state.clone())
            .param("index", field.index as i64)
            .param("action", "contacts")
            .param("left", f64::from(contacts.left))
            .param("right", f64::from(contacts.right))
            .call();
    }
}

fn commit_threshold(
    change: On<ValueChange<f32>>,
    fields: Query<&BlendNumberField>,
    edits: NumberEdits,
    mut commands: Commands,
) {
    let Ok(field) = fields.get(change.source) else {
        return;
    };
    // Restore the document value until the command accepts the edit. A rejected
    // duplicate leaves the widget and the undo history where they started.
    commands
        .entity(change.source)
        .insert(NumericValue::F32(if change.is_final {
            field.saved
        } else {
            change.value
        }));
    if edits.read(change.source, f64::from(change.value), change.is_final) == NumberEdit::Commit
        && change.value != field.saved {
        commands
            .operator(EditBlendPointOp::ID)
            .param("name", field.state.clone())
            .param("action", if field.stride { "stride" } else { "set" })
            .param("index", field.index as i64)
            .param(
                if field.stride { "metres" } else { "threshold" },
                f64::from(change.value),
            )
            .call();
    }
}

fn update_state_strip(
    mut commands: Commands,
    doc: Res<AnimationGraphDoc>,
    panel: Res<crate::AnimationPanelState>,
    selection: Res<GraphSelection>,
    nodes: Query<&GraphStateNode>,
    strips: Query<(Entity, Option<&Children>), With<GraphStateStrip>>,
    mut last: Local<Option<StateStripSignature>>,
) {
    if !doc.is_changed()
        && !panel.is_changed()
        && !selection.is_changed()
        && strips.iter().all(|(_, kids)| filled(kids))
    {
        return;
    }
    let chosen = selected_state(&selection, &nodes);
    let shown = chosen.as_ref().and_then(|name| doc.state(name));
    let library_clip = match (&panel.file, &panel.clip) {
        (Some(file), Some(clip)) => Some(format!("{file}#{clip}")),
        _ => None,
    };
    let floats: Vec<_> = doc
        .def
        .parameters
        .iter()
        .filter(|p| p.kind == AnimationParameterKind::Float)
        .map(|p| p.name.clone())
        .collect();
    let signature = StateStripSignature {
        path: doc.path.clone(),
        state: shown.cloned(),
        floats: floats.clone(),
        library_clip: library_clip.clone(),
    };
    if last.as_ref() == Some(&signature) && strips.iter().all(|(_, kids)| filled(kids)) {
        return;
    }
    *last = Some(signature);

    for (strip, children) in &strips {
        despawn_children(&mut commands, children);
        let Some(state) = shown else {
            hint(&mut commands, strip, "Select a state to edit it.");
            continue;
        };
        let name = state.name.clone();
        commands.spawn((
            button(ButtonProps::new("Edit pose graph").with_size(ButtonSize::MD)),
            ButtonOperatorCall::new(crate::pose_editor::PoseEditOp::ID)
                .with_param("state", name.clone()),
            ChildOf(strip),
        ));
        let mut clip = motion_summary(&state.motion);
        if let Some(layer) = &state.blend_overlay {
            clip.push_str(&format!(" + {}", layer.clip.clip));
        }
        let looped = state.looped;
        let speed = state.speed;
        if let AnimationMotion::Blend2d {
            x_parameter,
            y_parameter,
            points,
        } = &state.motion
        {
            crate::triangle_panel::spawn(
                &mut commands,
                strip,
                &name,
                [x_parameter, y_parameter],
                points,
                library_clip.as_deref(),
            );
        }
        commands.spawn((
            GraphWindowPart,
            StateNameField(name.clone()),
            text_edit(TextEditProps::default().with_default_value(name.clone())),
            ChildOf(strip),
        ));
        hint(&mut commands, strip, &format!("{clip}, x{speed:.2}"));
        commands.spawn((
            GraphWindowPart,
            button(
                ButtonProps::new(if looped { "Looping" } else { "Once" }).with_size(ButtonSize::MD),
            ),
            ButtonOperatorCall::new(AnimationGraphSetStateOp::ID)
                .with_param("name", name.clone())
                .with_param("loop", !looped),
            ChildOf(strip),
        ));
        let action_button = |commands: &mut Commands, label: String, call: ButtonOperatorCall| {
            commands.spawn((
                GraphWindowPart,
                button(ButtonProps::new(label).with_size(ButtonSize::MD)),
                call.with_param("name", name.clone()),
                ChildOf(strip),
            ));
        };
        crate::overlay_edit::controls(&mut commands, strip, state, library_clip.as_deref());
        if !matches!(state.motion, AnimationMotion::Blend2d { .. }) {
            action_button(
                &mut commands,
                "2D Blend".into(),
                ButtonOperatorCall::new(crate::triangle_edit::ConfigureTriangleOp::ID),
            );
        }
        // The overlay slider cannot drive the base. When upgrading a single
        // layered clip it may be the only float, so offer a fresh speed axis.
        let mut choices = floats.clone();
        if let Some((_, _, weight)) = state.overlay_settings() {
            choices.retain(|axis| axis != weight);
        }
        if choices.is_empty() {
            let mut candidate = "speed".to_string();
            while doc.def.parameters.iter().any(|p| p.name == candidate) {
                candidate.push('_');
            }
            choices.push(candidate);
        }
        for parameter in choices {
            if matches!(&state.motion, AnimationMotion::Blend1d {parameter: active,..} if active == &parameter)
            {
                continue;
            }
            action_button(
                &mut commands,
                format!("1D Blend · {parameter}"),
                ButtonOperatorCall::new(SetBlendParameterOp::ID).with_param("parameter", parameter),
            );
        }
        if let AnimationMotion::Blend1d { points, .. } = &state.motion {
            for (index, point) in points.iter().enumerate() {
                spawn_scrub_chip(
                    &mut commands,
                    strip,
                    &point.clip.clip,
                    &format!("Threshold for {}#{}", point.clip.source, point.clip.clip),
                    point.threshold,
                    point.threshold.min(-10.0)..point.threshold.max(10.0),
                    FieldKind::Continuous,
                    BlendNumberField {
                        stride: false,
                        state: name.clone(),
                        index,
                        saved: point.threshold,
                    },
                );
                let configure =
                    ButtonOperatorCall::new(EditBlendPointOp::ID).with_param("index", index as i64);
                if let Some(contacts) = point.contacts {
                    spawn_scrub_chip(
                        &mut commands,
                        strip,
                        "Stride m",
                        "Metres per full stride. Set on each gait clip to use the blend parameter as ground speed (m/s). Zero uses clip timing.",
                        point.stride_metres,
                        0.0..point.stride_metres.max(10.0),
                        FieldKind::Continuous,
                        BlendNumberField {
                            stride: true,
                            state: name.clone(),
                            index,
                            saved: point.stride_metres,
                        },
                    );
                    for (left, label, value) in [
                        (true, "Left %", contacts.left),
                        (false, "Right %", contacts.right),
                    ] {
                        spawn_scrub_chip(
                            &mut commands,
                            strip,
                            label,
                            "Foot contact within the clip cycle (%)",
                            100.0 * value,
                            0.0..99.99,
                            FieldKind::Continuous,
                            ContactField {
                                state: name.clone(),
                                index,
                                contacts,
                                left,
                            },
                        );
                    }
                    action_button(
                        &mut commands,
                        format!("Unlink {} gait", point.clip.clip),
                        configure.with_param("action", "clear_contacts"),
                    );
                } else {
                    action_button(
                        &mut commands,
                        format!("Sync {} gait", point.clip.clip),
                        configure
                            .with_param("action", "contacts")
                            .with_param("left", 0.0_f64)
                            .with_param("right", 0.5_f64),
                    );
                }
                action_button(
                    &mut commands,
                    format!("Remove {}", point.clip.clip),
                    ButtonOperatorCall::new(EditBlendPointOp::ID)
                        .with_param("action", "remove")
                        .with_param("index", index as i64),
                );
            }
            if let Some(spec) = &library_clip {
                action_button(
                    &mut commands,
                    format!("Add {}", panel.clip.as_deref().unwrap_or("clip")),
                    ButtonOperatorCall::new(EditBlendPointOp::ID)
                        .with_param("action", "add")
                        .with_param("clip", spec.clone()),
                );
            } else {
                hint(
                    &mut commands,
                    strip,
                    "Select a Library clip to add a blend point.",
                );
            }
            if let Some(clip) = points.first().map(|p| &p.clip) {
                action_button(
                    &mut commands,
                    format!("Switch to single clip: {}", clip.clip),
                    ButtonOperatorCall::new(AnimationGraphSetStateOp::ID)
                        .with_param("clip", format!("{}#{}", clip.source, clip.clip)),
                );
            }
        } else if let AnimationMotion::Blend2d { points, .. } = &state.motion {
            if let Some(p) = points.first() {
                action_button(
                    &mut commands,
                    format!("Switch to single clip: {}", p.clip.clip),
                    ButtonOperatorCall::new(AnimationGraphSetStateOp::ID)
                        .with_param("clip", format!("{}#{}", p.clip.source, p.clip.clip)),
                );
            }
        } else if matches!(state.motion, AnimationMotion::Clip(_))
            && let Some(spec) = &library_clip
        {
            action_button(
                &mut commands,
                format!("Play {}", panel.clip.as_deref().unwrap_or("clip")),
                ButtonOperatorCall::new(AnimationGraphSetStateOp::ID)
                    .with_param("clip", spec.clone()),
            );
        }
        commands.spawn((
            GraphWindowPart,
            button(ButtonProps::new("Make entry").with_size(ButtonSize::MD)),
            ButtonOperatorCall::new(AnimationGraphSetEntryOp::ID).with_param("name", name.clone()),
            ChildOf(strip),
        ));
        commands.spawn((
            GraphWindowPart,
            button(
                ButtonProps::new("Remove")
                    .with_size(ButtonSize::MD)
                    .with_variant(ButtonVariant::Ghost),
            ),
            ButtonOperatorCall::new(AnimationGraphRemoveStateOp::ID).with_param("name", name),
            ChildOf(strip),
        ));
    }
}

/// Rename a state once its field is committed, rather than as it is typed:
/// a rename per keystroke would leave one undo entry per letter.
fn on_state_name_commit(
    event: On<TextEditCommitEvent>,
    fields: Query<&StateNameField>,
    mut commands: Commands,
) {
    let Ok(field) = fields.get(event.entity) else {
        return;
    };
    if event.text.is_empty() || event.text == field.0 {
        return;
    }
    commands
        .operator(AnimationGraphSetStateOp::ID)
        .param("name", field.0.clone())
        .param("rename", event.text.clone())
        .call();
}

/// Say on each node what its state plays.
fn fill_state_node_bodies(
    mut commands: Commands,
    doc: Res<AnimationGraphDoc>,
    bodies: Query<(
        Entity,
        &GraphNodeBody,
        Option<&Children>,
        Option<&StateBodySummary>,
    )>,
    states: Query<&GraphStateNode>,
    any_state: Query<(), With<GraphAnyStateNode>>,
) {
    for (body, owner, children, summary) in &bodies {
        let wanted = if any_state.contains(owner.node) {
            "every state".to_string()
        } else {
            let Ok(state) = states.get(owner.node) else {
                continue;
            };
            let Some(held) = doc.state(&state.0) else {
                continue;
            };
            let entry = if doc.def.entry == held.name {
                "entry, "
            } else {
                ""
            };
            format!(
                "{}\n{entry}{}{}, x{:.2}",
                held.name,
                motion_summary(&held.motion),
                if held.looped { ", loop" } else { "" },
                held.speed
            )
        };
        if summary.is_some_and(|summary| summary.0 == wanted) {
            continue;
        }
        despawn_children(&mut commands, children);
        commands
            .entity(body)
            .insert(StateBodySummary(wanted.clone()));
        commands.spawn((
            GraphWindowPart,
            jackdaw_node_graph::body_label(wanted),
            ChildOf(body),
        ));
    }
}

/// Draw each wire's conditions and crossfade beside it.
fn update_transition_labels(
    mut commands: Commands,
    doc: Res<AnimationGraphDoc>,
    wires: Query<(Entity, &Connection)>,
    nodes: Query<&GraphNode>,
    worlds: Query<(Entity, &GraphCanvasWorld)>,
    mut labels: Query<(Entity, &TransitionLabel, &mut Node, &mut Text)>,
) {
    let Some(graph) = doc.graph else {
        return;
    };
    let Some((canvas, _)) = worlds.iter().find(|(_, world)| world.graph == graph) else {
        return;
    };
    for (label, owner, _, _) in &labels {
        if !wires.contains(owner.0) {
            commands.entity(label).despawn();
        }
    }
    for (at, transition) in doc.def.transitions.iter().enumerate() {
        let Some(wire) = doc.wire(at) else {
            continue;
        };
        let Ok((_, connection)) = wires.get(wire) else {
            continue;
        };
        let (Ok(source), Ok(target)) = (
            nodes.get(connection.source_node),
            nodes.get(connection.target_node),
        ) else {
            continue;
        };
        let at_position = (source.position + target.position) / 2.0 + NODE_CENTRE;
        let wanted = transition_summary(transition);
        match labels.iter_mut().find(|(_, owner, _, _)| owner.0 == wire) {
            Some((_, _, mut node, mut text)) => {
                node.left = px(at_position.x);
                node.top = px(at_position.y);
                if text.0 != wanted {
                    text.0 = wanted;
                }
            }
            None => {
                commands.spawn((
                    GraphWindowPart,
                    TransitionLabel(wire),
                    Text::new(wanted),
                    TextFont {
                        font_size: tokens::TEXT_SIZE_XS,
                        ..default()
                    },
                    TextColor(tokens::TEXT_SECONDARY),
                    BackgroundColor(IDLE_WIRE_BG),
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(at_position.x),
                        top: px(at_position.y),
                        padding: UiRect::axes(px(4.0), px(1.0)),
                        ..default()
                    },
                    Pickable::IGNORE,
                    ChildOf(canvas),
                ));
            }
        }
    }
}

/// Light the state the rig is in and the transition still running.
fn light_running_state(
    doc: Res<AnimationGraphDoc>,
    selection: Res<jackdaw_editor_core::selection::Selection>,
    rigs: Query<(Entity, &AnimationGraphRef)>,
    playbacks: Query<&AnimationGraphPlayback>,
    states: Query<&GraphStateNode>,
    mut views: Query<(&GraphNodeView, &mut BackgroundColor)>,
    wires: Query<&Connection>,
    mut labels: Query<(&TransitionLabel, &mut BackgroundColor), Without<GraphNodeView>>,
) {
    let Some(path) = doc.path.clone() else {
        return;
    };
    let running = choose_preview(rigs.iter(), selection.primary(), &path)
        .and_then(|entity| playbacks.get(entity).ok())
        .map(highlight_of)
        .unwrap_or_default();
    for (view, mut background) in &mut views {
        let lit = states
            .get(view.0)
            .is_ok_and(|state| state.0 == running.state);
        let wanted = if lit { RUNNING_STATE_BG } else { IDLE_STATE_BG };
        if background.0 != wanted {
            background.0 = wanted;
        }
    }
    for (label, mut background) in &mut labels {
        let lit = wires.get(label.0).is_ok_and(|wire| {
            let from = states
                .get(wire.source_node)
                .ok()
                .map(|state| state.0.clone());
            let to = states
                .get(wire.target_node)
                .ok()
                .map(|state| state.0.clone());
            to.is_some_and(|to| to == running.state)
                && running.fading_from.is_some()
                && running.fading_from == from
        });
        let wanted = if lit { RUNNING_WIRE_BG } else { IDLE_WIRE_BG };
        if background.0 != wanted {
            background.0 = wanted;
        }
    }
}

/// Drop anything this window spawned that ended up with no parent.
fn drop_orphaned_window_parts(
    orphans: Query<Entity, (With<GraphWindowPart>, Without<ChildOf>)>,
    mut commands: Commands,
) {
    for orphan in &orphans {
        commands.entity(orphan).despawn();
    }
}

pub(super) fn plugin(app: &mut App) {
    app.add_observer(focus_preview);
    crate::pose_editor::plugin(app);
    crate::overlay_edit::plugin(app);
    crate::triangle_panel::plugin(app);
    app.init_resource::<AnimationGraphDoc>()
        .add_systems(Startup, crate::graph_doc::register_graph_node_types)
        .add_observer(on_parameter_toggle)
        .add_observer(on_parameter_slide)
        .add_observer(commit_threshold)
        .add_observer(commit_contact)
        .add_observer(on_state_name_commit)
        .add_systems(
            Update,
            (
                crate::graph_doc::read_canvas_back,
                crate::graph_doc::reconcile_canvas,
                crate::pose_editor::sync.after(jackdaw_animation_runtime::AnimationSetSystems),
                toggle_pose_inspector,
                build_graph_canvas,
                update_graph_toolbar,
                update_parameter_strip,
                sync_applied_weight.after(jackdaw_animation_runtime::AnimationSetSystems),
                sync_layer_sliders.after(jackdaw_animation_runtime::AnimationSetSystems),
                update_state_strip,
                fill_state_node_bodies,
                update_transition_labels,
                light_running_state,
                drop_orphaned_window_parts,
            )
                .chain()
                .run_if(in_state(jackdaw_editor_core::AppState::Editor)),
        );
}

#[cfg(test)]
mod tests {
    use super::*;
    use jackdaw_animation_runtime::AnimationGraphTransition;

    #[test]
    fn preview_selection_is_independent_of_archetype_order() {
        let mut world = World::new();
        let [a, b, other] = std::array::from_fn(|_| world.spawn_empty().id());
        let graph = AnimationGraphRef {
            path: "walk.bsn".into(),
            ..default()
        };
        let choose = |order: [Entity; 2], selected| {
            choose_preview(
                order.into_iter().map(|e| (e, &graph)),
                selected,
                &graph.path,
            )
        };
        assert_eq!(choose([a, b], None), choose([b, a], Some(other)));
        assert_eq!(choose([a, b], Some(b)), Some(b));
        assert_eq!(choose([b, a], Some(a)), Some(a));
    }

    #[test]
    fn the_highlight_names_the_state_the_rig_is_in() {
        let playback = AnimationGraphPlayback {
            state: "run".into(),
            since_secs: 0.2,
            transition: None,
        };
        assert_eq!(
            highlight_of(&playback),
            GraphHighlight {
                state: "run".into(),
                fading_from: None,
            }
        );
    }

    #[test]
    fn a_crossfade_still_running_lights_the_state_it_leaves() {
        let playback = AnimationGraphPlayback {
            state: "run".into(),
            since_secs: 0.05,
            transition: Some(AnimationGraphTransition {
                from: "idle".into(),
                remaining_secs: 0.1,
            }),
        };
        assert_eq!(highlight_of(&playback).fading_from.as_deref(), Some("idle"));
    }

    #[test]
    fn a_crossfade_that_has_run_out_lights_nothing_behind_it() {
        let playback = AnimationGraphPlayback {
            state: "run".into(),
            since_secs: 0.3,
            transition: Some(AnimationGraphTransition {
                from: "idle".into(),
                remaining_secs: 0.0,
            }),
        };
        assert!(highlight_of(&playback).fading_from.is_none());
    }
}
