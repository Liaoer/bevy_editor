use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use bevy::prelude::*;
use bevy_animation_bsn::{
    AnimationBlendPoint, AnimationClipRef, AnimationGraphDef, AnimationGraphState, AnimationMotion,
    AnimationParameterDef,
};
use jackdaw_editor_core::project::path_within;
use ron::value::RawValue;
use serde::Deserialize;

#[derive(Deserialize)]
struct Graph {
    nodes: Vec<Node>,
    edges_inverted: BTreeMap<Target, Source>,
    #[serde(default)]
    default_data: BTreeMap<Input, Data>,
    editor_metadata: Metadata,
}

#[derive(Deserialize)]
struct Node {
    id: String,
    name: String,
    inner: BTreeMap<String, Box<RawValue>>,
}

#[derive(Deserialize)]
struct Metadata {
    #[serde(default)]
    node_positions: BTreeMap<String, (f32, f32)>,
}

#[derive(Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    OutputData(String),
    OutputTime,
    NodeData(String, String),
    NodeTime(String, String),
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
enum Source {
    NodeData(String, String),
    NodeTime(String),
    InputData(Input),
}

#[derive(Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
enum Input {
    Passthrough(String),
}

#[derive(Deserialize)]
enum Data {
    F32(f32),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipSettings {
    clip: String,
    override_duration: Option<f32>,
    override_interpolation: Option<Box<RawValue>>,
    #[serde(default)]
    root_motion_mode: RootMotionMode,
    root_motion_bone: Option<Box<RawValue>>,
}

#[derive(Default, Deserialize)]
enum RootMotionMode {
    #[default]
    Disabled,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoopSettings {
    interpolation_period: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BlendSettings {
    mode: BlendMode,
    sync_mode: SyncMode,
    #[serde(default)]
    blend_primary: Primary,
    use_bone_mask: bool,
}

#[derive(Deserialize)]
enum BlendMode {
    LinearInterpolate,
}

#[derive(Deserialize)]
enum SyncMode {
    NoSync,
}

#[derive(Default, Deserialize)]
enum Primary {
    #[default]
    First,
}

#[derive(Deserialize)]
struct ClipAsset {
    source: ClipSource,
    #[serde(default)]
    event_tracks: BTreeMap<String, Box<RawValue>>,
}

#[derive(Deserialize)]
enum ClipSource {
    GltfNamed {
        path: String,
        animation_name: String,
    },
}

fn read_ron<T: serde::de::DeserializeOwned>(file: &Path) -> Result<T, String> {
    let bytes = std::fs::read(file).map_err(|err| format!("{}: {err}", file.display()))?;
    ron::de::from_bytes(&bytes).map_err(|err| format!("{}: {err}", file.display()))
}

fn settings<T: serde::de::DeserializeOwned>(value: &RawValue, kind: &str) -> Result<T, String> {
    ron::from_str(value.get_ron()).map_err(|error| format!("Unsupported {kind}: {error}"))
}

fn kind(node: &Node) -> Result<(&str, &RawValue), String> {
    if let Some((key, value)) = node.inner.first_key_value()
        && node.inner.len() == 1
        && let Some(kind) = key.strip_prefix("bevy_animation_graph::builtin_nodes::")
    {
        return Ok((kind, value));
    }
    Err(format!(
        "Unsupported upstream node {}: {:?}",
        node.id,
        node.inner.keys()
    ))
}

fn clip_ref(
    value: &RawValue,
    source_assets: &Path,
    project_assets: &Path,
) -> Result<AnimationClipRef, String> {
    let ClipSettings {
        clip,
        override_duration,
        override_interpolation,
        root_motion_mode: RootMotionMode::Disabled,
        root_motion_bone,
    } = settings(value, "ClipNode")?;
    if override_duration.is_some() || override_interpolation.is_some() || root_motion_bone.is_some()
    {
        return Err("ClipNode duration, interpolation and root-motion overrides require the upstream runtime.".into());
    }
    let descriptor = path_within(source_assets, Path::new(&clip)).map_err(|err| err.to_string())?;
    let descriptor: ClipAsset = read_ron(&descriptor)?;
    if !descriptor.event_tracks.is_empty() {
        return Err(format!("Clip {clip} has upstream event tracks."));
    }
    let ClipSource::GltfNamed {
        path,
        animation_name,
    } = descriptor.source;
    let model = path_within(project_assets, Path::new(&path)).map_err(|err| err.to_string())?;
    if !model.is_file() {
        return Err(format!(
            "Add {path} to the project's assets before importing this graph."
        ));
    }
    if animation_name.is_empty() || !path.ends_with(".glb") && !path.ends_with(".gltf") {
        return Err(format!(
            "Clip {clip} must refer to a named animation in a glTF file."
        ));
    }
    Ok(AnimationClipRef {
        source: path,
        clip: animation_name,
    })
}

fn take_pose(
    edges: &mut BTreeMap<Target, Source>,
    pose: Target,
    time: Target,
) -> Result<String, String> {
    match (edges.remove(&pose), edges.remove(&time)) {
        (Some(Source::NodeData(id, pin)), Some(Source::NodeTime(clock)))
            if pin == "pose" && id == clock =>
        {
            Ok(id)
        }
        _ => Err(format!(
            "Expected matching pose and time links for {pose:?}."
        )),
    }
}

fn take_node_pose(
    edges: &mut BTreeMap<Target, Source>,
    node: &str,
    suffix: &str,
) -> Result<String, String> {
    take_pose(
        edges,
        Target::NodeData(node.into(), format!("pose{suffix}")),
        Target::NodeTime(node.into(), format!("time{suffix}")),
    )
}

/// Translate the built-in nodes that have direct counterparts in the BSN runtime.
pub(super) fn read(
    source: &Path,
    project_assets: &Path,
    name: &str,
) -> Result<AnimationGraphDef, String> {
    let source = source.canonicalize().map_err(|err| err.to_string())?;
    let source_assets = source
        .ancestors()
        .find(|path| {
            path.file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("assets"))
        })
        .ok_or(
            "Keep the upstream graph and its clip descriptors in their original assets directory.",
        )?;
    let Graph {
        nodes,
        edges_inverted: mut edges,
        mut default_data,
        editor_metadata,
    } = read_ron(&source)?;
    let mut used = BTreeSet::new();
    let mut node = |id: &str| {
        if !used.insert(id.to_owned()) {
            return Err(format!(
                "The upstream graph reuses node {id} in multiple playback paths."
            ));
        }
        nodes
            .iter()
            .find(|node| node.id == id)
            .ok_or_else(|| format!("Missing upstream node {id}."))
    };
    let root = node(&take_pose(
        &mut edges,
        Target::OutputData("pose".into()),
        Target::OutputTime,
    )?)?;
    let (root_kind, root_value) = kind(root)?;
    let looped = root_kind == "LoopNode";
    let pose = if looped {
        let settings: LoopSettings = settings(root_value, "LoopNode")?;
        if settings.interpolation_period != 0.0 {
            return Err("LoopNode needs a zero interpolation period for BSN playback.".into());
        }
        node(&take_node_pose(&mut edges, &root.id, "")?)?
    } else {
        root
    };
    let (pose_kind, value) = kind(pose)?;
    let mut parameters = Vec::new();
    let motion = match pose_kind {
        "ClipNode" => AnimationMotion::Clip(clip_ref(value, source_assets, project_assets)?),
        "BlendNode" => {
            let BlendSettings {
                mode: BlendMode::LinearInterpolate,
                sync_mode: SyncMode::NoSync,
                blend_primary: Primary::First,
                use_bone_mask,
            } = settings(value, "BlendNode")?;
            if use_bone_mask {
                return Err("BlendNode bone masks require the upstream runtime.".into());
            }
            let Some(Source::InputData(Input::Passthrough(parameter))) =
                edges.remove(&Target::NodeData(pose.id.clone(), "factor".into()))
            else {
                return Err("Connect the BlendNode factor to a float graph input.".into());
            };
            let Some(Data::F32(value)) =
                default_data.remove(&Input::Passthrough(parameter.clone()))
            else {
                return Err(format!(
                    "Set a float default for {parameter} in the upstream graph."
                ));
            };
            if parameter.is_empty() || !(0.0..=1.0).contains(&value) {
                return Err("The blend factor must be named and have a default in [0, 1].".into());
            }
            parameters.push(AnimationParameterDef {
                name: parameter.clone(),
                default: value,
                ..default()
            });
            let mut points = Vec::new();
            for (suffix, threshold) in [("_a", 0.0), ("_b", 1.0)] {
                let input = node(&take_node_pose(&mut edges, &pose.id, suffix)?)?;
                let (input_kind, input_value) = kind(input)?;
                if input_kind != "ClipNode" {
                    return Err(format!(
                        "BlendNode {suffix} needs a ClipNode, found {input_kind}."
                    ));
                }
                points.push(AnimationBlendPoint {
                    threshold,
                    clip: clip_ref(input_value, source_assets, project_assets)?,
                    ..default()
                });
            }
            AnimationMotion::Blend1d { parameter, points }
        }
        unsupported => {
            return Err(format!(
                "Upstream node {unsupported} has no BSN import mapping."
            ));
        }
    };
    if !edges.is_empty() || used.len() != nodes.len() || !default_data.is_empty() {
        return Err("The upstream graph has additional nodes, links or inputs that BSN import cannot preserve.".into());
    }

    let entry = if pose.name.trim().is_empty() {
        name
    } else {
        &pose.name
    };
    let position = editor_metadata
        .node_positions
        .get(&pose.id)
        .copied()
        .unwrap_or_default();
    Ok(AnimationGraphDef {
        entry: entry.into(),
        parameters,
        states: vec![AnimationGraphState {
            name: entry.into(),
            position: Vec2::from(position),
            looped,
            motion,
            ..default()
        }],
        ..default()
    })
}
