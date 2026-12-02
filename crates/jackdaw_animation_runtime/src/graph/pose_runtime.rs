//! Evaluate the validated DAG once per playing rig, after the native clip
//! clocks have advanced and before Bevy blends the resulting pose into the FSM.
use super::{pose::*, *};
use bevy::{
    animation::{VariableCurve, animated_field},
    curve::prelude::{Curve, Interval},
};
use std::sync::{Arc, RwLock};

use super::pose_extension::{PoseValue as Value, *};
impl Value {
    fn mix(self, other: Self, t: f32) -> Self {
        match (self, other) {
            (Self::Vector(a), Self::Vector(b)) => Self::Vector(a.lerp(b, t)),
            (Self::Rotation(a), Self::Rotation(b)) => Self::Rotation(a.slerp(b, t)),
            _ => unreachable!("one property per evaluation lane"),
        }
    }
}
type Frame = Arc<RwLock<Vec<Value>>>;

macro_rules! channel {
    ($name:ident,$value:ident,$ty:ty) => {
        #[derive(Clone, Debug, Reflect)]
        #[reflect(opaque)]
        struct $name(Frame, usize);
        impl Curve<$ty> for $name {
            fn domain(&self) -> Interval {
                Interval::EVERYWHERE
            }
            fn sample_unchecked(&self, _: f32) -> $ty {
                let Value::$value(v) = self.0.read().unwrap()[self.1] else {
                    unreachable!()
                };
                v
            }
        }
    };
}
channel!(Position, Vector, Vec3);
channel!(Orientation, Rotation, Quat);
channel!(Scale, Vector, Vec3);

#[derive(Debug)]
enum Op {
    Provider(Box<dyn PoseKernel>, Vec<PoseType>, PoseType),
    Clip(AnimationNodeIndex, Vec<Option<VariableCurve>>),
    Float(String),
    Alias(usize),
    Line(Vec<f32>),
    Plane(BlendSpace2d),
    Override {
        path: String,
        mask: Vec<bool>,
        elapsed: f32,
    },
}
#[derive(Debug)]
struct Step {
    graph: String,
    id: u32,
    applied: Option<f32>,
    op: Op,
    inputs: Vec<usize>,
    shares: Vec<f32>,
}
#[derive(Debug)]
pub(super) struct Program {
    pub(super) source_ids: Vec<AssetId<AnimationClip>>,
    channels: Vec<(bevy::animation::AnimationTargetId, TrsChannel)>,
    steps: Vec<Step>,
    rest: Vec<Value>,
    frame: Frame,
    work: Vec<Vec<Option<Value>>>,
    floats: Vec<f32>,
    output: AnimationNodeIndex,
}

