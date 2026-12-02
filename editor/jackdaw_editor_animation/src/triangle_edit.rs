//! Document operations for a triangulated blend and a separate per-rig preview.
use crate::{
    AnimationLibrary, AnimationPanelState,
    graph_doc::{AnimationGraphDoc, commit_graph_edit, parse_clip_ref},
    graph_window::graph_preview_target,
};
use bevy::prelude::*;
use jackdaw_animation_runtime::graph::{BlendPoint2d, BlendSpace2d};
use jackdaw_animation_runtime::{
    AnimationClipRef, AnimationMotion, AnimationParameterDef, AnimationParameterKind,
    AnimationParams,
};
use jackdaw_api::prelude::*;
use jackdaw_editor_core::project::{ProjectRoot, path_within, project_assets_dir};
use jackdaw_editor_core::status_bar::notify_error;

pub(super) fn check_clip(world: &World, clip: &AnimationClipRef) -> bool {
    if let Some(project) = world.get_resource::<ProjectRoot>()
        && let Ok(file) = path_within(
            &project_assets_dir(&project.root),
            std::path::Path::new(&clip.source),
        )
        && file.is_file()
    {
        return world
            .get_resource::<AnimationLibrary>()
            .is_some_and(|l| l.clip(&clip.source, &clip.clip).is_some())
            || crate::library::read_clips(&file)
                .iter()
                .any(|c| c.name == clip.clip);
    }
    false
}

#[operator(
    id = "animation.graph.configure_triangle",
    label = "2D Blend",
    description = "Set two float axes for a triangular blend. The current clip seeds its three vertices.",
    allows_undo = false,
    params(name(String), x_parameter(String), y_parameter(String))
)]
pub(crate) fn configure_triangle(
    params: In<OperatorParameters>,
    mut commands: Commands,
) -> Option<OperatorResult> {
    let name = params.as_str("name")?.to_owned();
    let x = params.as_str("x_parameter").map(str::to_owned);
    let y = params.as_str("y_parameter").map(str::to_owned);
    commands.queue(move |world: &mut World| configure(world, &name, x.as_deref(), y.as_deref()));
    Some(OperatorResult::Finished)
}

fn configure(world: &mut World, name: &str, x: Option<&str>, y: Option<&str>) {
    let doc = world.resource::<AnimationGraphDoc>();
    let Some(state) = doc.state(name) else { return };
    let axis_name = |requested: Option<&str>, existing: Option<&str>, default_name: &str| {
        if let Some(name) = requested.or(existing) {
            return name.trim().to_owned();
        }
        let mut name = default_name.to_owned();
        while state
            .overlay_settings()
            .is_some_and(|(_, _, weight)| weight == name)
            || doc
                .def
                .parameters
                .iter()
                .any(|p| p.name == name && p.kind != AnimationParameterKind::Float)
        {
            name.push('_');
        }
        name
    };
    let (current_x, current_y) = match &state.motion {
        AnimationMotion::Blend2d {
            x_parameter,
            y_parameter,
            ..
        } => (Some(x_parameter.as_str()), Some(y_parameter.as_str())),
        _ => (None, None),
    };
    let x = axis_name(x, current_x, "blend_x");
    let y = axis_name(y, current_y, "blend_y");
    if x.is_empty()
        || y.is_empty()
        || x == y
        || doc
            .def
            .parameters
            .iter()
            .any(|p| (p.name == x || p.name == y) && p.kind != AnimationParameterKind::Float)
    {
        notify_error(world, "Choose two distinct float parameters.");
        return;
    }
    if state
        .overlay_settings()
        .is_some_and(|(_, _, weight)| x == weight || y == weight)
    {
        notify_error(
            world,
            "The overlay weight must be independent of both triangle axes.",
        );
        return;
    }
    let layer = match &state.motion {
        AnimationMotion::SubtreeOverride {
            overlay,
            subtree,
            weight_parameter,
            ..
        } => Some(jackdaw_animation_runtime::graph::BlendOverlay {
            clip: overlay.clone(),
            subtree: subtree.clone(),
            weight_parameter: weight_parameter.clone(),
        }),
        _ => state.blend_overlay.clone(),
    };
    let points = match &state.motion {
        AnimationMotion::Blend2d { points, .. } => points.clone(),
        motion => {
            let mut clips = match motion {
                AnimationMotion::Clip(c) | AnimationMotion::SubtreeOverride { base: c, .. }
                    if !c.clip.is_empty() =>
                {
                    vec![c.clone()]
                }
                AnimationMotion::Blend1d { points, .. } => {
                    points.iter().map(|p| p.clip.clone()).collect()
                }
                _ => Vec::new(),
            };
            if clips.is_empty() {
                let panel = world.resource::<AnimationPanelState>();
                if let (Some(file), Some(clip)) = (&panel.file, &panel.clip) {
                    clips.push(AnimationClipRef {
                        source: file.clone(),
                        clip: clip.clone(),
                    });
                }
            }
            if clips.is_empty() || clips.iter().any(|c| !check_clip(world, c)) {
                notify_error(
                    world,
                    "Choose an available clip from the Library to seed the triangle.",
                );
                return;
            }
            if clips.len() < 3 {
                clips.resize(3, clips[0].clone());
            }
            clips
                .into_iter()
                .enumerate()
                .map(|(i, clip)| BlendPoint2d {
                    position: Vec2::new((i % 2) as f32, (i / 2) as f32),
                    clip,
                })
                .collect()
        }
    };
    commit_graph_edit(world, "Configure 2D blend", |def| {
        for axis in [&x, &y] {
            if !def.parameters.iter().any(|p| &p.name == axis) {
                def.parameters.push(AnimationParameterDef {
                    name: axis.clone(),
                    kind: AnimationParameterKind::Float,
                    default: 0.0,
                });
            }
        }
        if let Some(state) = def.states.iter_mut().find(|s| s.name == name) {
            state.blend_overlay = layer;
            state.motion = AnimationMotion::Blend2d {
                x_parameter: x,
                y_parameter: y,
                points,
            };
        }
    });
}

