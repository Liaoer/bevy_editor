//! Compile a skeletal override into disjoint native animation curves. The
//! unmodified channels always run at base time and full weight. Only the
//! channels in the mask mix two leaf poses during playback.
use super::*;
use bevy::animation::{AnimatedBy, AnimationTargetId, animated_field};
use bevy::curve::prelude::{ConstantCurve, Interval};
use bevy::ecs::system::SystemParam;

#[derive(Debug)]
pub(super) struct BoundOverlay {
    pub(super) available: bool,
    recovery_elapsed: f32,
    neutral_channels: Vec<(Entity, NeutralChannel)>,
    pub(super) inputs: Vec<AssetId<AnimationClip>>,
    pub(super) blend: Option<UpperBlend>,
    pub(super) base: AnimationNodeIndex,
    pub(super) overlay: AnimationNodeIndex,
}

#[derive(Debug)]
pub(super) struct UpperBlend {
    pub(super) weight_parameter: String,
    pub(super) samples: Vec<AnimationNodeIndex>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NeutralChannel {
    Translation,
    Rotation,
    Scale,
}

impl BoundOverlay {
    const RECOVERY_SECONDS: f32 = 0.20;

    pub(super) fn resume_after_refresh(&mut self, old: &Self) {
        if self.available {
            self.recovery_elapsed = if old.available {
                old.recovery_elapsed
            } else {
                0.0
            };
        }
    }

    /// Fade in only a recovered, already-playing mask. Multiply the current
    /// authored input so edits during the fade take effect immediately.
    pub(super) fn effective_weight(&mut self, requested: f32, delta: f32, playing: bool) -> f32 {
        if !self.available {
            return 0.0;
        }
        self.recovery_elapsed = if playing {
            (self.recovery_elapsed + delta).min(Self::RECOVERY_SECONDS)
        } else {
            Self::RECOVERY_SECONDS
        };
        if !requested.is_finite() {
            return 0.0;
        }
        let t = self.recovery_elapsed / Self::RECOVERY_SECONDS;
        requested.clamp(0.0, 1.0) * (t * t * (3.0 - 2.0 * t))
    }

    pub(super) fn neutral_bones_mut(&mut self) -> impl Iterator<Item = &mut Entity> {
        self.neutral_channels.iter_mut().map(|(bone, _)| bone)
    }

