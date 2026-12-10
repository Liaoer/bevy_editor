//! Graph authoring commands for a state's one-dimensional blend.
use bevy::prelude::*;
use jackdaw_animation_runtime::graph::GaitContacts;
use jackdaw_animation_runtime::{
    AnimationBlendPoint, AnimationClipRef, AnimationMotion, AnimationParameterDef,
    AnimationParameterKind,
};
use jackdaw_api::prelude::*;
use jackdaw_editor_core::status_bar::notify_error;

use crate::graph_doc::{AnimationGraphDoc, commit_graph_edit, parse_clip_ref};

#[operator(
    id = "animation.graph.set_blend_parameter",
    label = "Configure 1D Blend",
    description = "Drive the state's clip thresholds with a float parameter.",
    allows_undo = false,
    params(name(String), parameter(String))
)]
pub(crate) fn set_blend_parameter(
    params: In<OperatorParameters>,
    mut commands: Commands,
) -> Option<OperatorResult> {
    let name = params.as_str("name")?.to_owned();
    let parameter = params.as_str("parameter")?.trim().to_owned();
    commands.queue(move |world: &mut World| {
        let doc = world.resource::<AnimationGraphDoc>();
        if doc.state(&name).is_none() || parameter.is_empty() {
            return;
        }
        if doc
            .state(&name)
            .and_then(|s| s.overlay_settings())
            .is_some_and(|(_, _, weight)| weight == parameter)
        {
            notify_error(
                world,
                "Speed and overlay weight need different float parameters.",
            );
            return;
        }
        let declared = doc.def.parameters.iter().find(|p| p.name == parameter);
        if declared.is_some_and(|p| p.kind != AnimationParameterKind::Float) {
            notify_error(world, "A blend requires a float parameter.");
            return;
        }
        let create = declared.is_none();
        commit_graph_edit(world, "Configure 1D blend", |def| {
            let Some(state) = def.states.iter_mut().find(|s| s.name == name) else {
                return;
            };
            if create {
                def.parameters.push(AnimationParameterDef {
                    name: parameter.clone(),
                    kind: AnimationParameterKind::Float,
                    default: 0.0,
                });
            }
            if let AnimationMotion::SubtreeOverride {
                overlay,
                subtree,
                weight_parameter,
                ..
            } = &state.motion
            {
                state.blend_overlay = Some(jackdaw_animation_runtime::graph::BlendOverlay {
                    clip: overlay.clone(),
                    subtree: subtree.clone(),
                    weight_parameter: weight_parameter.clone(),
                });
            }
            match &mut state.motion {
                AnimationMotion::PoseGraph(_) => return,
                AnimationMotion::Clip(clip)
                | AnimationMotion::SubtreeOverride { base: clip, .. } => {
                    let points = if clip.clip.is_empty() {
                        Vec::new()
                    } else {
                        vec![AnimationBlendPoint {
                            stride_metres: 0.0,
                            contacts: None,
                            threshold: 0.0,
                            clip: clip.clone(),
                        }]
                    };
                    state.motion = AnimationMotion::Blend1d { parameter, points };
                }
                AnimationMotion::Blend2d { points, .. } => {
                    let points = points
                        .iter()
                        .enumerate()
                        .map(|(i, p)| AnimationBlendPoint {
                            threshold: i as f32,
                            clip: p.clip.clone(),
                            ..default()
                        })
                        .collect();
                    state.motion = AnimationMotion::Blend1d { parameter, points };
                }
                AnimationMotion::Blend1d {
                    parameter: current, ..
                } => *current = parameter,
            }
        });
    });
    Some(OperatorResult::Finished)
}

enum PointEdit {
    Add(AnimationClipRef),
    Set(usize, f32),
    Remove(usize),
    Stride(usize, f32),
    Contacts(usize, Option<GaitContacts>),
}

impl PointEdit {
    fn apply(self, points: &mut Vec<AnimationBlendPoint>) -> Result<(), &'static str> {
        match self {
            Self::Add(clip) => {
                let threshold = points
                    .iter()
                    .map(|p| p.threshold)
                    .max_by(f32::total_cmp)
                    .map_or(0.0, |last| last + 1.0);
                if !threshold.is_finite() || points.iter().any(|p| p.threshold == threshold) {
                    return Err("Adjust the last threshold before adding a point.");
                }
                points.push(AnimationBlendPoint {
                    stride_metres: 0.0,
                    clip,
                    threshold,
                    contacts: None,
                });
            }
            Self::Set(index, value) => {
                if !value.is_finite()
                    || points
                        .iter()
                        .enumerate()
                        .any(|(i, p)| i != index && p.threshold == value)
                {
                    return Err("Each threshold must be finite and distinct.");
                }
                points
                    .get_mut(index)
                    .ok_or("Blend point no longer exists.")?
                    .threshold = value;
            }
            Self::Contacts(index, contacts) => {
                if contacts.is_some_and(|c| !c.valid()) {
                    return Err(
                        "Use two distinct contact positions from 0% up to (excluding) 100%.",
                    );
                }
                points
                    .get_mut(index)
                    .ok_or("Blend point no longer exists.")?
                    .contacts = contacts;
            }
            Self::Stride(index, metres) => {
                if !metres.is_finite() || metres < 0.0 {
                    return Err("Stride length must be finite and non-negative.");
                }
                points
                    .get_mut(index)
                    .ok_or("Blend point no longer exists.")?
                    .stride_metres = metres;
            }
            Self::Remove(index) => {
                if index >= points.len() {
                    return Err("Blend point no longer exists.");
                }
                points.remove(index);
            }
        }
        Ok(())
    }
}

#[operator(
    id = "animation.graph.edit_blend_point",
    label = "Edit Blend Point",
    description = "Add a clip, set a threshold or remove a point from a 1D blend.",
    allows_undo = false,
    params(
        name(String),
        action(String),
        index(i64),
        clip(String),
        threshold(f64),
        metres(f64),
        left(f64),
        right(f64)
    )
)]
pub(crate) fn edit_blend_point(
    params: In<OperatorParameters>,
    mut commands: Commands,
) -> Option<OperatorResult> {
    let name = params.as_str("name")?.to_owned();
    let index = || usize::try_from(params.as_int("index")?).ok();
    let edit = match params.as_str("action")? {
        "add" => PointEdit::Add(parse_clip_ref(params.as_str("clip")?)?),
        "set" => PointEdit::Set(index()?, params.as_float("threshold")? as f32),
        "contacts" => PointEdit::Contacts(
            index()?,
            Some(GaitContacts {
                left: params.as_float("left")? as f32,
                right: params.as_float("right")? as f32,
            }),
        ),
        "clear_contacts" => PointEdit::Contacts(index()?, None),
        "stride" => PointEdit::Stride(index()?, params.as_float("metres")? as f32),
        "remove" => PointEdit::Remove(index()?),
        _ => return None,
    };
    commands.queue(move |world: &mut World| {
        let Some(AnimationMotion::Blend1d { points, .. }) = world
            .resource::<AnimationGraphDoc>()
            .state(&name)
            .map(|s| &s.motion)
        else {
            return;
        };
        let mut next = points.clone();
        if let Err(reason) = edit.apply(&mut next) {
            notify_error(world, reason);
            return;
        }
        commit_graph_edit(world, "Edit blend point", |def| {
            if let Some(state) = def.states.iter_mut().find(|s| s.name == name)
                && let AnimationMotion::Blend1d { points, .. } = &mut state.motion
            {
                *points = next;
            }
        });
    });
    Some(OperatorResult::Finished)
}
