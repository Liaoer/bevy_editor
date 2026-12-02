//! Author one override on a clip state. Weight previews use the existing graph
//! parameter controls; only authoring operations touch the document.
use crate::{
    graph_doc::{AnimationGraphDoc, commit_graph_edit, parse_clip_ref},
    graph_window::graph_preview_target,
    triangle_edit::check_clip,
};
use bevy::prelude::*;
use bevy::ui_widgets::Activate;
use jackdaw_animation_runtime::{
    AnimationClipRef, AnimationGraphBound, AnimationGraphState, AnimationMotion,
    AnimationParameterDef, AnimationParameterKind,
};
use jackdaw_api::{op::OperatorCommandsExt as _, prelude::*};
use jackdaw_editor_core::status_bar::notify_error;
use jackdaw_feathers::{
    button::{ButtonOperatorCall, ButtonProps, ButtonSize, button},
    text_edit::{TextEditProps, TextEditValue, text_edit},
};

#[operator(
    id = "animation.graph.configure_overlay",
    label = "Configure upper-body layer",
    description = "Override a skeletal subtree on a base clip. The named float controls its weight.",
    allows_undo = false,
    params(
        name(String),
        base(String),
        overlay(String),
        subtree(String),
        parameter(String),
        remove(bool)
    )
)]
pub(crate) fn configure_overlay(
    params: In<OperatorParameters>,
    mut commands: Commands,
) -> Option<OperatorResult> {
    let name = params.as_str("name")?.to_owned();
    let fields =
        ["base", "overlay", "subtree", "parameter"].map(|k| params.as_str(k).map(str::to_owned));
    let remove = params.as_bool("remove").unwrap_or(false);
    commands.queue(move |world: &mut World| {
        if let Err(why) = configure(world, &name, fields, remove) {
            notify_error(world, why);
        }
    });
    Some(OperatorResult::Finished)
}

fn configure(
    world: &mut World,
    name: &str,
    fields: [Option<String>; 4],
    remove: bool,
) -> Result<(), String> {
    let doc = world.resource::<AnimationGraphDoc>();
    let state = doc.state(name).ok_or("Choose a graph state.")?;
    let mut base = match &state.motion {
        AnimationMotion::Clip(c) | AnimationMotion::SubtreeOverride { base: c, .. } => {
            Some(c.clone())
        }
        _ => None,
    };
    let (mut overlay, root, param) = state.overlay_settings().map_or(
        (AnimationClipRef::default(), "", "upper_weight"),
        |(clip, path, param)| (clip.clone(), path, param),
    );
    let [base_spec, over_spec, subtree, parameter] = fields;
    let settings = if remove {
        None
    } else {
        if let Some(spec) = base_spec {
            if base.is_none() {
                return Err("Edit base clips using the blend sample controls.".into());
            }
            base = Some(parse_clip_ref(&spec).ok_or("Invalid base clip reference.")?);
        }
        if let Some(spec) = over_spec {
            overlay = parse_clip_ref(&spec).ok_or("Invalid overlay clip reference.")?;
        }
        for clip in base.iter().chain(std::iter::once(&overlay)) {
            if !check_clip(world, clip) {
                return Err(format!("Clip unavailable: {}#{}", clip.source, clip.clip));
            }
        }
        let root = subtree.as_deref().unwrap_or(root).trim().to_owned();
        if root
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..")
        {
            return Err(
                "Enter a bone path below the skeleton root, for example Hips/Spine.".into(),
            );
        }
        let param = parameter.as_deref().unwrap_or(param).trim().to_owned();
        if state.motion.uses_blend_axis(&param) {
            return Err("Base axes and overlay weight need different float parameters.".into());
        }
        if param.is_empty()
            || doc
                .def
                .parameters
                .iter()
                .any(|p| p.name == param && p.kind != AnimationParameterKind::Float)
        {
            return Err("Choose a float weight parameter.".into());
        }
        if let Some(rig) = graph_preview_target(world)
            && let Some(bound) = world.get::<AnimationGraphBound>(rig)
        {
            let mut at = bound.player;
            for segment in root.split('/') {
                let mut matches = world
                    .get::<Children>(at)
                    .into_iter()
                    .flat_map(|kids| kids.iter())
                    .filter(|e| world.get::<Name>(*e).is_some_and(|n| n.as_str() == segment));
                let next = matches
                    .next()
                    .ok_or_else(|| format!("The preview skeleton has no subtree at {root}."))?;
                if matches.next().is_some() {
                    return Err(format!("Ambiguous bone path: {root}"));
                }
                at = next;
            }
        }
        Some(jackdaw_animation_runtime::graph::BlendOverlay {
            clip: overlay,
            subtree: root,
            weight_parameter: param,
        })
    };
    commit_graph_edit(world, "Edit upper-body layer", |def| {
        if let Some(layer) = &settings
            && !def
                .parameters
                .iter()
                .any(|p| p.name == layer.weight_parameter)
        {
            def.parameters.push(AnimationParameterDef {
                name: layer.weight_parameter.clone(),
                kind: AnimationParameterKind::Float,
                default: 0.0,
            });
        }
        if let Some(state) = def.states.iter_mut().find(|s| s.name == name) {
            if let Some(base) = base {
                state.motion = match settings {
                    Some(layer) => AnimationMotion::SubtreeOverride {
                        base,
                        overlay: layer.clip,
                        subtree: layer.subtree,
                        weight_parameter: layer.weight_parameter,
                    },
                    None => AnimationMotion::Clip(base),
                };
            } else {
                state.blend_overlay = settings;
            }
        }
    });
    Ok(())
}