#[operator(
    id = "animation.graph.edit_triangle_sample",
    label = "Edit 2D sample",
    description = "Add, remove, move or replace a sample in the 2D blend.",
    allows_undo = false,
    params(name(String), action(String), index(i64), clip(String), x(f64), y(f64))
)]
pub(crate) fn edit_triangle_sample(
    params: In<OperatorParameters>,
    mut commands: Commands,
) -> Option<OperatorResult> {
    let name = params.as_str("name")?.to_owned();
    let index = params.as_int("index").and_then(|i| usize::try_from(i).ok());
    let action = params.as_str("action").unwrap_or("set").to_owned();
    let (x, y) = (params.as_float("x"), params.as_float("y"));
    let spec = params.as_str("clip").map(str::to_owned);
    commands.queue(move |world: &mut World| {
        let Some(AnimationMotion::Blend2d { points, .. }) = world
            .resource::<AnimationGraphDoc>()
            .state(&name)
            .map(|s| &s.motion)
        else {
            return;
        };
        let mut next = points.clone();
        match action.as_str() {
            "add" => {
                let Some(clip) = spec
                    .as_deref()
                    .and_then(parse_clip_ref)
                    .filter(|c| check_clip(world, c))
                else {
                    notify_error(world, "Select an available Library clip to add a sample.");
                    return;
                };
                let position = match (x, y) {
                    (Some(x), Some(y)) => Vec2::new(x as f32, y as f32),
                    (None, None) => match BlendSpace2d::from_points(points) {
                        Ok(mesh) => mesh.insertion_point(),
                        Err(reason) => {
                            notify_error(world, reason);
                            return;
                        }
                    },
                    _ => {
                        notify_error(world, "Give both X and Y for the new sample.");
                        return;
                    }
                };
                next.push(BlendPoint2d { clip, position });
            }
            "remove" => {
                let Some(i) = index.filter(|i| *i < next.len()) else {
                    notify_error(world, "Unknown 2D sample.");
                    return;
                };
                next.remove(i);
            }
            "set" => {
                let Some(point) = index.and_then(|i| next.get_mut(i)) else {
                    notify_error(world, "Unknown 2D sample.");
                    return;
                };
                if let Some(spec) = spec {
                    let Some(clip) = parse_clip_ref(&spec).filter(|c| check_clip(world, c)) else {
                        notify_error(world, format!("Clip unavailable: {spec}"));
                        return;
                    };
                    point.clip = clip;
                }
                if let Some(x) = x {
                    point.position.x = x as f32;
                }
                if let Some(y) = y {
                    point.position.y = y as f32;
                }
            }
            _ => {
                notify_error(world, "Unknown 2D sample operation.");
                return;
            }
        }
        if let Err(why) = BlendSpace2d::from_points(&next) {
            notify_error(world, why);
            return;
        }
        commit_graph_edit(world, "Edit 2D sample", |def| {
            if let Some(state) = def.states.iter_mut().find(|s| s.name == name)
                && let AnimationMotion::Blend2d { points, .. } = &mut state.motion
            {
                *points = next;
            }
        });
    });
    Some(OperatorResult::Finished)
}

#[operator(
    id = "animation.graph.preview_triangle",
    label = "Preview 2D blend",
    description = "Set both axes on the preview rig in one operation.",
    allows_undo = false,
    params(name(String), x(f64), y(f64))
)]
pub(crate) fn preview_triangle(
    params: In<OperatorParameters>,
    mut commands: Commands,
) -> Option<OperatorResult> {
    let name = params.as_str("name")?.to_owned();
    let value = Vec2::new(params.as_float("x")? as f32, params.as_float("y")? as f32);
    commands.queue(move |world: &mut World| {
        if !value.is_finite() {
            return;
        }
        let Some(target) = graph_preview_target(world) else {
            return;
        };
        let Some(AnimationMotion::Blend2d {
            x_parameter,
            y_parameter,
            ..
        }) = world
            .resource::<AnimationGraphDoc>()
            .state(&name)
            .map(|s| &s.motion)
        else {
            return;
        };
        let axes = (x_parameter.clone(), y_parameter.clone());
        let mut entity = world.entity_mut(target);
        let mut params = entity.entry::<AnimationParams>().or_default().into_mut();
        params.set_float(axes.0, value.x);
        params.set_float(axes.1, value.y);
    });
    Some(OperatorResult::Finished)
}