    // If the next base has no such curve, Bevy leaves the last animated
    // value on the bone. Give back only the neutral channels we borrowed.
    pub(super) fn release(&self, root: Entity, commands: &mut Commands) {
        if self.neutral_channels.is_empty() {
            return;
        }
        let channels = self.neutral_channels.clone();
        commands.queue(move |world: &mut World| {
            for (bone, channel) in channels {
                if !world
                    .get::<AnimatedBy>(bone)
                    .is_some_and(|owner| owner.0 == root)
                {
                    continue;
                }
                let Some(neutral) = world.get::<Neutral>(bone).map(|n| n.0) else {
                    continue;
                };
                if let Some(mut pose) = world.get_mut::<Transform>(bone) {
                    match channel {
                        NeutralChannel::Translation => pose.translation = neutral.translation,
                        NeutralChannel::Rotation => pose.rotation = neutral.rotation,
                        NeutralChannel::Scale => pose.scale = neutral.scale,
                    }
                }
            }
        });
    }
}

pub(crate) fn release_discarded_binding(
    discard: On<Discard<AnimationGraphBound>>,
    bindings: Query<&AnimationGraphBound>,
    players: Query<(&AnimationPlayer, &AnimationGraphHandle)>,
    mut commands: Commands,
) {
    let Ok(bound) = bindings.get(discard.entity) else {
        return;
    };
    let Ok((player, installed)) = players.get(bound.player) else {
        return;
    };
    if installed.0 != bound.graph {
        return;
    }
    for state in &bound.states {
        if let Some(layer) = &state.overlay
            && player.animation(layer.overlay).is_some()
        {
            layer.release(bound.player, &mut commands);
        }
    }
}

// Only needed when a layer authors a TRS channel that its base never keyed.
// Keep the neutral value across graph reloads rather than sampling our own output.
#[derive(Component, Clone, Copy)]
pub(super) struct Neutral(pub(super) Transform);

#[derive(SystemParam)]
pub(crate) struct RigTargets<'w, 's> {
    pub(super) names: Query<'w, 's, &'static Name>,
    pub(super) children: Query<'w, 's, &'static Children>,
    transforms: Query<
        'w,
        's,
        (
            &'static Transform,
            Option<&'static AnimationTargetId>,
            Option<&'static AnimatedBy>,
            Option<&'static Neutral>,
        ),
    >,
}

type Target = (Entity, Transform);

impl RigTargets<'_, '_> {
    pub(super) fn all_targets(&self,root:Entity)->Option<HashMap<AnimationTargetId,Target>>{
        self.targets_below(root,root,vec![self.names.get(root).ok()?.clone()])
    }
    pub(super) fn subtree(
        &self,
        root: Entity,
        path: &str,
    ) -> Option<HashMap<AnimationTargetId, Target>> {
        let names = &self.names;
        let children = &self.children;
        let mut at = root;
        let mut prefix = vec![names.get(at).ok()?.clone()];
        for segment in path.split('/') {
            if segment.is_empty() {
                return None;
            }
            let mut found = children
                .get(at)
                .ok()?
                .iter()
                .filter(|&e| names.get(e).is_ok_and(|n| n.as_str() == segment));
            let next = found.next()?;
            if found.next().is_some() {
                return None;
            }
            at = next;
            prefix.push(names.get(at).ok()?.clone());
        }
        self.targets_below(root,at,prefix)
    }
    fn targets_below(&self,root:Entity,at:Entity,prefix:Vec<Name>)->Option<HashMap<AnimationTargetId,Target>>{
        let names=&self.names; let children=&self.children;
        let mut out = HashMap::new();
        let mut todo = vec![(at, prefix)];
        while let Some((entity, path)) = todo.pop() {
            if let Ok((transform, id, owner, neutral)) = self.transforms.get(entity)
                && owner.is_none_or(|o| o.0 == root)
            {
                let id = id
                    .copied()
                    .unwrap_or_else(|| AnimationTargetId::from_names(path.iter()));
                if out
                    .insert(id, (entity, neutral.map_or(*transform, |n| n.0)))
                    .is_some()
                {
                    return None;
                }
            }
            if let Ok(kids) = children.get(entity) {
                for child in kids.iter() {
                    if let Ok(name) = names.get(child) {
                        let mut next = path.clone();
                        next.push(name.clone());
                        todo.push((child, next));
                    }
                }
            }
        }
        Some(out)
    }
}

pub(super) fn compile(
    state: &AnimationGraphState,
    root: Entity,
    files: &HashMap<&str, &Gltf>,
    clips: &mut Assets<AnimationClip>,
    graph: &mut AnimationGraph,
    rig: &RigTargets,
    commands: &mut Commands,
) -> Option<BoundState> {
    let (over_ref, subtree, weight_parameter) = state.overlay_settings()?;
    let (over_handle, over_duration) = resolve_clip(&state.name, over_ref, files, clips)?;
    let targets = rig.subtree(root, subtree).unwrap_or_default();
    let mut samples = Vec::new();
    let mut plane = None;
    let base_parameter = match &state.motion {
        AnimationMotion::SubtreeOverride { base, .. } => {
            samples.push((base, None));
            weight_parameter
        }
        AnimationMotion::Blend1d { points, parameter } => {
            let mut sorted: Vec<_> = points.iter().collect();
            sorted.sort_by(|a, b| a.threshold.total_cmp(&b.threshold));
            samples.extend(sorted.into_iter().map(|p| (&p.clip, Some(p))));
            parameter
        }
        AnimationMotion::Blend2d {
            x_parameter,
            y_parameter,
            points,
        } => {
            plane = Some(BoundPlane::new(y_parameter, points).ok()?);
            // Barycentric weights and the Graph labels both use authored sample order.
            samples.extend(points.iter().map(|point| (&point.clip, None)));
            x_parameter
        }
        _ => return None,
    };
    if samples.is_empty() {
        return None;
    }
    let resolved = samples
        .into_iter()
        .map(|(clip, point)| {
            let (handle, duration) = resolve_clip(&state.name, clip, files, clips)?;
            Some((clip, point, handle, duration))
        })
        .collect::<Option<Vec<_>>>()?;
    let base_handles: Vec<_> = resolved
        .iter()
        .map(|(_, _, handle, _)| handle.clone())
        .collect();
    let mut inputs = vec![over_handle.id()];
    let input = clips.get(&over_handle)?;
    let mut overlay = AnimationClip::default();
    let translation = animated_field!(Transform::translation);
    let rotation = animated_field!(Transform::rotation);
    let scale = animated_field!(Transform::scale);
    for target in targets.keys() {
        for curve in input.curves_for_target(*target).into_iter().flatten() {
            let id = curve.0.evaluator_id();
            if id == translation.evaluator_id()
                || id == rotation.evaluator_id()
                || id == scale.evaluator_id()
            {
                overlay.add_variable_curve_to_target(*target, curve.clone());
            }
        }
    }
    // Keep the same leaves and independent clocks when the mask disappears.
    // With no upper curves the steady clips carry the entire base motion.
    let available = !overlay.curves().is_empty();
    overlay.set_duration(over_duration);
    let blended = !matches!(state.motion, AnimationMotion::SubtreeOverride { .. });
    let node = graph.add_blend(0.0, graph.root);
    let base_parent = if blended {
        graph.add_blend(1.0, node)
    } else {
        node
    };
    let mut clocks = Vec::new();
    let mut upper_samples = Vec::new();
    let mut neutral_channels = Vec::new();
    for (base_ref, point, handle, duration) in resolved {
        inputs.push(handle.id());
        let mut steady = clips.get(&handle)?.clone();
        let mut mixed_base = AnimationClip::default();
        for (target, curves) in overlay.curves() {
            let (entity, neutral) = targets[target];
            for curve in curves {
                let id = curve.0.evaluator_id();
                if let Some(base) = steady.curves_for_target_mut(*target)
                    && let Some(index) = base.iter().position(|c| c.0.evaluator_id() == id)
                {
                    mixed_base.add_variable_curve_to_target(*target, base.remove(index));
                } else {
                    // Leave a sparse channel absent when another base supplies it:
                    // the native base blend normalizes only its contributing curves.
                    if blended
                        && base_handles.iter().any(|h| {
                            clips
                                .get(h)
                                .and_then(|c| c.curves_for_target(*target))
                                .is_some_and(|cs| cs.iter().any(|c| c.0.evaluator_id() == id))
                        })
                    {
                        continue;
                    }
                    commands.entity(entity).insert_if_new(Neutral(neutral));
                    let channel = if id == translation.evaluator_id() {
                        mixed_base.add_curve_to_target(
                            *target,
                            AnimatableCurve::new(
                                animated_field!(Transform::translation),
                                ConstantCurve::new(Interval::EVERYWHERE, neutral.translation),
                            ),
                        );
                        NeutralChannel::Translation
                    } else if id == rotation.evaluator_id() {
                        mixed_base.add_curve_to_target(
                            *target,
                            AnimatableCurve::new(
                                animated_field!(Transform::rotation),
                                ConstantCurve::new(Interval::EVERYWHERE, neutral.rotation),
                            ),
                        );
                        NeutralChannel::Rotation
                    } else {
                        mixed_base.add_curve_to_target(
                            *target,
                            AnimatableCurve::new(
                                animated_field!(Transform::scale),
                                ConstantCurve::new(Interval::EVERYWHERE, neutral.scale),
                            ),
                        );
                        NeutralChannel::Scale
                    };
                    if !neutral_channels.contains(&(entity, channel)) {
                        neutral_channels.push((entity, channel));
                    }
                }
            }
        }
        steady.curves_mut().retain(|_, c| !c.is_empty());
        mixed_base.set_duration(duration);
        let clock = graph.add_clip(clips.add(steady), 1.0, node);
        upper_samples.push(graph.add_clip(clips.add(mixed_base), 1.0, base_parent));
        clocks.push(BoundClip {
            node: clock,
            duration,
            source: base_ref.source.clone(),
            clip: base_ref.clip.clone(),
            threshold: point.map_or(0.0, |p| p.threshold),
            stride_metres: point.map_or(0.0, |p| p.stride_metres),
            contacts: point.and_then(|p| p.contacts).filter(|c| c.valid()),
        });
    }
    let upper = BoundOverlay {
        available,
        recovery_elapsed: BoundOverlay::RECOVERY_SECONDS,
        base: if blended {
            base_parent
        } else {
            upper_samples[0]
        },
        blend: blended.then(|| UpperBlend {
            weight_parameter: weight_parameter.to_owned(),
            samples: upper_samples,
        }),
        inputs,
        neutral_channels,
        overlay: graph.add_clip(clips.add(overlay), 1.0, node),
    };
    Some(BoundState {
        program:None,
        overlay: Some(upper),
        plane,
        legs: [None; 2],
        gait_phase: None,
        node,
        blend: true,
        parameter: base_parameter.to_owned(),
        speed: state.speed,
        looped: state.looped,
        clips: clocks,
    })
}