pub(super) fn compile(
    state: &AnimationGraphState,
    def: &AnimationGraphDef,
    files: &HashMap<&str, &Gltf>,
    clips: &mut Assets<AnimationClip>,
    graph: &mut AnimationGraph,
    root: Entity,
    rig: &overlay::RigTargets,
    providers: &PoseNodeRegistry,
) -> Result<BoundState, String> {
    let AnimationMotion::PoseGraph(name) = &state.motion else {
        unreachable!()
    };
    let plan = PosePlan::compile(&def.pose_graphs, name)?;
    let joints = rig.all_targets(root).ok_or("ambiguous skeleton targets")?;
    let props = (
        animated_field!(Transform::translation),
        animated_field!(Transform::rotation),
        animated_field!(Transform::scale),
    );
    let mut lanes = Vec::new();
    let mut sources = HashMap::new();
    for (i, (_, node)) in plan.order.iter().enumerate() {
        if let PoseNodeKind::Clip(c) = &node.kind {
            let (h, duration) = resolve_clip(&state.name, c, files, clips)
                .ok_or_else(|| format!("Missing clip {}#{}", c.source, c.clip))?;
            let clip = clips.get(&h).ok_or("clip not loaded")?;
            for (&id, curves) in clip.curves() {
                for curve in curves {
                    let key = curve.0.evaluator_id();
                    let axis = if key == props.0.evaluator_id() {
                        0
                    } else if key == props.1.evaluator_id() {
                        1
                    } else if key == props.2.evaluator_id() {
                        2
                    } else {
                        continue;
                    };
                    if !lanes.contains(&(id, axis)) {
                        lanes.push((id, axis));
                    }
                }
            }
            sources.insert(i, (h, duration));
        }
    }
    if !lanes.iter().any(|(id, _)| joints.contains_key(id)) {
        return Err(format!("{name}: no transform curves match this rig"));
    }
    let rest: Vec<_> = lanes
        .iter()
        .map(|(id, a)| {
            let t = joints.get(id).map_or(Transform::IDENTITY, |j| j.1);
            match a {
                0 => Value::Vector(t.translation),
                1 => Value::Rotation(t.rotation),
                _ => Value::Vector(t.scale),
            }
        })
        .collect();
    let frame = Arc::new(RwLock::new(rest.clone()));
    let mut generated = AnimationClip::default();
    for (i, &(id, axis)) in lanes.iter().enumerate() {
        match axis {
            0 => generated.add_curve_to_target(
                id,
                AnimatableCurve::new(
                    animated_field!(Transform::translation),
                    Position(frame.clone(), i),
                ),
            ),
            1 => generated.add_curve_to_target(
                id,
                AnimatableCurve::new(
                    animated_field!(Transform::rotation),
                    Orientation(frame.clone(), i),
                ),
            ),
            _ => generated.add_curve_to_target(
                id,
                AnimatableCurve::new(animated_field!(Transform::scale), Scale(frame.clone(), i)),
            ),
        }
    }
    let parent = graph.add_blend(0., graph.root);
    let source_ids = sources.values().map(|(h, _)| h.id()).collect();
    let mut clocks = vec![];
    let mut steps = vec![];
    for (i, ((scope, n), inputs)) in plan.order.into_iter().zip(plan.inputs).enumerate() {
        let op = match &n.kind {
            PoseNodeKind::Extension(node) => {
                let r = providers
                    .get(&node.kind)
                    .ok_or_else(|| format!("node {}: missing extension {}", n.id, node.kind))?;
                if r.prototype.inputs != node.inputs || r.prototype.output != node.output {
                    return Err(format!("node {}: incompatible extension signature", n.id));
                }
                Op::Provider(
                    (r.compile)(&node.settings)?,
                    node.inputs.iter().map(|p| p.ty).collect(),
                    node.output,
                )
            }

            PoseNodeKind::Float(p) => {
                if !def
                    .parameters
                    .iter()
                    .any(|x| x.name == *p && x.kind == AnimationParameterKind::Float)
                {
                    return Err(format!("node {}: unknown float {p}", n.id));
                }
                Op::Float(p.clone())
            }
            PoseNodeKind::Output | PoseNodeKind::Subgraph(_) => Op::Alias(inputs[0]),
            PoseNodeKind::Clip(c) => {
                let (handle, duration) = sources.remove(&i).unwrap();
                let clip = clips.get(&handle).unwrap();
                let curves = lanes
                    .iter()
                    .map(|(id, axis)| {
                        clip.curves_for_target(*id)?
                            .iter()
                            .find(|v| {
                                v.0.evaluator_id()
                                    == match axis {
                                        0 => props.0.evaluator_id(),
                                        1 => props.1.evaluator_id(),
                                        _ => props.2.evaluator_id(),
                                    }
                            })
                            .cloned()
                    })
                    .collect();
                let node = graph.add_clip(handle, 0., parent);
                clocks.push(BoundClip {
                    source: c.source.clone(),
                    clip: c.clip.clone(),
                    duration,
                    node,
                    threshold: 0.,
                    contacts: None,
                    stride_metres: 0.,
                });
                Op::Clip(node, curves)
            }
            PoseNodeKind::Blend1d(ps) => {
                if ps.is_empty()
                    || ps.iter().any(|p| !p.position.x.is_finite())
                    || ps.windows(2).any(|p| p[0].position.x >= p[1].position.x)
                {
                    return Err(format!("node {}: 1D thresholds must increase", n.id));
                }
                Op::Line(ps.iter().map(|p| p.position.x).collect())
            }
            PoseNodeKind::Blend2d(ps) => Op::Plane(
                BlendSpace2d::from_positions(&ps.iter().map(|p| p.position).collect::<Vec<_>>())
                    .map_err(str::to_owned)?,
            ),
            PoseNodeKind::Override { subtree } => {
                let targets = rig.subtree(root, subtree);
                let mask = lanes
                    .iter()
                    .map(|(id, _)| targets.as_ref().is_some_and(|t| t.contains_key(id)))
                    .collect();
                Op::Override {
                    path: subtree.clone(),
                    mask,
                    elapsed: 0.2,
                }
            }
        };
        let shares = vec![0.; inputs.len()];
        steps.push(Step {
            graph: scope.into(),
            id: n.id,
            applied: None,
            op,
            shares,
            inputs,
        });
    }
    generated.set_duration(clocks.iter().map(|c| c.duration).fold(0., f32::max));
    let output = graph.add_clip(clips.add(generated), 1., parent);
    let program = Program {
        channels: lanes
            .iter()
            .map(|&(id, a)| {
                (
                    id,
                    match a {
                        0 => TrsChannel::Translation,
                        1 => TrsChannel::Rotation,
                        _ => TrsChannel::Scale,
                    },
                )
            })
            .collect(),
        source_ids,
        floats: vec![0.; steps.len()],
        work: vec![vec![None; lanes.len()]; steps.len()],
        steps,
        frame,
        rest,
        output,
    };
    Ok(BoundState {
        program: Some(program),
        overlay: None,
        plane: None,
        legs: [None; 2],
        gait_phase: None,
        node: parent,
        blend: true,
        parameter: String::new(),
        looped: state.looped,
        speed: state.speed,
        clips: clocks,
    })
}