#[derive(Component)]
struct ApplyLayer {
    state: String,
    clip: Option<String>,
    root: Entity,
    parameter: Entity,
}

#[derive(Component)]
struct LayerDiagnostic(String);

pub(super) fn controls(
    cmd: &mut Commands,
    parent: Entity,
    state: &AnimationGraphState,
    library: Option<&str>,
) {
    let (root, parameter, existing) = if let Some((_, path, weight)) = state.overlay_settings() {
        (path, weight, true)
    } else if library.is_some()
        && match &state.motion {
            AnimationMotion::Clip(clip) => !clip.clip.is_empty(),
            AnimationMotion::Blend1d { points, .. } => !points.is_empty(),
            AnimationMotion::Blend2d { points, .. } => points.len() >= 3,
            _ => false,
        }
    {
        ("", "upper_weight", false)
    } else {
        return;
    };
    let row = cmd
        .spawn((
            Node {
                width: percent(100),
                column_gap: px(5),
                align_items: AlignItems::Center,
                flex_wrap: FlexWrap::Wrap,
                ..default()
            },
            ChildOf(parent),
        ))
        .id();
    let field = |c: &mut Commands, label: &str, value: &str, placeholder: &str| {
        c.spawn((
            Name::new(format!("Layer {label} field")),
            text_edit(
                TextEditProps::default()
                    .with_label(label)
                    .with_default_value(value.to_owned())
                    .with_placeholder(placeholder),
            ),
            ChildOf(row),
        ))
        .id()
    };
    let root = field(cmd, "Bone subtree", root, "Hips/Spine");
    let parameter = field(cmd, "Layer weight", parameter, "upper_weight");
    cmd.spawn((
        button(
            ButtonProps::new(if existing {
                "Apply layer settings".to_string()
            } else {
                format!(
                    "Layer {}",
                    library
                        .unwrap_or_default()
                        .rsplit('#')
                        .next()
                        .unwrap_or_default()
                )
            })
            .with_size(ButtonSize::MD),
        ),
        Name::new("Apply subtree layer"),
        ApplyLayer {
            state: state.name.clone(),
            clip: if existing {
                None
            } else {
                library.map(str::to_owned)
            },
            root,
            parameter,
        },
        ChildOf(row),
    ));
    if existing {
        cmd.spawn((
            Name::new("Layer binding diagnostic"),
            LayerDiagnostic(state.name.clone()),
            Text::new(""),
            Node {
                display: Display::None,
                ..default()
            },
            ChildOf(parent),
        ));
        if let Some(spec) = library {
            let clip = spec.rsplit('#').next().unwrap_or(spec);
            for (field, label) in [("base", "Base"), ("overlay", "Overlay")] {
                if field == "base"
                    && matches!(
                        state.motion,
                        AnimationMotion::Blend1d { .. } | AnimationMotion::Blend2d { .. }
                    )
                {
                    continue;
                }
                cmd.spawn((
                    button(ButtonProps::new(format!("{label}: {clip}")).with_size(ButtonSize::MD)),
                    ButtonOperatorCall::new(ConfigureOverlayOp::ID)
                        .with_param("name", state.name.clone())
                        .with_param(field, spec.to_owned()),
                    ChildOf(row),
                ));
            }
        }
        cmd.spawn((
            button(ButtonProps::new("Remove layer").with_size(ButtonSize::MD)),
            ButtonOperatorCall::new(ConfigureOverlayOp::ID)
                .with_param("name", state.name.clone())
                .with_param("remove", true),
            ChildOf(row),
        ));
    }
}
fn apply(
    ev: On<Activate>,
    buttons: Query<&ApplyLayer>,
    values: Query<&TextEditValue>,
    mut cmds: Commands,
) {
    let Ok(b) = buttons.get(ev.entity) else {
        return;
    };
    let Ok([root, param]) = values.get_many([b.root, b.parameter]) else {
        return;
    };
    let mut call = cmds
        .operator(ConfigureOverlayOp::ID)
        .param("name", b.state.clone())
        .param("subtree", root.0.clone())
        .param("parameter", param.0.clone());
    if let Some(clip) = &b.clip {
        call = call.param("overlay", clip.clone());
    }
    call.call();
}
pub(super) fn plugin(app: &mut App) {
    app.add_observer(apply).add_systems(
        Update,
        sync_diagnostic.after(jackdaw_animation_runtime::AnimationSetSystems),
    );
}

fn sync_diagnostic(
    doc: Res<AnimationGraphDoc>,
    selection: Res<jackdaw_editor_core::selection::Selection>,
    rigs: Query<(Entity, &jackdaw_animation_runtime::AnimationGraphRef)>,
    bindings: Query<&AnimationGraphBound>,
    mut labels: Query<(&LayerDiagnostic, &mut Text, &mut Node)>,
) {
    if labels.is_empty() {
        return;
    }
    let bound = doc
        .path
        .as_deref()
        .and_then(|path| {
            crate::graph_window::choose_preview(rigs.iter(), selection.primary(), path)
        })
        .and_then(|rig| bindings.get(rig).ok());
    for (state, mut text, mut node) in &mut labels {
        let message = bound
            .and_then(|b| b.overlay_diagnostic(&state.0))
            .unwrap_or("");
        if text.0 != message {
            text.0 = message.to_owned();
        }
        let display = if message.is_empty() {
            Display::None
        } else {
            Display::Flex
        };
        if node.display != display {
            node.display = display;
        }
    }
}
