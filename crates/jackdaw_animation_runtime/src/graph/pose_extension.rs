//! Register a Rust pose operator in the game and editor apps. A registration
//! supplies the palette schema and constructs one evaluator per bound rig.
use bevy::{animation::AnimationTargetId, prelude::*};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt::Debug};

/// Type of a persisted port.
#[derive(Reflect, Serialize, Deserialize, Clone, Copy, Default, Debug, PartialEq, Eq)]
#[reflect(Default)]
pub enum PoseType {
    /// Skeletal local TRS channels.
    #[default]
    Pose,
    /// A scalar parameter.
    Float,
}
impl PoseType {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Pose => "pose",
            Self::Float => "float",
        }
    }
}
/// One stable, typed input on an extension node.
#[derive(Reflect, Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[reflect(Default)]
pub struct PosePort {
    /// Persistent input key.
    pub key: String,
    /// Input value domain.
    pub ty: PoseType,
}
/// Saved node signature. Unknown extension nodes can round-trip with their links.
#[derive(Reflect, Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[reflect(Default)]
pub struct ExtensionNode {
    /// Namespaced registration key.
    pub kind: String,
    /// Ports in the order supplied to the evaluator.
    pub inputs: Vec<PosePort>,
    /// Output value domain.
    pub output: PoseType,
    /// Provider-specific settings, interpreted by the factory.
    pub settings: String,
}
/// The type of a transform channel in a pose buffer.
#[derive(Clone, Copy, Debug)]
pub enum TrsChannel {
    /// Local translation.
    Translation,
    /// Local rotation.
    Rotation,
    /// Local scale.
    Scale,
}
/// The value held by a sampled transform property.
#[derive(Clone, Copy, Debug)]
pub enum PoseValue {
    /// Translation or scale.
    Vector(Vec3),
    /// Local orientation.
    Rotation(Quat),
}
/// One evaluated input. Missing channels remain sparse.
pub enum PoseInput<'a> {
    /// Scalar input.
    Float(f32),
    /// Pose channels, ordered as in the target slice.
    Pose(&'a [Option<PoseValue>]),
}
/// Destination for one node evaluation.
pub enum PoseOutput<'a> {
    /// Write the scalar here.
    Float(&'a mut f32),
    /// Write the pose here; all entries start empty.
    Pose(&'a mut [Option<PoseValue>]),
}
/// Per-instance compiled operator, called once per evaluation, including with fan-out.
pub trait PoseKernel: Send + Sync + Debug + 'static {
    /// Evaluate the operator for this frame.
    fn evaluate(
        &mut self,
        targets: &[(AnimationTargetId, TrsChannel)],
        inputs: &[PoseInput],
        delta_seconds: f32,
        output: PoseOutput,
    );
}
/// Descriptor installed by the provider's Bevy plugin.
pub struct PoseRegistration {
    /// User-facing palette name.
    pub label: String,
    /// Initial settings and port signature.
    pub prototype: ExtensionNode,
    /// Validate settings and construct a fresh per-rig evaluator.
    pub compile: fn(&str) -> Result<Box<dyn PoseKernel>, String>,
}
/// Runtime registry also used by the pose editor's graph-local palette.
#[derive(Resource, Default)]
pub struct PoseNodeRegistry(BTreeMap<String, PoseRegistration>);
impl PoseNodeRegistry {
    /// Register one namespaced operator. Duplicate keys are rejected.
    pub fn register(&mut self, node: PoseRegistration) -> Result<(), String> {
        let key = &node.prototype.kind;
        if key.trim().is_empty() || key.starts_with("pose.") || self.0.contains_key(key) {
            return Err(format!("Invalid or duplicate pose operator {key}"));
        }
        self.0.insert(key.clone(), node);
        Ok(())
    }
    /// Enumerate providers for a canvas.
    pub fn iter(&self) -> impl Iterator<Item = &PoseRegistration> {
        self.0.values()
    }
    /// Resolve a saved registration.
    pub fn get(&self, key: &str) -> Option<&PoseRegistration> {
        self.0.get(key)
    }
}

impl super::AnimationGraphDef {
    /// Validate provider availability and its settings before publishing a draft.
    pub fn validate_pose_providers(&self, registry: &PoseNodeRegistry) -> Result<(), String> {
        for graph in &self.pose_graphs {
            for node in &graph.nodes {
                if let super::pose::PoseNodeKind::Extension(spec) = &node.kind {
                    let prefix = format!("{} node {} ({})", graph.name, node.id, spec.kind);
                    let entry = registry
                        .get(&spec.kind)
                        .ok_or_else(|| format!("{prefix}: missing node provider"))?;
                    if entry.prototype.inputs != spec.inputs
                        || entry.prototype.output != spec.output
                    {
                        return Err(format!("{prefix}: incompatible port signature"));
                    }
                    (entry.compile)(&spec.settings).map_err(|e| format!("{prefix}: {e}"))?;
                }
            }
        }
        Ok(())
    }
}
