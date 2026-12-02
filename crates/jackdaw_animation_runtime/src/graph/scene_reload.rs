//! Transfer a live graph across a compatible world-asset replacement, between
//! Update (graph parameters) and PostUpdate (native animation and skinning).
use super::*;
use bevy::{
    animation::{AnimatedBy, AnimationTargetId, animated_field, graph::AnimationNodeType},
    app::SceneSpawnerSystems,
    world_serialization::{WorldAsset, WorldAssetRoot},
};

pub(crate) fn install(app: &mut App) {
    app.add_systems(
        SpawnScene,
        (
            capture
                .before(SceneSpawnerSystems::WorldInstanceSpawn)
                .run_if(resource_exists::<Messages<AssetEvent<WorldAsset>>>),
            restore.after(SceneSpawnerSystems::WorldInstanceSpawn),
        ),
    );
}

struct Joint {
    entity: Entity,
    path: Vec<Name>,
    pose: Transform,
    neutral: Option<overlay::Neutral>,
}

// This component lives on the surviving graph owner only for the spawn pass.
#[derive(Component)]
struct Handoff {
    model: Entity,
    root_path: Vec<Name>,
    old_root: Entity,
    graph: Handle<AnimationGraph>,
    player: AnimationPlayer,
    transitions: AnimationTransitions,
    joints: HashMap<AnimationTargetId, Joint>,
}

fn capture(
    mut changes: MessageReader<AssetEvent<WorldAsset>>,
    mut commands: Commands,
    bindings: Query<(Entity, &AnimationGraphBound)>,
) {
    let modified: HashSet<_> = changes
        .read()
        .filter_map(|event| match event {
            AssetEvent::Modified { id } => Some(*id),
            _ => None,
        })
        .collect();
    if modified.is_empty() {
        return;
    }
    let rigs: Vec<_> = bindings.iter().map(|(rig, _)| rig).collect();
    commands.queue(move |world: &mut World| {
        for rig in rigs {
            if let Some(saved) = snapshot(world, rig, &modified) {
                world.entity_mut(rig).insert(saved);
            }
        }
    });
}

fn snapshot(
    world: &World,
    rig: Entity,
    modified: &HashSet<AssetId<WorldAsset>>,
) -> Option<Handoff> {
    let bound = world.get::<AnimationGraphBound>(rig)?;
    let old = bound.player;
    if world.get::<AnimationGraphHandle>(old)?.0 != bound.graph {
        return None;
    }
    let mut at = old;
    let mut root_path = Vec::new();
    loop {
        if world
            .get::<WorldAssetRoot>(at)
            .is_some_and(|r| modified.contains(&r.0.id()))
        {
            break;
        }
        root_path.push(world.get::<Name>(at)?.clone());
        at = world.get::<ChildOf>(at)?.parent();
    }
    root_path.reverse();
    Some(Handoff {
        model: at,
        root_path,
        old_root: old,
        graph: bound.graph.clone(),
        player: world.get::<AnimationPlayer>(old)?.clone(),
        transitions: world.get::<AnimationTransitions>(old)?.clone(),
        joints: targets(world, old)?,
    })
}

// Match the same name paths as tag_animation_targets. A repeated target ID is
// ambiguous, even when the two bones happen to have the same pose.
fn targets(world: &World, root: Entity) -> Option<HashMap<AnimationTargetId, Joint>> {
    let mut joints = HashMap::new();
    let mut stack = vec![(root, vec![world.get::<Name>(root)?.clone()])];
    while let Some((entity, path)) = stack.pop() {
        if world
            .get::<AnimatedBy>(entity)
            .is_some_and(|owner| owner.0 != root)
        {
            continue;
        }
        if let Some(&pose) = world.get::<Transform>(entity) {
            let path_id = AnimationTargetId::from_names(path.iter());
            let id = world
                .get::<AnimationTargetId>(entity)
                .copied()
                .unwrap_or(path_id);
            let joint = Joint {
                entity,
                path: path.clone(),
                pose,
                neutral: world.get::<overlay::Neutral>(entity).copied(),
            };
            if joints.insert(id, joint).is_some() {
                return None;
            }
        }
        if let Some(children) = world.get::<Children>(entity) {
            for child in children.iter() {
                if let Some(name) = world.get::<Name>(child) {
                    let mut next = path.clone();
                    next.push(name.clone());
                    stack.push((child, next));
                }
            }
        }
    }
    Some(joints)
}

fn restore(mut commands: Commands, pending: Query<Entity, With<Handoff>>) {
    for rig in &pending {
        commands.queue(move |world: &mut World| {
            if let Ok(mut owner) = world.get_entity_mut(rig)
                && let Some(saved) = owner.take::<Handoff>()
            {
                transfer(world, rig, saved);
            }
        });
    }
}