impl Program {
    pub(super) fn weights(&self, graph: &str, id: u32) -> Option<Vec<f32>> {
        let s = self.steps.iter().find(|s| s.graph == graph && s.id == id)?;
        match &s.op {
            Op::Plane(_) => Some(s.shares[..s.inputs.len() - 2].to_vec()),
            Op::Line(_) => Some(s.shares[..s.inputs.len() - 1].to_vec()),
            _ => None,
        }
    }
    pub(super) fn applied(&self, graph: &str, id: u32) -> Option<f32> {
        self.steps
            .iter()
            .find(|s| s.graph == graph && s.id == id)?
            .applied
    }

    pub(super) fn missing_masks(&self) -> impl Iterator<Item = &str> {
        self.steps.iter().filter_map(|s| match &s.op {
            Op::Override { path, mask, .. } if !mask.iter().any(|b| *b) => Some(path.as_str()),
            _ => None,
        })
    }
    pub(super) fn resume(&mut self, old: &Program) {
        for (new, before) in self.steps.iter_mut().zip(&old.steps) {
            if let (
                Op::Override { mask, elapsed, .. },
                Op::Override {
                    mask: old_mask,
                    elapsed: old_elapsed,
                    ..
                },
            ) = (&mut new.op, &before.op)
                && mask.iter().any(|b| *b)
            {
                *elapsed = if old_mask.iter().any(|b| *b) {
                    *old_elapsed
                } else {
                    0.
                };
            }
        }
    }
    fn evaluate(&mut self, params: &AnimationParams, player: &AnimationPlayer, delta: f32) {
        for (i, step) in self.steps.iter_mut().enumerate() {
            let (previous, tail) = self.work.split_at_mut(i);
            let out = &mut tail[0];
            let ins = &step.inputs;
            let offset = match &mut step.op {
                Op::Provider(kernel, types, ty) => {
                    let inputs: Vec<_> = ins
                        .iter()
                        .zip(types.iter())
                        .map(|(&k, t)| match t {
                            PoseType::Float => PoseInput::Float(self.floats[k]),
                            PoseType::Pose => PoseInput::Pose(&previous[k]),
                        })
                        .collect();
                    match ty {
                        PoseType::Float => {
                            let mut v = 0.;
                            kernel.evaluate(
                                &self.channels,
                                &inputs,
                                delta,
                                PoseOutput::Float(&mut v),
                            );
                            self.floats[i] = if v.is_finite() { v } else { 0. };
                        }
                        PoseType::Pose => {
                            out.fill(None);
                            kernel.evaluate(&self.channels, &inputs, delta, PoseOutput::Pose(out));
                            for (v, rest) in out.iter_mut().zip(&self.rest) {
                                if let Some(value) = v
                                    && !matches!(
                                        (value, rest),
                                        (Value::Rotation(_), Value::Rotation(_))
                                            | (Value::Vector(_), Value::Vector(_))
                                    )
                                {
                                    *v = None;
                                }
                            }
                        }
                    }
                    continue;
                }
                Op::Float(name) => {
                    let v = params.float(name);
                    self.floats[i] = if v.is_finite() { v } else { 0. };
                    continue;
                }
                Op::Alias(idx) => {
                    out.copy_from_slice(&previous[*idx]);
                    continue;
                }
                Op::Clip(node, curves) => {
                    let Some(active) = player.animation(*node) else {
                        out.fill(None);
                        continue;
                    };
                    for ((slot, c), rest) in out.iter_mut().zip(curves).zip(&self.rest) {
                        *slot = c.as_ref().and_then(|c| {
                            let v = c.0.sample_clamped(active.seek_time());
                            match rest {
                                Value::Vector(_) => {
                                    v.downcast::<Vec3>().ok().map(|e| Value::Vector(*e))
                                }
                                Value::Rotation(_) => {
                                    v.downcast::<Quat>().ok().map(|e| Value::Rotation(*e))
                                }
                            }
                        });
                    }
                    continue;
                }
                Op::Override { mask, elapsed, .. } => {
                    *elapsed = (*elapsed + delta).min(0.2);
                    let t = *elapsed / 0.2;
                    let w = self.floats[ins[2]].clamp(0., 1.) * t * t * (3. - 2. * t);
                    step.applied = mask.iter().any(|&b| b).then_some(w);
                    for j in 0..out.len() {
                        let base = previous[ins[0]][j];
                        let over = previous[ins[1]][j];
                        out[j] = if mask[j]
                            && let Some(v) = over
                        {
                            Some(base.unwrap_or(self.rest[j]).mix(v, w))
                        } else {
                            base
                        };
                    }
                    continue;
                }
                Op::Line(xs) => {
                    let x = self.floats[ins[0]];
                    let hi = xs.partition_point(|t| *t < x);
                    step.shares.fill(0.);
                    if hi == 0 {
                        step.shares[0] = 1.;
                    } else if hi == xs.len() {
                        step.shares[hi - 1] = 1.;
                    } else {
                        let w = (x - xs[hi - 1]) / (xs[hi] - xs[hi - 1]);
                        step.shares[hi - 1] = 1. - w;
                        step.shares[hi] = w;
                    }
                    1
                }
                Op::Plane(mesh) => {
                    mesh.write_weights(
                        Vec2::new(self.floats[ins[0]], self.floats[ins[1]]),
                        &mut step.shares[..ins.len() - 2],
                    );
                    2
                }
            };
            for (j, slot) in out.iter_mut().enumerate() {
                let mut sum = 0.;
                *slot = None;
                for (&idx, &w) in ins[offset..].iter().zip(&step.shares) {
                    if w > 0.
                        && let Some(v) = previous[idx][j]
                    {
                        sum += w;
                        *slot = Some(slot.map_or(v, |a| a.mix(v, w / sum)));
                    }
                }
            }
        }
        for ((dst, src), rest) in self
            .frame
            .write()
            .unwrap()
            .iter_mut()
            .zip(self.work.last().unwrap())
            .zip(&self.rest)
        {
            *dst = src.unwrap_or(*rest);
        }
    }
}

pub(crate) fn evaluate(
    time: Res<Time>,
    rigs: Query<(&mut AnimationGraphBound, &AnimationParams)>,
    players: Query<(&AnimationPlayer, &AnimationGraphHandle)>,
) {
    for (mut bound, params) in rigs {
        let Ok((p, h)) = players.get(bound.player) else {
            continue;
        };
        if h.0 != bound.graph {
            continue;
        }
        for state in &mut bound.states {
            if p.animation(state.node).is_some()
                && let Some(program) = &mut state.program
            {
                program.evaluate(params, p, time.delta_secs());
            }
        }
    }
}

pub(super) fn start(
    program: &Program,
    player: &mut AnimationPlayer,
    speed: f32,
    repeat: RepeatAnimation,
) {
    player
        .start(program.output)
        .set_speed(speed)
        .set_repeat(repeat);
}