fn transfer(world: &mut World, rig: Entity, saved: Handoff) -> Option<()> {
    let bound = world.get::<AnimationGraphBound>(rig)?;
    if world.get_entity(saved.old_root).is_ok()
        || bound.player != saved.old_root
        || bound.graph != saved.graph
    {
        return None;
    }
    let mut root = saved.model;
    for segment in &saved.root_path {
        let mut hits = world
            .get::<Children>(root)?
            .iter()
            .filter(|&child| world.get::<Name>(child) == Some(segment));
        root = hits.next()?;
        if hits.next().is_some() {
            return None;
        }
    }
    let fresh = targets(world, root)?;
    if fresh.len() != saved.joints.len() {
        return None;
    }
    let renamed = saved.joints.keys().any(|id| !fresh.contains_key(id));
    if renamed && !renamed_dormant_subtree(bound, &saved.joints, &fresh) {
        return None;
    }
    let mut remap = HashMap::new();
    for (id, old) in &saved.joints {
        let Some(new) = fresh.get(id) else {
            continue;
        };
        if old.path != new.path {
            return None;
        }
        // Sparse layer curves bake their neutral transform into the compiled
        // graph. A changed neutral pose needs the ordinary compiler.
        if old.neutral.is_some_and(|neutral| neutral.0 != new.pose) {
            return None;
        }
        remap.insert(old.entity, new.entity);
    }
    let channels = animated_channels(world, &saved.graph)?;
    let mut bound = world.get_mut::<AnimationGraphBound>(rig)?;
    if cached_bones(&mut bound).any(|bone| !remap.contains_key(bone)) {
        return None;
    }
    for bone in cached_bones(&mut bound) {
        *bone = remap[bone];
    }
    bound.player = root;
    for (id, old) in saved.joints {
        let Some(new) = fresh.get(&id) else {
            continue;
        };
        let mut bone = world.entity_mut(new.entity);
        // A reload may also edit the model. Leave freshly authored static
        // channels (for example mesh placement or bone length) intact.
        if let Some(&[translation, rotation, scale]) = channels.get(&id) {
            let mut pose = new.pose;
            if translation {
                pose.translation = old.pose.translation;
            }
            if rotation {
                pose.rotation = old.pose.rotation;
            }
            if scale {
                pose.scale = old.pose.scale;
            }
            bone.insert(pose);
        }
        bone.insert((id, AnimatedBy(root)));
        if let Some(neutral) = old.neutral {
            bone.insert(neutral);
        }
    }
    world.entity_mut(root).insert((
        saved.player,
        saved.transitions,
        AnimationGraphHandle(saved.graph),
    ));
    if renamed {
        // The new, renamed targets take their current pose from the full base
        // clips this frame. Resolve the authored mask on the new hierarchy.
        tag_animation_targets(world, root);
        world.entity_mut(rig).insert(RefreshGraphClips);
    }
    Some(())
}

/// Only admit a single sibling-for-sibling rename of the unavailable mask.
/// Changed targets are never given the old entities' transforms or IDs.
fn renamed_dormant_subtree(
    bound: &AnimationGraphBound,
    old: &HashMap<AnimationTargetId, Joint>,
    new: &HashMap<AnimationTargetId, Joint>,
) -> bool {
    let missing: Vec<_> = old
        .iter()
        .filter(|(k, _)| !new.contains_key(*k))
        .map(|(_, j)| j.path.as_slice())
        .collect();
    let added: Vec<_> = new
        .iter()
        .filter(|(k, _)| !old.contains_key(*k))
        .map(|(_, j)| j.path.as_slice())
        .collect();
    let (Some(&from), Some(&to)) = (
        missing.iter().min_by_key(|p| p.len()),
        added.iter().min_by_key(|p| p.len()),
    ) else {
        return false;
    };
    let (Some((old_name, parent)), Some((new_name, next_parent))) =
        (from.split_last(), to.split_last())
    else {
        return false;
    };
    if parent != next_parent || old_name == new_name {
        return false;
    }
    let Some(def) = &bound.repair_definition else {
        return false;
    };
    let missing_path = from
        .iter()
        .skip(1)
        .map(Name::as_str)
        .collect::<Vec<_>>()
        .join("/");
    if !def.states.iter().any(|s| {
        let Some(state) = bound
            .by_name
            .get(&s.name)
            .and_then(|i| bound.states.get(*i))
        else {
            return false;
        };
        if let Some(program) = &state.program {
            return program.missing_masks().any(|path| path == missing_path);
        }
        let lowered = pose::native_state(s, &def.pose_graphs);
        state.overlay.as_ref().is_some_and(|l| !l.available)
            && lowered
                .as_ref()
                .unwrap_or(s)
                .overlay_settings()
                .is_some_and(|(_, p, _)| p == missing_path)
    }) {
        return false;
    }
    let old_suffixes: HashSet<_> = missing
        .iter()
        .filter_map(|p| p.strip_prefix(from))
        .collect();
    let new_suffixes: HashSet<_> = added.iter().filter_map(|p| p.strip_prefix(to)).collect();
    old_suffixes.len() == missing.len() && old_suffixes == new_suffixes
}

fn animated_channels(
    world: &World,
    graph: &Handle<AnimationGraph>,
) -> Option<HashMap<AnimationTargetId, [bool; 3]>> {
    let graph = world.get_resource::<Assets<AnimationGraph>>()?.get(graph)?;
    let clips = world.get_resource::<Assets<AnimationClip>>()?;
    let mut out = HashMap::new();
    let translation = animated_field!(Transform::translation);
    let rotation = animated_field!(Transform::rotation);
    let scale = animated_field!(Transform::scale);
    for node in graph.graph.node_weights() {
        let AnimationNodeType::Clip(handle) = &node.node_type else {
            continue;
        };
        for (target, curves) in clips.get(handle)?.curves() {
            let mask = out.entry(*target).or_insert([false; 3]);
            for curve in curves {
                let id = curve.0.evaluator_id();
                mask[0] |= id == translation.evaluator_id();
                mask[1] |= id == rotation.evaluator_id();
                mask[2] |= id == scale.evaluator_id();
            }
        }
    }
    Some(out)
}

fn cached_bones(bound: &mut AnimationGraphBound) -> impl Iterator<Item = &mut Entity> {
    bound
        .states
        .iter_mut()
        .flat_map(|s| {
            s.legs
                .iter_mut()
                .flatten()
                .flat_map(foot_lock::Leg::entities_mut)
                .chain(
                    s.overlay
                        .iter_mut()
                        .flat_map(overlay::BoundOverlay::neutral_bones_mut),
                )
        })
        .chain(bound.plant.iter_mut().flat_map(|p| p.leg.entities_mut()))
}
