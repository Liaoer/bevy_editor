use super::{call, editor_in_a_fresh_project, util};
use bevy::{prelude::*, time::TimeUpdateStrategy, world_serialization::WorldAssetRoot};
use jackdaw_animation_runtime::{
    AnimationGraphAsset, AnimationGraphBound, AnimationGraphDef, AnimationGraphRef,
    AnimationGraphSource, AnimationMotion, AnimationParams, AnimationRuntimePlugin,
};
use jackdaw_editor_animation::graph_doc::AnimationGraphDoc;
use std::{collections::BTreeMap, path::Path, time::Duration};

const GRAPH: &str = "animation/WalkTyping.animgraph.bsn";
const LINE_GRAPH: &str = "animation/WalkRunTyping.animgraph.bsn";
const TRIANGLE_GRAPH: &str = "animation/TriangleTyping.animgraph.bsn";
const MULTI_GRAPH: &str = "animation/MultiPoseTyping.animgraph.bsn";
const SPINE: &str = "mixamorig:Hips/mixamorig:Spine";

fn fixture(root: &Path) {
    let assets = util::workspace_root().join("assets");
    let dest = root.join("assets");
    std::fs::create_dir_all(dest.join("jan")).unwrap();
    for file in std::fs::read_dir(assets.join("jan")).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), dest.join("jan").join(file.file_name())).unwrap();
    }
    std::fs::create_dir_all(dest.join("animation")).unwrap();
    for graph in [GRAPH, LINE_GRAPH, TRIANGLE_GRAPH, MULTI_GRAPH] {
        std::fs::copy(assets.join(graph), dest.join(graph)).unwrap();
    }
}

#[test]
fn layer_authoring_round_trips_and_removal_is_undoable() {
    let (mut app, project) = editor_in_a_fresh_project();
    fixture(project.path());
    call(
        &mut app,
        "animation.graph.new",
        &[("name", "AuthoredLayer".into())],
    );
    call(
        &mut app,
        "animation.graph.add_state",
        &[
            ("name", "WalkTyping".into()),
            ("clip", "jan/jan.gltf#walk".into()),
        ],
    );
    // Exercise the same Library selection, state form and Apply button as the dock.
    app.world_mut()
        .spawn(jackdaw_editor_animation::animation_graph_window_content());
    let node = app
        .world_mut()
        .query_filtered::<Entity, With<jackdaw_editor_animation::graph_doc::GraphStateNode>>()
        .single(app.world())
        .unwrap();
    app.world_mut()
        .resource_mut::<jackdaw_node_graph::GraphSelection>()
        .entities = vec![node];
    {
        let mut panel = app
            .world_mut()
            .resource_mut::<jackdaw_editor_animation::AnimationPanelState>();
        panel.file = Some("jan/jan.gltf".into());
        panel.clip = Some("typing".into());
    }
    app.update();
    app.update();
    let find = |app: &mut App, name: &str| {
        app.world_mut()
            .query::<(Entity, &Name)>()
            .iter(app.world())
            .find(|(_, n)| n.as_str() == name)
            .unwrap()
            .0
    };
    let root_field = find(&mut app, "Layer Bone subtree field");
    let apply = find(&mut app, "Apply subtree layer");
    app.world_mut()
        .entity_mut(root_field)
        .insert(jackdaw_feathers::text_edit::TextEditValue(SPINE.into()));
    app.world_mut()
        .trigger(bevy::ui_widgets::Activate { entity: apply });
    app.update();
    app.update();
    let authored = app.world().resource::<AnimationGraphDoc>().def.clone();
    assert!(
        matches!(&authored.states[0].motion,AnimationMotion::SubtreeOverride{base,overlay,subtree,weight_parameter}
        if base.clip=="walk" && overlay.clip=="typing" && subtree==SPINE && weight_parameter=="upper_weight")
    );
    call(
        &mut app,
        "animation.graph.configure_overlay",
        &[
            ("name", "WalkTyping".into()),
            ("overlay", "jan/jan.gltf#absent".into()),
        ],
    );
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, authored);
    call(
        &mut app,
        "animation.graph.configure_overlay",
        &[("name", "WalkTyping".into()), ("remove", true.into())],
    );
    assert!(matches!(
        app.world().resource::<AnimationGraphDoc>().def.states[0].motion,
        AnimationMotion::Clip(_)
    ));
    call(&mut app, "history.undo", &[]);
    call(&mut app, "animation.graph.save", &[]);
    call(
        &mut app,
        "animation.graph.open",
        &[("path", "animation/AuthoredLayer.animgraph.bsn".into())],
    );
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, authored);
}

fn spawn(app: &mut App, path: &str, source: Option<AnimationGraphDef>) -> Entity {
    let model = util::jan_scene(app);
    let source = source.map(|def| {
        app.world_mut()
            .resource_mut::<Assets<AnimationGraphAsset>>()
            .add(AnimationGraphAsset { def })
    });
    let mut e = app.world_mut().spawn((
        Name::new("Jan"),
        WorldAssetRoot(model),
        Transform::default(),
        AnimationGraphRef {
            path: path.into(),
            ..default()
        },
    ));
    if let Some(h) = source {
        e.insert(AnimationGraphSource(h));
    }
    e.id()
}
fn settle(app: &mut App, rigs: &[Entity]) {
    util::wait_for_jan_rigs(app, rigs, Duration::from_secs(18));
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    for &r in rigs {
        let e = app.world().get::<AnimationGraphBound>(r).unwrap().player;
        for (_, clip) in app
            .world_mut()
            .get_mut::<AnimationPlayer>(e)
            .unwrap()
            .playing_animations_mut()
        {
            clip.set_seek_time(0.0);
        }
    }
    app.update();
}
fn file_editor() -> (App, tempfile::TempDir) {
    let project = tempfile::tempdir().unwrap();
    fixture(project.path());
    let app = util::editor_test_app_with_assets(&project.path().join("assets"));
    (super::start_editor(app, &project), project)
}

fn graph_source(app: &App, rig: Entity) -> Handle<AnimationGraphAsset> {
    app.world()
        .get::<AnimationGraphSource>(rig)
        .unwrap()
        .0
        .clone()
}

fn loaded_graph(app: &App, rig: Entity) -> &AnimationGraphDef {
    &app.world()
        .resource::<Assets<AnimationGraphAsset>>()
        .get(&graph_source(app, rig))
        .unwrap()
        .def
}

#[test]
fn reassigning_then_saving_does_not_overwrite_the_previous_graph() {
    let (mut app, project) = file_editor();
    let a = spawn(&mut app, GRAPH, None);
    let b = spawn(&mut app, GRAPH, None);
    settle(&mut app, &[a, b]);
    let original = loaded_graph(&app, a).clone();
    assert_eq!(graph_source(&app, a), graph_source(&app, b));
    let file = project.path().join("assets").join(GRAPH);
    let before = std::fs::read(&file).unwrap();
    jackdaw_api_internal::selection::select_only(app.world_mut(), b);
    // Mirror the field edit made by animation.graph.assign (also used by undo).
    app.world_mut()
        .get_mut::<AnimationGraphRef>(b)
        .unwrap()
        .path = LINE_GRAPH.into();
    call(
        &mut app,
        "animation.graph.open",
        &[("path", LINE_GRAPH.into())],
    );
    settle(&mut app, &[a, b]);
    call(
        &mut app,
        "animation.graph.set_state",
        &[("name", "WalkRunTyping".into()), ("speed", 2.0.into())],
    );
    call(&mut app, "animation.graph.save", &[]);
    settle(&mut app, &[a, b]);
    assert_eq!(*loaded_graph(&app, a), original);
    assert_eq!(std::fs::read(file).unwrap(), before);
    assert_eq!(loaded_graph(&app, b).entry, "WalkRunTyping");
    assert_eq!(loaded_graph(&app, b).states[0].speed, 2.0);
    assert_ne!(graph_source(&app, a), graph_source(&app, b));
}

#[test]
fn saving_a_plain_bsn_updates_every_loaded_copy_but_only_after_save() {
    let (mut app, project) = file_editor();
    let path = "animation/alias.bsn";
    let assets = project.path().join("assets");
    std::fs::copy(assets.join(GRAPH), assets.join(path)).unwrap();
    let a = spawn(&mut app, path, None);
    let b = spawn(&mut app, path, None);
    settle(&mut app, &[a, b]);
    let first = graph_source(&app, a);
    let second = graph_source(&app, b);
    assert_ne!(first, second);
    call(&mut app, "animation.graph.open", &[("path", path.into())]);
    jackdaw_api_internal::selection::select_only(app.world_mut(), a);
    call(
        &mut app,
        "animation.graph.set_state",
        &[("name", "WalkTyping".into()), ("speed", 2.0.into())],
    );
    assert_eq!(loaded_graph(&app, a).states[0].speed, 2.0);
    assert_eq!(loaded_graph(&app, b).states[0].speed, 1.0);
    call(&mut app, "animation.graph.save", &[]);
    assert_eq!(graph_source(&app, a), first);
    assert_eq!(graph_source(&app, b), second);
    assert_eq!(loaded_graph(&app, b).states[0].speed, 2.0);
    // Save without an active draft, as when the canvas has closed.
    app.world_mut()
        .resource_mut::<AnimationGraphDoc>()
        .def
        .states[0]
        .speed = 3.0;
    jackdaw_editor_animation::graph_doc::write_graph_file(app.world_mut()).unwrap();
    for rig in [a, b] {
        assert_eq!(loaded_graph(&app, rig).states[0].speed, 3.0);
    }
}

fn bones(app: &App, rig: Entity) -> BTreeMap<String, (Entity, bool)> {
    let w = app.world();
    let root = w.get::<AnimationGraphBound>(rig).unwrap().player;
    let mut stack = vec![(root, false)];
    let mut out = BTreeMap::new();
    while let Some((e, inside)) = stack.pop() {
        let name = w.get::<Name>(e).map(Name::as_str).unwrap_or("");
        let inside = inside || name == "mixamorig:Spine";
        if name.starts_with("mixamorig:") {
            assert!(out.insert(name.to_string(), (e, inside)).is_none());
        }
        if let Some(kids) = w.get::<Children>(e) {
            stack.extend(kids.iter().map(|k| (k, inside)));
        }
    }
    out
}
fn close(a: &Transform, b: &Transform) {
    assert!(a.translation.distance(b.translation) < 0.0002 && a.scale.distance(b.scale) < 0.0001);
    assert!(
        a.rotation.abs_diff_eq(b.rotation, 0.0001) || a.rotation.abs_diff_eq(-b.rotation, 0.0001),
        "rotation {:?} vs {:?}",
        a.rotation,
        b.rotation
    );
}

#[test]
fn walking_with_an_upper_body_override_matches_the_game_on_every_joint() {
    check_playback(GRAPH);
}

#[test]
fn walk_to_run_and_typing_have_independent_clocks_and_weights() {
    check_playback(LINE_GRAPH);
}

fn check_playback(path: &'static str) {
    let (mut editor, project) = editor_in_a_fresh_project();
    fixture(project.path());
    call(
        &mut editor,
        "animation.graph.open",
        &[("path", path.into())],
    );
    let def = editor.world().resource::<AnimationGraphDoc>().def.clone();
    let layer = def.states[0].overlay_settings().unwrap().0.clone();
    let state_name = def.entry.clone();
    let base = match &def.states[0].motion {
        AnimationMotion::SubtreeOverride { base, .. } => AnimationMotion::Clip(base.clone()),
        motion => motion.clone(),
    };
    let mut game = jackdaw_editor_core::testing::ambient_app(AssetPlugin {
        file_path: project.path().join("assets").to_string_lossy().into_owned(),
        ..default()
    });
    game.add_plugins(AnimationRuntimePlugin);
    game.finish();
    game.cleanup();
    let actor = spawn(&mut game, path, None);
    let mut reference = def.clone();
    reference.states[0].motion = base;
    reference.states[0].blend_overlay = None;
    let walking = spawn(&mut game, path, Some(reference.clone()));
    reference.states[0].motion = AnimationMotion::Clip(layer);
    reference.states[0].foot_lock = None;
    let typing = spawn(&mut game, path, Some(reference));
    let preview = spawn(&mut editor, path, None);
    for (app, rig) in [(&mut editor, preview), (&mut game, actor)] {
        let mut params = AnimationParams::default();
        params.set_float("speed", 0.0);
        app.world_mut().entity_mut(rig).insert(params);
    }
    let mut params = AnimationParams::default();
    params.set_float("speed", 0.0);
    game.world_mut().entity_mut(walking).insert(params);
    settle(&mut editor, &[preview]);
    settle(&mut game, &[actor, walking, typing]);
    util::select_graph_preview(&mut editor, preview);
    let [mixed, walk, upper] = [actor, walking, typing].map(|r| bones(&game, r));
    let visible = bones(&editor, preview);
    assert!(mixed.len() > 50 && mixed.values().any(|x| x.1) && !mixed["mixamorig:Hips"].1);
    let step = Duration::from_secs_f64(1. / 30.);
    editor.insert_resource(TimeUpdateStrategy::ManualDuration(step));
    game.insert_resource(TimeUpdateStrategy::ManualDuration(step));
    let mut arm_difference = 0.0_f32;
    let mut knee_travel = 0.0_f32;
    let mut last = None;
    let mut footsteps = bevy::ecs::message::MessageCursor::<
        jackdaw_animation_runtime::graph::GaitFootstep,
    >::default();
    let mut footfalls = 0;
    let mut speeds_seen = [false; 3];
    let mut last_speed = 0.0;
    let is_line = path == LINE_GRAPH;
    for frame in 0..96 {
        // Sweep the layer on a walk, sweep speed while typing, then fade on a run.
        let speed = if frame < 24 {
            1.5
        } else if frame <= 56 {
            1.5 + 4.5 * (frame - 24) as f32 / 32.0
        } else if frame <= 76 {
            6.0
        } else {
            6.0 - 4.5 * (frame - 76) as f32 / 19.0
        };
        let weight = if frame < 8 {
            0.0
        } else if frame < 24 {
            (frame - 8) as f32 / 15.0
        } else if frame <= 56 {
            1.0
        } else if frame <= 72 {
            1.0 - (frame - 56) as f32 / 16.0
        } else {
            0.0
        };
        for r in [actor, walking] {
            let mut p = game.world_mut().get_mut::<AnimationParams>(r).unwrap();
            if is_line {
                p.set_float("speed", speed);
            }
            if r == actor {
                p.set_float("upper_weight", weight);
            }
        }
        if is_line && frame == 0 {
            editor.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
            call(
                &mut editor,
                "animation.graph.set_param",
                &[("name", "upper_weight".into()), ("value", 0.0_f64.into())],
            );
            editor.insert_resource(TimeUpdateStrategy::ManualDuration(step));
        }
        let (parameter, value) = if is_line && last_speed != speed {
            ("speed", speed)
        } else {
            ("upper_weight", weight)
        };
        call(
            &mut editor,
            "animation.graph.set_param",
            &[
                ("name", parameter.into()),
                ("value", f64::from(value).into()),
            ],
        );
        last_speed = speed;
        game.update();
        if is_line {
            let mut paired = [Vec::new(), Vec::new()];
            for e in footsteps.read(game.world().resource()) {
                if e.entity == actor {
                    paired[0].push((e.foot, e.count));
                }
                if e.entity == walking {
                    paired[1].push((e.foot, e.count));
                }
            }
            assert_eq!(paired[0], paired[1], "footsteps at frame {frame}");
            footfalls += paired[0].len();
        }

        let bound = game.world().get::<AnimationGraphBound>(actor).unwrap();
        assert_eq!(
            bound.overlay_weight(
                game.world().get::<AnimationPlayer>(bound.player).unwrap(),
                &state_name
            ),
            Some(weight)
        );
        if is_line && matches!(frame, 0 | 40 | 56) {
            let pure = game.world().get::<AnimationGraphBound>(walking).unwrap();
            let graph = game
                .world()
                .resource::<Assets<BlendGraph>>()
                .get(&pure.graph)
                .unwrap();
            let player = game.world().get::<AnimationPlayer>(pure.player).unwrap();
            let mut gains: Vec<_> = graph
                .nodes()
                .filter_map(|n| match &graph[n].node_type {
                    bevy::animation::graph::BlendNodeType::Clip(_) => {
                        Some(player.animation(n).unwrap().weight())
                    }
                    _ => None,
                })
                .collect();
            gains.sort_by(f32::total_cmp);
            let mid = frame == 40;
            assert_eq!(
                gains,
                if mid {
                    vec![0.0, 0.5, 0.5]
                } else {
                    vec![0.0, 0.0, 1.0]
                }
            );
            speeds_seen[if frame == 0 {
                0
            } else if mid {
                1
            } else {
                2
            }] = true;
        }
        for (name, &(e, inside)) in &mixed {
            let m = game.world().get::<Transform>(e).unwrap();
            let b = game.world().get::<Transform>(walk[name].0).unwrap();
            let o = game.world().get::<Transform>(upper[name].0).unwrap();
            close(m, editor.world().get::<Transform>(visible[name].0).unwrap());
            if !inside || weight == 0.0 {
                close(m, b);
                let actual = game.world().get::<GlobalTransform>(e).unwrap().to_matrix();
                let expected = game
                    .world()
                    .get::<GlobalTransform>(walk[name].0)
                    .unwrap()
                    .to_matrix();
                assert!(actual.abs_diff_eq(expected, 0.0002), "world pose {name}");
            } else if weight == 1.0 {
                close(m, o);
            } else {
                assert!(
                    m.translation
                        .distance(b.translation.lerp(o.translation, weight))
                        < 0.0002
                );
                // Bevy normalizes the interpolated quaternion. Test a rotation, not its sign.

                let spherical = b.rotation.slerp(o.rotation, weight);
                assert!(
                    m.rotation.dot(spherical).abs() > 0.99999,
                    "interpolated {name}"
                );
            }
            if name == "mixamorig:RightArm" && weight == 1.0 {
                arm_difference = arm_difference.max(m.rotation.angle_between(b.rotation).abs());
            }
            if name == "mixamorig:LeftLeg" {
                if let Some(previous) = last {
                    knee_travel += m.rotation.angle_between(previous).abs();
                }
                last = Some(m.rotation);
            }
        }
    }
    assert!(
        knee_travel > 1.0 && arm_difference > 0.1,
        "the legs walked and the overlay changed the arm"
    );
    assert!(!is_line || (speeds_seen == [true; 3] && footfalls > 0));
    assert!(!editor.world().resource::<AnimationGraphDoc>().dirty);
}

#[test]
fn graph_keeps_the_1d_samples_when_adding_editing_or_removing_a_layer() {
    let (mut app, project) = editor_in_a_fresh_project();
    fixture(project.path());
    call(
        &mut app,
        "animation.graph.open",
        &[("path", LINE_GRAPH.into())],
    );
    let name = ("name", "WalkRunTyping".into());
    let original = app.world().resource::<AnimationGraphDoc>().def.clone();
    call(
        &mut app,
        "animation.graph.configure_overlay",
        &[name.clone(), ("remove", true.into())],
    );
    let base = app.world().resource::<AnimationGraphDoc>().def.clone();
    assert!(base.states[0].blend_overlay.is_none());
    assert_eq!(base.states[0].motion, original.states[0].motion);
    call(
        &mut app,
        "animation.graph.configure_overlay",
        &[
            name.clone(),
            ("overlay", "jan/jan.gltf#typing".into()),
            ("subtree", SPINE.into()),
            ("parameter", "upper_weight".into()),
        ],
    );
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, original);
    call(
        &mut app,
        "animation.graph.configure_overlay",
        &[name.clone(), ("parameter", "speed".into())],
    );
    call(
        &mut app,
        "animation.graph.set_blend_parameter",
        &[name.clone(), ("parameter", "upper_weight".into())],
    );
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, original);
    call(
        &mut app,
        "animation.graph.edit_blend_point",
        &[
            name.clone(),
            ("action", "set".into()),
            ("index", 1_i64.into()),
            ("threshold", 2.0_f64.into()),
        ],
    );
    let edited = app.world().resource::<AnimationGraphDoc>().def.clone();
    assert_ne!(edited.states[0].motion, original.states[0].motion);
    assert_eq!(
        edited.states[0].blend_overlay,
        original.states[0].blend_overlay
    );
    call(&mut app, "history.undo", &[]);
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, original);
    call(&mut app, "animation.graph.save", &[]);
    call(
        &mut app,
        "animation.graph.open",
        &[("path", LINE_GRAPH.into())],
    );
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, original);
}

#[test]
fn a_single_clip_layer_can_upgrade_its_base_through_the_graph_button() {
    use jackdaw_feathers::button::ButtonOperatorCall;
    let (mut app, project) = editor_in_a_fresh_project();
    fixture(project.path());
    call(&mut app, "animation.graph.open", &[("path", GRAPH.into())]);
    let original = app.world().resource::<AnimationGraphDoc>().def.clone();
    app.world_mut()
        .spawn(jackdaw_editor_animation::animation_graph_window_content());
    let node = app
        .world_mut()
        .query_filtered::<Entity, With<jackdaw_editor_animation::graph_doc::GraphStateNode>>()
        .single(app.world())
        .unwrap();
    app.world_mut()
        .resource_mut::<jackdaw_node_graph::GraphSelection>()
        .entities = vec![node];
    app.update();
    app.update();
    let action = app
        .world_mut()
        .query::<(Entity, &ButtonOperatorCall)>()
        .iter(app.world())
        .find(|(_, b)| {
            b.id == "animation.graph.set_blend_parameter"
                && b.params
                    .iter()
                    .any(|(k, v)| k == "parameter" && v == &"speed".into())
        })
        .expect("speed button beside existing layer")
        .0;
    app.world_mut()
        .trigger(bevy::ui_widgets::Activate { entity: action });
    app.update();
    app.update();
    let state = &app.world().resource::<AnimationGraphDoc>().def.states[0];
    let AnimationMotion::Blend1d { parameter, points } = &state.motion else {
        panic!("expected 1D base")
    };
    assert_eq!(parameter, "speed");
    assert_eq!(points[0].clip.clip, "walk");
    assert_eq!(points.len(), 1);
    let layer = state.blend_overlay.as_ref().unwrap();
    assert_eq!(
        (
            layer.clip.clip.as_str(),
            layer.subtree.as_str(),
            layer.weight_parameter.as_str()
        ),
        ("typing", SPINE, "upper_weight")
    );
    call(&mut app, "history.undo", &[]);
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, original);
}

#[test]
fn graph_keeps_triangle_axes_vertices_and_overlay_independent() {
    let (mut app, project) = editor_in_a_fresh_project();
    fixture(project.path());
    call(
        &mut app,
        "animation.graph.open",
        &[("path", TRIANGLE_GRAPH.into())],
    );
    let original = app.world().resource::<AnimationGraphDoc>().def.clone();
    let state = ("name", "Pose".into());
    call(
        &mut app,
        "animation.graph.configure_overlay",
        &[state.clone(), ("remove", true.into())],
    );
    let pure = app.world().resource::<AnimationGraphDoc>().def.clone();
    assert_eq!(pure.states[0].motion, original.states[0].motion);
    assert!(pure.states[0].blend_overlay.is_none());
    // Attach through the selected Graph state and the Library, as in the dock.
    app.world_mut()
        .spawn(jackdaw_editor_animation::animation_graph_window_content());
    let node = app
        .world_mut()
        .query_filtered::<Entity, With<jackdaw_editor_animation::graph_doc::GraphStateNode>>()
        .single(app.world())
        .unwrap();
    app.world_mut()
        .resource_mut::<jackdaw_node_graph::GraphSelection>()
        .entities = vec![node];
    {
        let mut panel = app
            .world_mut()
            .resource_mut::<jackdaw_editor_animation::AnimationPanelState>();
        panel.file = Some("jan/jan.gltf".into());
        panel.clip = Some("typing".into());
    }
    app.update();
    app.update();
    let find = |app: &mut App, name: &str| {
        app.world_mut()
            .query::<(Entity, &Name)>()
            .iter(app.world())
            .find(|(_, n)| n.as_str() == name)
            .unwrap()
            .0
    };
    let root = find(&mut app, "Layer Bone subtree field");
    let apply = find(&mut app, "Apply subtree layer");
    app.world_mut()
        .entity_mut(root)
        .insert(jackdaw_feathers::text_edit::TextEditValue(SPINE.into()));
    app.world_mut()
        .trigger(bevy::ui_widgets::Activate { entity: apply });
    app.update();
    app.update();
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, original);
    for axis in ["walk", "dance"] {
        call(
            &mut app,
            "animation.graph.configure_overlay",
            &[state.clone(), ("parameter", axis.into())],
        );
    }
    for axis in ["x_parameter", "y_parameter"] {
        call(
            &mut app,
            "animation.graph.configure_triangle",
            &[state.clone(), (axis, "upper_weight".into())],
        );
    }
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, original);
    call(
        &mut app,
        "animation.graph.edit_triangle_sample",
        &[
            state.clone(),
            ("index", 1_i64.into()),
            ("x", 2.0_f64.into()),
        ],
    );
    call(
        &mut app,
        "animation.graph.configure_triangle",
        &[state.clone(), ("x_parameter", "walk_amount".into())],
    );
    let edited = app.world().resource::<AnimationGraphDoc>().def.clone();
    assert_ne!(edited.states[0].motion, original.states[0].motion);
    assert_eq!(
        edited.states[0].blend_overlay,
        original.states[0].blend_overlay
    );
    call(&mut app, "history.undo", &[]);
    call(&mut app, "history.undo", &[]);
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, original);
    call(&mut app, "animation.graph.save", &[]);
    call(
        &mut app,
        "animation.graph.open",
        &[("path", TRIANGLE_GRAPH.into())],
    );
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, original);
}

#[test]
fn triangle_overlay_sweeps_edges_and_interior_independently_in_editor_and_game() {
    let (mut editor, project) = editor_in_a_fresh_project();
    fixture(project.path());
    call(
        &mut editor,
        "animation.graph.open",
        &[("path", TRIANGLE_GRAPH.into())],
    );
    let def = editor.world().resource::<AnimationGraphDoc>().def.clone();
    let mut game = jackdaw_editor_core::testing::ambient_app(AssetPlugin {
        file_path: project.path().join("assets").to_string_lossy().into_owned(),
        ..default()
    });
    game.add_plugins(AnimationRuntimePlugin);
    game.finish();
    game.cleanup();
    let preview = spawn(&mut editor, TRIANGLE_GRAPH, None);
    let actor = spawn(&mut game, TRIANGLE_GRAPH, None);
    let mut pure = def.clone();
    let overlay = pure.states[0].blend_overlay.take().unwrap();
    let control = spawn(&mut game, TRIANGLE_GRAPH, Some(pure.clone()));
    pure.states[0].motion = AnimationMotion::Clip(overlay.clip);
    let typing = spawn(&mut game, TRIANGLE_GRAPH, Some(pure));
    settle(&mut editor, &[preview]);
    settle(&mut game, &[actor, control, typing]);
    util::select_graph_preview(&mut editor, preview);
    let [mixed, base, upper] = [actor, control, typing].map(|r| bones(&game, r));
    let visible = bones(&editor, preview);
    assert_eq!(mixed.len(), 65);
    assert_eq!(mixed.values().filter(|p| !p.1).count(), 11);
    let pose_weights = |app: &App, rig: Entity| {
        let b = app.world().get::<AnimationGraphBound>(rig).unwrap();
        b.triangle_weights(
            app.world().get::<AnimationPlayer>(b.player).unwrap(),
            "Pose",
        )
        .unwrap()
    };
    // Travel along all three edges, then through the centre and across each boundary.
    let mut sweep = Vec::new();
    for (u, v) in [(Vec3::X, Vec3::Y), (Vec3::Y, Vec3::Z), (Vec3::Z, Vec3::X)] {
        for i in 0..=8 {
            let w = u.lerp(v, i as f32 / 8.0);
            sweep.push((Vec2::new(w.y, w.z), w));
        }
    }
    let centre = Vec3::splat(1. / 3.);
    sweep.push((Vec2::splat(1. / 3.), centre));
    for (inside, outside, edge) in [
        (
            Vec2::new(0.5, 0.0001),
            Vec2::new(0.5, -0.2),
            Vec3::new(0.5, 0.5, 0.),
        ),
        (
            Vec2::new(0.0001, 0.5),
            Vec2::new(-0.2, 0.5),
            Vec3::new(0.5, 0., 0.5),
        ),
        (
            Vec2::splat(0.49995),
            Vec2::splat(0.7),
            Vec3::new(0., 0.5, 0.5),
        ),
    ] {
        sweep.push((
            inside,
            Vec3::new(1. - inside.x - inside.y, inside.x, inside.y),
        ));
        sweep.push((outside, edge));
    }
    let mut changed_upper = false;
    for (i, (xy, expected)) in sweep.into_iter().enumerate() {
        // Freeze when editing controls, then advance both apps by one equal frame.
        editor.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
        call(
            &mut editor,
            "animation.graph.preview_triangle",
            &[
                ("name", "Pose".into()),
                ("x", f64::from(xy.x).into()),
                ("y", f64::from(xy.y).into()),
            ],
        );
        for r in [actor, control] {
            let mut p = game.world_mut().get_mut::<AnimationParams>(r).unwrap();
            p.set_float("walk", xy.x);
            p.set_float("dance", xy.y);
        }
        let dt = Duration::from_secs_f64(1. / 30.);
        for (k, weight) in [0.0_f32, 0.5, 1.0].into_iter().enumerate() {
            let advance = if k == 0 { dt } else { Duration::ZERO };
            editor.insert_resource(TimeUpdateStrategy::ManualDuration(advance));
            game.insert_resource(TimeUpdateStrategy::ManualDuration(advance));
            call(
                &mut editor,
                "animation.graph.set_param",
                &[
                    ("name", "upper_weight".into()),
                    ("value", f64::from(weight).into()),
                ],
            );
            game.world_mut()
                .get_mut::<AnimationParams>(actor)
                .unwrap()
                .set_float("upper_weight", weight);
            game.update();
            for (app, rig) in [(&editor, preview), (&game, actor), (&game, control)] {
                assert!(
                    Vec3::from_array(pose_weights(app, rig)).abs_diff_eq(expected, 2e-5),
                    "base weights at sample {i}, layer {weight}"
                );
            }
            let b = game.world().get::<AnimationGraphBound>(actor).unwrap();
            assert_eq!(
                b.overlay_weight(
                    game.world().get::<AnimationPlayer>(b.player).unwrap(),
                    "Pose"
                ),
                Some(weight)
            );
            for (name, &(joint, inside)) in &mixed {
                let m = game.world().get::<Transform>(joint).unwrap();
                let b = game.world().get::<Transform>(base[name].0).unwrap();
                let o = game.world().get::<Transform>(upper[name].0).unwrap();
                close(m, editor.world().get::<Transform>(visible[name].0).unwrap());
                if !inside || weight == 0. {
                    close(m, b);
                    assert!(
                        game.world()
                            .get::<GlobalTransform>(joint)
                            .unwrap()
                            .to_matrix()
                            .abs_diff_eq(
                                game.world()
                                    .get::<GlobalTransform>(base[name].0)
                                    .unwrap()
                                    .to_matrix(),
                                0.0002
                            ),
                        "world pose {name}"
                    );
                } else if weight == 1. {
                    close(m, o);
                    changed_upper |= m.rotation.angle_between(b.rotation).abs() > 0.1;
                } else {
                    assert!(
                        m.rotation.dot(b.rotation.slerp(o.rotation, weight)).abs() > 0.99999,
                        "sample {i}, {name}"
                    );
                    assert!(
                        m.translation
                            .abs_diff_eq(b.translation.lerp(o.translation, weight), 0.0002)
                    );
                    assert!(m.scale.abs_diff_eq(b.scale.lerp(o.scale, weight), 0.0001));
                }
            }
        }
    }
    assert!(changed_upper);
    assert_eq!(editor.world().resource::<AnimationGraphDoc>().def, def);
    assert!(!editor.world().resource::<AnimationGraphDoc>().dirty);
}

#[test]
fn switching_a_layered_base_to_a_triangle_preserves_its_layer() {
    let (mut app, project) = editor_in_a_fresh_project();
    fixture(project.path());
    for path in [GRAPH, LINE_GRAPH] {
        call(&mut app, "animation.graph.open", &[("path", path.into())]);
        let old = app.world().resource::<AnimationGraphDoc>().def.clone();
        let name = old.entry.clone();
        call(
            &mut app,
            "animation.graph.configure_overlay",
            &[
                ("name", name.clone().into()),
                ("parameter", "blend_x".into()),
            ],
        );
        call(
            &mut app,
            "animation.graph.configure_triangle",
            &[("name", name.clone().into())],
        );
        let state = app
            .world()
            .resource::<AnimationGraphDoc>()
            .state(&name)
            .unwrap();
        let AnimationMotion::Blend2d {
            x_parameter,
            y_parameter,
            points,
        } = &state.motion
        else {
            panic!("expected a triangle")
        };
        assert_ne!(x_parameter, "blend_x");
        assert_ne!(x_parameter, y_parameter);
        assert_eq!(points.len(), 3);
        let (clip, subtree, weight) = state.overlay_settings().unwrap();
        assert_eq!(
            (clip.clip.as_str(), subtree, weight),
            ("typing", SPINE, "blend_x")
        );
        call(&mut app, "history.undo", &[]);
        call(&mut app, "history.undo", &[]);
        assert_eq!(app.world().resource::<AnimationGraphDoc>().def, old);
    }
}

#[test]
fn multi_point_graph_crosses_its_shared_edge_with_independent_overlay_in_game_and_preview() {
    let (mut editor, project) = editor_in_a_fresh_project();
    fixture(project.path());
    call(
        &mut editor,
        "animation.graph.open",
        &[("path", MULTI_GRAPH.into())],
    );
    let def = editor.world().resource::<AnimationGraphDoc>().def.clone();
    let mut reference = def.clone();
    let layer = reference.states[0].blend_overlay.take().unwrap();
    let mut game = jackdaw_editor_core::testing::ambient_app(AssetPlugin {
        file_path: project.path().join("assets").to_string_lossy().into_owned(),
        ..default()
    });
    game.add_plugins(AnimationRuntimePlugin);
    game.finish();
    game.cleanup();
    let preview = spawn(&mut editor, MULTI_GRAPH, None);
    let actor = spawn(&mut game, MULTI_GRAPH, None);
    let control = spawn(&mut game, MULTI_GRAPH, Some(reference.clone()));
    reference.states[0].motion = AnimationMotion::Clip(layer.clip);
    let typing = spawn(&mut game, MULTI_GRAPH, Some(reference));
    settle(&mut editor, &[preview]);
    settle(&mut game, &[actor, control, typing]);
    util::select_graph_preview(&mut editor, preview);
    let [mixed, base, upper] = [actor, control, typing].map(|r| bones(&game, r));
    let visible = bones(&editor, preview);
    let mut sweep = Vec::new();
    let d = Vec2::new(1., 1.25);
    for (p, expected) in [
        (Vec2::ZERO, [1., 0., 0., 0.]),
        (Vec2::X, [0., 1., 0., 0.]),
        (Vec2::Y, [0., 0., 1., 0.]),
        (d, [0., 0., 0., 1.]),
        (Vec2::new(2., 0.625), [0., 0.5, 0., 0.5]),
    ] {
        sweep.push((p, expected));
    }
    // Approach the common B–C edge at several locations from both faces.
    for part in [0.25, 0.5, 0.75] {
        let edge = Vec2::X.lerp(Vec2::Y, part);
        for t in [-0.5_f32, -0.1, -0.0001, 0.0, 0.0001, 0.1, 0.5] {
            let u = t.abs();
            let p = edge.lerp(if t < 0.0 { Vec2::ZERO } else { d }, u);
            sweep.push((
                p,
                [
                    (-t).max(0.),
                    (1. - u) * (1. - part),
                    (1. - u) * part,
                    t.max(0.),
                ],
            ));
        }
    }
    assert_eq!(mixed.len(), 65);
    let mut previous: Option<(Vec2, BTreeMap<String, Transform>)> = None;
    let mut distinct = false;
    for (xy, expected) in sweep {
        call(
            &mut editor,
            "animation.graph.preview_triangle",
            &[
                ("name", "Pose".into()),
                ("x", f64::from(xy.x).into()),
                ("y", f64::from(xy.y).into()),
            ],
        );
        for rig in [control, actor] {
            let mut p = game.world_mut().get_mut::<AnimationParams>(rig).unwrap();
            p.set_float("walk", xy.x);
            p.set_float("dance", xy.y);
        }
        let mut half_pose = BTreeMap::new();
        for weight in [0.0_f32, 0.5, 1.0] {
            call(
                &mut editor,
                "animation.graph.set_param",
                &[
                    ("name", "upper_weight".into()),
                    ("value", f64::from(weight).into()),
                ],
            );
            game.world_mut()
                .get_mut::<AnimationParams>(actor)
                .unwrap()
                .set_float("upper_weight", weight);
            // Compare at a fixed nonzero clip time, so crossing the edge is
            // the only source of pose differences between adjacent samples.
            for (app, rigs) in [
                (&mut editor, &[preview][..]),
                (&mut game, &[actor, control, typing][..]),
            ] {
                for &rig in rigs {
                    let e = app.world().get::<AnimationGraphBound>(rig).unwrap().player;
                    for (_, clip) in app
                        .world_mut()
                        .get_mut::<AnimationPlayer>(e)
                        .unwrap()
                        .playing_animations_mut()
                    {
                        clip.set_seek_time(0.21);
                    }
                }
                app.update();
            }
            for (app, r, layered) in [
                (&editor, preview, true),
                (&game, actor, true),
                (&game, control, false),
            ] {
                let bound = app.world().get::<AnimationGraphBound>(r).unwrap();
                let player = app.world().get::<AnimationPlayer>(bound.player).unwrap();
                let w = bound.sample_weights_2d(player, "Pose").unwrap();
                assert_eq!(w.len(), 4);
                assert!(
                    w.iter().zip(expected).all(|(a, b)| (*a - b).abs() < 2e-5),
                    "point {xy:?}, expected {expected:?}, got {w:?}"
                );
                if layered {
                    assert_eq!(bound.overlay_weight(player, "Pose"), Some(weight));
                }
            }
            for (name, &(e, inside)) in &mixed {
                let m = game.world().get::<Transform>(e).unwrap();
                let b = game.world().get::<Transform>(base[name].0).unwrap();
                let o = game.world().get::<Transform>(upper[name].0).unwrap();
                close(m, editor.world().get::<Transform>(visible[name].0).unwrap());
                if !inside || weight == 0.0 {
                    close(m, b);
                    assert!(
                        game.world()
                            .get::<GlobalTransform>(e)
                            .unwrap()
                            .to_matrix()
                            .abs_diff_eq(
                                game.world()
                                    .get::<GlobalTransform>(base[name].0)
                                    .unwrap()
                                    .to_matrix(),
                                0.0002
                            )
                    );
                } else if weight == 1.0 {
                    close(m, o);
                    distinct |= m.rotation.dot(b.rotation).abs() < 0.99;
                } else {
                    assert!(m.rotation.dot(b.rotation.slerp(o.rotation, weight)).abs() > 0.99999);
                    assert!(
                        m.translation
                            .abs_diff_eq(b.translation.lerp(o.translation, weight), 0.0002)
                    );
                }
                if weight == 0.5 {
                    half_pose.insert(name.clone(), *m);
                }
            }
        }
        if let Some((last, saved)) = &previous
            && xy.distance(*last) < 0.001
        {
            for (name, m) in &half_pose {
                assert!(
                    m.rotation.angle_between(saved[name].rotation).abs() < 0.003,
                    "edge rotation {name}"
                );
                assert!(
                    m.translation.distance(saved[name].translation) < 0.01,
                    "edge position {name}"
                );
                assert!(m.scale.distance(saved[name].scale) < 0.001);
            }
        }
        previous = Some((xy, half_pose));
    }
    assert!(distinct);
    assert_eq!(editor.world().resource::<AnimationGraphDoc>().def, def);
    assert!(!editor.world().resource::<AnimationGraphDoc>().dirty);
}

#[test]
fn multi_point_graph_add_remove_and_move_preserve_overlay_history_and_saved_topology() {
    use jackdaw_feathers::button::ButtonOperatorCall;
    let (mut app, project) = editor_in_a_fresh_project();
    fixture(project.path());
    call(
        &mut app,
        "animation.graph.open",
        &[("path", TRIANGLE_GRAPH.into())],
    );
    let original = app.world().resource::<AnimationGraphDoc>().def.clone();
    app.world_mut()
        .spawn(jackdaw_editor_animation::animation_graph_window_content());
    let state_node = app
        .world_mut()
        .query_filtered::<Entity, With<jackdaw_editor_animation::graph_doc::GraphStateNode>>()
        .single(app.world())
        .unwrap();
    app.world_mut()
        .resource_mut::<jackdaw_node_graph::GraphSelection>()
        .entities = vec![state_node];
    {
        let mut library = app
            .world_mut()
            .resource_mut::<jackdaw_editor_animation::AnimationPanelState>();
        library.file = Some("jan/jan.gltf".into());
        library.clip = Some("run".into());
    }
    app.update();
    app.update();
    let activate = |app: &mut App, action: &'static str, index: Option<i64>| {
        let button = app
            .world_mut()
            .query::<(Entity, &ButtonOperatorCall)>()
            .iter(app.world())
            .find(|(_, b)| {
                b.id == "animation.graph.edit_triangle_sample"
                    && b.params
                        .iter()
                        .any(|(key, v)| key == "action" && v == &action.into())
                    && index.is_none_or(|i| {
                        b.params
                            .iter()
                            .any(|(key, v)| key == "index" && v == &i.into())
                    })
            })
            .unwrap()
            .0;
        app.world_mut()
            .trigger(bevy::ui_widgets::Activate { entity: button });
        app.update();
        app.update();
    };
    activate(&mut app, "add", None);
    let added = app.world().resource::<AnimationGraphDoc>().def.clone();
    let AnimationMotion::Blend2d { points, .. } = &added.states[0].motion else {
        unreachable!()
    };
    assert_eq!(points.len(), 4);
    assert_eq!(points[3].clip.clip, "run");
    assert!(points[3].position.distance(Vec2::splat(1. / 3.)) < 1e-6);
    let edit = "animation.graph.edit_triangle_sample";
    call(
        &mut app,
        edit,
        &[
            ("name", "Pose".into()),
            ("index", 3_i64.into()),
            ("x", 0_f64.into()),
            ("y", 0_f64.into()),
        ],
    );
    assert_eq!(
        app.world().resource::<AnimationGraphDoc>().def,
        added,
        "duplicate samples are refused"
    );
    call(
        &mut app,
        edit,
        &[
            ("name", "Pose".into()),
            ("index", 3_i64.into()),
            ("x", 1_f64.into()),
            ("y", 1.25_f64.into()),
        ],
    );
    let moved = app.world().resource::<AnimationGraphDoc>().def.clone();
    assert_ne!(added, moved);
    assert_eq!(
        moved.states[0].blend_overlay,
        original.states[0].blend_overlay
    );
    activate(&mut app, "remove", Some(3));
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, original);
    call(
        &mut app,
        edit,
        &[
            ("name", "Pose".into()),
            ("action", "remove".into()),
            ("index", 2_i64.into()),
        ],
    );
    assert_eq!(
        app.world().resource::<AnimationGraphDoc>().def,
        original,
        "last triangle must survive"
    );
    call(&mut app, "history.undo", &[]);
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, moved);
    call(&mut app, "animation.graph.save", &[]);
    call(
        &mut app,
        "animation.graph.open",
        &[("path", TRIANGLE_GRAPH.into())],
    );
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, moved);
}

#[test]
fn scene_reload_at_interior_point_preserves_every_clip_clock_and_joint() {
    use bevy::world_serialization::WorldAsset;
    const FIVE: &str = "animation/InteriorFiveTyping.animgraph.bsn";
    let (mut editor, project) = editor_in_a_fresh_project();
    fixture(project.path());
    std::fs::copy(
        util::workspace_root().join("assets").join(FIVE),
        project.path().join("assets").join(FIVE),
    )
    .unwrap();
    call(
        &mut editor,
        "animation.graph.open",
        &[("path", FIVE.into())],
    );
    let mut game = jackdaw_editor_core::testing::ambient_app(AssetPlugin {
        file_path: project.path().join("assets").to_string_lossy().into_owned(),
        ..default()
    });
    game.add_plugins(AnimationRuntimePlugin);
    game.finish();
    game.cleanup();
    let preview = spawn(&mut editor, FIVE, None);
    let control = spawn(&mut game, FIVE, None);
    for (app, rig) in [(&mut editor, preview), (&mut game, control)] {
        settle(app, &[rig]);
        let mut params = app.world_mut().get_mut::<AnimationParams>(rig).unwrap();
        params.set_float("walk", 0.5);
        params.set_float("dance", 0.5);
        params.set_float("upper_weight", 0.6);
        let root = app.world().get::<AnimationGraphBound>(rig).unwrap().player;
        for (node, clip) in app
            .world_mut()
            .get_mut::<AnimationPlayer>(root)
            .unwrap()
            .playing_animations_mut()
        {
            clip.set_seek_time(0.1 + node.index() as f32 * 0.037);
        }
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            1. / 30.,
        )));
    }
    util::select_graph_preview(&mut editor, preview);
    let scene = editor
        .world()
        .get::<WorldAssetRoot>(preview)
        .unwrap()
        .0
        .id();
    let reference = bones(&game, control);
    assert_eq!(reference.len(), 65);
    let mesh = |world: &World, root: Entity| {
        world
            .get::<Children>(root)
            .unwrap()
            .iter()
            .find(|&child| {
                world
                    .get::<Name>(child)
                    .is_some_and(|n| n.as_str() == "base_mesh.001")
            })
            .unwrap()
    };
    let initial_player = editor
        .world()
        .get::<AnimationGraphBound>(preview)
        .unwrap()
        .player;
    let mesh_rest = *editor
        .world()
        .get::<Transform>(mesh(editor.world(), initial_player))
        .unwrap();
    for frame in 0..30 {
        let old = editor
            .world()
            .get::<AnimationGraphBound>(preview)
            .unwrap()
            .player;
        let reload = frame == 12 || frame == 25;
        // A disk import publishes clip and GLTF changes as well as the scene.
        // Both individual notifications and their coalesced form must keep
        // every independently seeded clock alive.
        if matches!(frame, 18 | 20 | 25) {
            let source = editor
                .world()
                .get::<jackdaw_animation_runtime::AnimationSources>(preview)
                .unwrap()
                .0[0]
                .clone();
            let clip = editor
                .world()
                .resource::<Assets<bevy::gltf::Gltf>>()
                .get(&source)
                .unwrap()
                .named_animations
                .get("typing")
                .unwrap()
                .id();
            if frame != 20 {
                editor
                    .world_mut()
                    .write_message(AssetEvent::<bevy::gltf::Gltf>::Modified { id: source.id() });
            }
            if frame != 18 {
                editor
                    .world_mut()
                    .write_message(AssetEvent::<AnimationClip>::Modified { id: clip });
            }
        }
        if reload {
            // Static mesh placement comes from the replacement scene.
            let old_mesh = mesh(editor.world(), old);
            editor
                .world_mut()
                .get_mut::<Transform>(old_mesh)
                .unwrap()
                .translation
                .x += 1.;
            editor
                .world_mut()
                .write_message(AssetEvent::<WorldAsset>::Modified { id: scene });
        }
        editor.update();
        game.update();
        let live = editor.world().get::<AnimationGraphBound>(preview).unwrap();
        assert_eq!(live.player != old, reload);
        if reload {
            assert!(editor.world().get_entity(old).is_err());
            assert_eq!(
                *editor
                    .world()
                    .get::<Transform>(mesh(editor.world(), live.player))
                    .unwrap(),
                mesh_rest
            );
        }
        let player = editor.world().get::<AnimationPlayer>(live.player).unwrap();
        let other = game
            .world()
            .get::<AnimationGraphBound>(control)
            .unwrap()
            .player;
        let expected = game.world().get::<AnimationPlayer>(other).unwrap();
        assert_eq!(
            player.playing_animations().count(),
            expected.playing_animations().count()
        );
        for (node, clip) in expected.playing_animations() {
            assert_eq!(
                player.animation(*node).unwrap().seek_time(),
                clip.seek_time()
            );
        }
        assert_eq!(live.overlay_weight(player, "Pose"), Some(0.6));
        let actual = bones(&editor, preview);
        assert_eq!(actual.len(), 65);
        for (name, (e, _)) in &reference {
            close(
                editor.world().get::<Transform>(actual[name].0).unwrap(),
                game.world().get::<Transform>(*e).unwrap(),
            );
        }
        assert_eq!(
            jackdaw_editor_animation::graph_window::graph_preview_target(editor.world_mut()),
            Some(preview)
        );
    }
}

#[test]
fn repairing_only_a_failed_mask_preserves_the_running_base_and_overlay() {
    let (mut app, project) = editor_in_a_fresh_project();
    fixture(project.path());
    call(
        &mut app,
        "animation.graph.open",
        &[("path", MULTI_GRAPH.into())],
    );
    let def = app.world().resource::<AnimationGraphDoc>().def.clone();
    let mut missing = def.clone();
    missing.states[0].blend_overlay.as_mut().unwrap().subtree = "Hips/Missing".into();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    let live = spawn(&mut app, MULTI_GRAPH, Some(missing));
    let reference = spawn(&mut app, MULTI_GRAPH, Some(def.clone()));
    util::wait_for_jan_rigs(&mut app, &[live, reference], Duration::from_secs(18));
    let source = app
        .world()
        .get::<AnimationGraphSource>(live)
        .unwrap()
        .0
        .clone();
    let installed = app
        .world()
        .get::<AnimationGraphBound>(live)
        .unwrap()
        .graph
        .clone();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        1. / 30.,
    )));
    let mut recovered_frames = 0;
    for f in 0..30 {
        if f == 15 {
            let id = app
                .world()
                .get::<jackdaw_animation_runtime::AnimationSources>(live)
                .unwrap()
                .0[0]
                .id();
            app.world_mut()
                .write_message(AssetEvent::<bevy::gltf::Gltf>::Modified { id });
        }
        if f == 16 || f == 25 {
            app.world_mut()
                .get_mut::<AnimationParams>(live)
                .unwrap()
                .set_float("upper_weight", if f == 16 { 0.35 } else { 0.8 });
        }
        if f == 12 {
            let mut assets = app
                .world_mut()
                .resource_mut::<Assets<AnimationGraphAsset>>();
            let mut asset = assets.get_mut(&source).unwrap();
            asset.def = def.clone();
            asset.def.states[0].position = Vec2::splat(60.);
        }
        app.update();
        let b = app.world().get::<AnimationGraphBound>(live).unwrap();
        assert_eq!(b.graph, installed);
        let actual = app.world().get::<AnimationPlayer>(b.player).unwrap();
        let expected = app
            .world()
            .get::<AnimationPlayer>(
                app.world()
                    .get::<AnimationGraphBound>(reference)
                    .unwrap()
                    .player,
            )
            .unwrap();
        assert_eq!(
            actual.playing_animations().count(),
            expected.playing_animations().count()
        );
        for (node, clip) in expected.playing_animations() {
            assert_eq!(
                actual.animation(*node).unwrap().seek_time(),
                clip.seek_time()
            );
        }
        if f < 12 {
            assert!(b.overlay_weight(actual, "Pose").is_none());
        }
        if f > 14 {
            assert!(b.overlay_weight(actual, "Pose").is_some());
        }
        if let Some(weight) = b.overlay_weight(actual, "Pose") {
            recovered_frames += 1;
            let t = (recovered_frames as f32 / 6.0).min(1.0);
            let requested = app
                .world()
                .get::<AnimationParams>(live)
                .unwrap()
                .float("upper_weight");
            assert!((weight - requested * t * t * (3.0 - 2.0 * t)).abs() < 1.0e-5);
        }
    }
    // Other authored edits retain the normal rebuild semantics.
    app.world_mut()
        .resource_mut::<Assets<AnimationGraphAsset>>()
        .get_mut(&source)
        .unwrap()
        .def
        .states[0]
        .speed = 2.;
    for _ in 0..3 {
        app.update();
    }
    assert_ne!(
        installed,
        app.world().get::<AnimationGraphBound>(live).unwrap().graph
    );
}

#[test]
fn composed_pose_graph_roundtrips_and_evaluates_shared_nodes_in_game_and_preview() {
    use jackdaw_animation_runtime::graph::{
        AnimationMotion,
        pose::{PoseNodeKind, PosePlan},
    };
    const PATH: &str = "animation/ComposedTyping.animgraph.bsn";
    let (mut editor, project) = editor_in_a_fresh_project();
    fixture(project.path());
    std::fs::copy(
        util::workspace_root().join("assets").join(PATH),
        project.path().join("assets").join(PATH),
    )
    .unwrap();
    call(
        &mut editor,
        "animation.graph.open",
        &[("path", PATH.into())],
    );
    use jackdaw_animation_runtime::graph::pose_extension::*;
    #[derive(Debug)]
    struct Pass;
    impl PoseKernel for Pass {
        fn evaluate(
            &mut self,
            _: &[(bevy::animation::AnimationTargetId, TrsChannel)],
            inputs: &[PoseInput],
            _: f32,
            out: PoseOutput,
        ) {
            let (PoseInput::Pose(source), PoseOutput::Pose(dest)) = (&inputs[0], out) else {
                panic!("incorrect port types")
            };
            dest.copy_from_slice(source);
        }
    }
    let register = |app: &mut App| {
        let prototype = ExtensionNode {
            kind: "test.identity".into(),
            inputs: vec![PosePort {
                key: "in".into(),
                ty: PoseType::Pose,
            }],
            output: PoseType::Pose,
            settings: "1".into(),
        };
        app.world_mut()
            .resource_mut::<PoseNodeRegistry>()
            .register(PoseRegistration {
                label: "Identity".into(),
                prototype: prototype.clone(),
                compile: |s| {
                    if s == "1" {
                        Ok(Box::new(Pass))
                    } else {
                        Err("invalid config".into())
                    }
                },
            })
            .unwrap();
        prototype
    };
    let prototype = register(&mut editor);
    jackdaw_editor_animation::graph_doc::commit_graph_edit(
        editor.world_mut(),
        "Insert provider",
        |d| {
            let g = d
                .pose_graphs
                .iter_mut()
                .find(|g| g.name == "Layers")
                .unwrap();
            let pass = g.add(PoseNodeKind::Extension(prototype), Vec2::new(100., 100.));
            for l in &mut g.links {
                if l.from == 2 {
                    l.from = pass;
                }
            }
            g.link(2, pass, "in");
        },
    );
    let def = editor.world().resource::<AnimationGraphDoc>().def.clone();
    assert_eq!(def.pose_graphs.len(), 2);
    let plan = PosePlan::compile(&def.pose_graphs, "Layers").unwrap();
    assert_eq!(
        plan.order
            .iter()
            .filter(|(g, n)| *g == "Layers" && matches!(n.kind, PoseNodeKind::Clip(_)))
            .count(),
        1
    );
    assert_eq!(
        plan.order
            .iter()
            .filter(|(_, n)| matches!(n.kind, PoseNodeKind::Override { .. }))
            .count(),
        2
    );
    call(&mut editor, "animation.graph.save", &[]);
    call(
        &mut editor,
        "animation.graph.open",
        &[("path", PATH.into())],
    );
    assert_eq!(editor.world().resource::<AnimationGraphDoc>().def, def);
    let mut game = jackdaw_editor_core::testing::ambient_app(AssetPlugin {
        file_path: project.path().join("assets").to_string_lossy().into_owned(),
        ..default()
    });
    game.add_plugins(AnimationRuntimePlugin);
    game.finish();
    game.cleanup();
    register(&mut game);
    let preview = spawn(&mut editor, PATH, None);
    let live = spawn(&mut game, PATH, None);
    let mut pure = def.clone();
    pure.entry = "Move".into();
    assert!(matches!(
        pure.states[1].motion,
        AnimationMotion::PoseGraph(_)
    ));
    let base = spawn(&mut game, PATH, Some(pure));
    settle(&mut editor, &[preview]);
    settle(&mut game, &[live, base]);
    util::select_graph_preview(&mut editor, preview);
    let [actual, lower] = [live, base].map(|r| bones(&game, r));
    let visible = bones(&editor, preview);
    assert_eq!(actual.len(), 65);
    let mut different = false;
    for (xy, u, h) in [
        (Vec2::new(0.3, 0.1), 0., 0.),
        (Vec2::new(0.6, 0.15), 0.6, 1.),
        (Vec2::new(0.7, 0.2), 1., 0.3),
    ] {
        for (app, rs) in [(&mut editor, vec![preview]), (&mut game, vec![live, base])] {
            for r in rs {
                let mut p = app.world_mut().get_mut::<AnimationParams>(r).unwrap();
                p.set_float("walk", xy.x);
                p.set_float("dance", xy.y);
                p.set_float("upper_weight", u);
                p.set_float("head_weight", h);
            }
            app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
                1. / 30.,
            )));
            for _ in 0..6 {
                app.update();
            }
        }
        for (name, (bone, inside)) in &actual {
            let t = game.world().get::<Transform>(*bone).unwrap();
            close(t, editor.world().get::<Transform>(visible[name].0).unwrap());
            let b = game.world().get::<Transform>(lower[name].0).unwrap();
            if !*inside || u == 0. && h == 0. {
                close(t, b);
            } else if t.rotation.dot(b.rotation).abs() < 0.98 {
                different = true;
            }
        }
    }
    assert!(different);
}

#[test]
fn pose_canvas_delegate_keeps_invalid_wires_in_the_draft_and_undoes_one_edit() {
    use jackdaw_animation_runtime::graph::pose::PoseNodeKind;
    use jackdaw_node_graph::{CanvasEdit, Connection, GraphEditDelegate, GraphNode, NodeGraph};
    let (mut app, project) = editor_in_a_fresh_project();
    fixture(project.path());
    let path = "animation/ComposedTyping.animgraph.bsn";
    let disk = project.path().join("assets").join(path);
    std::fs::copy(util::workspace_root().join("assets").join(path), &disk).unwrap();
    app.world_mut()
        .spawn(jackdaw_editor_animation::animation_graph_window_content());
    call(&mut app, "animation.graph.open", &[("path", path.into())]);
    call(
        &mut app,
        "animation.pose.edit",
        &[("state", "Typing".into())],
    );
    app.update();
    let root = app
        .world_mut()
        .query::<(Entity, &NodeGraph, &GraphEditDelegate)>()
        .iter(app.world())
        .find(|(_, g, _)| g.title == "Layers")
        .unwrap()
        .0;
    let w = app.world_mut();
    let target = w
        .query::<(&Connection, &ChildOf)>()
        .iter(w)
        .find(|(c, p)| {
            p.parent() == root
                && w.get::<GraphNode>(c.target_node)
                    .is_some_and(|n| n.node_type == "pose.output")
        })
        .unwrap()
        .0
        .source_node;
    let delegate = w.get::<GraphEditDelegate>(root).unwrap().0;
    let original = w.resource::<AnimationGraphDoc>().def.clone();
    let before = std::fs::read(&disk).unwrap();
    delegate(w, root, CanvasEdit::Connect(target, 0, target, 0));
    app.update();
    let invalid = &app.world().resource::<AnimationGraphDoc>().def;
    assert!(
        invalid
            .validate_pose_graphs()
            .unwrap_err()
            .contains("Cycle")
    );
    call(&mut app, "animation.graph.save", &[]);
    assert_eq!(std::fs::read(&disk).unwrap(), before);
    call(&mut app, "history.undo", &[]);
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, original);
    call(
        &mut app,
        "animation.pose.edit",
        &[("action", "add".into()), ("kind", "pose.float".into())],
    );
    assert!(
        app.world()
            .resource::<AnimationGraphDoc>()
            .def
            .pose_graphs
            .iter()
            .find(|g| g.name == "Layers")
            .unwrap()
            .nodes
            .iter()
            .any(|n| n.id > 7 && matches!(n.kind, PoseNodeKind::Float(_)))
    );
    call(&mut app, "history.undo", &[]);
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, original);
}

#[test]
fn author_five_point_typing_with_document_owned_canvas_operations() {
    use jackdaw_editor_animation::PoseNodeId;
    use jackdaw_feathers::text_edit::TextEditCommitEvent;
    use jackdaw_node_graph::{CanvasEdit, GraphEditDelegate, GraphSelection};
    let (mut app, project) = editor_in_a_fresh_project();
    fixture(project.path());
    app.world_mut()
        .spawn(jackdaw_editor_animation::animation_graph_window_content());
    call(
        &mut app,
        "animation.graph.new",
        &[("name", "AuthoredPoses".into())],
    );
    for key in ["walk", "dance", "upper_weight"] {
        call(
            &mut app,
            "animation.graph.add_param",
            &[("name", key.into()), ("kind", "float".into())],
        );
    }
    call(
        &mut app,
        "animation.graph.add_state",
        &[
            ("name", "Pose".into()),
            ("clip", "jan/jan.gltf#idle".into()),
        ],
    );
    call(&mut app, "animation.pose.edit", &[("state", "Pose".into())]);
    fn entity(app: &mut App, id: u32) -> Entity {
        app.world_mut()
            .query::<(Entity, &PoseNodeId)>()
            .iter(app.world())
            .find(|(_, v)| v.0 == id)
            .unwrap()
            .0
    }
    fn add(app: &mut App, kind: &str) -> u32 {
        call(
            app,
            "animation.pose.edit",
            &[("action", "add".into()), ("kind", kind.to_owned().into())],
        );
        app.world().resource::<AnimationGraphDoc>().def.pose_graphs[0]
            .nodes
            .last()
            .unwrap()
            .id
    }
    fn select(app: &mut App, id: u32) {
        let e = entity(app, id);
        app.world_mut().resource_mut::<GraphSelection>().entities = vec![e];
        app.update();
    }
    fn field(app: &mut App, id: u32, key: &str, v: &str) {
        select(app, id);
        let name = format!("Pose {id} {key}");
        let e = app
            .world_mut()
            .query::<(Entity, &Name)>()
            .iter(app.world())
            .find(|(_, n)| n.as_str() == name)
            .unwrap()
            .0;
        app.world_mut().trigger(TextEditCommitEvent {
            entity: e,
            text: v.into(),
        });
        app.update();
    }
    fn connect(app: &mut App, a: u32, b: u32, port: u32) {
        let (a, b) = (entity(app, a), entity(app, b));
        let root = app.world().get::<ChildOf>(a).unwrap().parent();
        let delegate = app.world().get::<GraphEditDelegate>(root).unwrap().0;
        delegate(app.world_mut(), root, CanvasEdit::Connect(a, 0, b, port));
        app.update();
    }
    let mut samples = vec![1];
    for label in ["walk", "dance", "run", "typing"] {
        {
            let mut lib = app
                .world_mut()
                .resource_mut::<jackdaw_editor_animation::AnimationPanelState>();
            lib.file = Some("jan/jan.gltf".into());
            lib.clip = Some(label.into());
        }
        samples.push(add(&mut app, "pose.clip"));
    }
    let x = add(&mut app, "pose.float");
    let y = add(&mut app, "pose.float");
    field(&mut app, y, "Parameter", "dance");
    let wt = add(&mut app, "pose.float");
    field(&mut app, wt, "Parameter", "upper_weight");
    let plane = add(&mut app, "pose.plane");
    select(&mut app, plane);
    for _ in 0..2 {
        call(
            &mut app,
            "animation.pose.edit",
            &[("action", "sample".into())],
        );
    }
    for (key, v) in [
        ("sample3.x", "1"),
        ("sample3.y", "1.25"),
        ("sample4.x", "0.5"),
        ("sample4.y", "0.5"),
    ] {
        field(&mut app, plane, key, v);
    }
    connect(&mut app, x, plane, 0);
    connect(&mut app, y, plane, 1);
    for (i, &clip) in samples.iter().enumerate() {
        connect(&mut app, clip, plane, 2 + i as u32);
    }
    let mask = add(&mut app, "pose.override");
    field(&mut app, mask, "Bone subtree", SPINE);
    connect(&mut app, plane, mask, 0);
    connect(&mut app, samples[4], mask, 1);
    connect(&mut app, wt, mask, 2);
    connect(&mut app, mask, 2, 0);
    let expected = app.world().resource::<AnimationGraphDoc>().def.clone();
    expected.validate_pose_graphs().unwrap();
    call(&mut app, "history.undo", &[]);
    assert_ne!(expected, app.world().resource::<AnimationGraphDoc>().def);
    call(&mut app, "history.redo", &[]);
    assert_eq!(expected, app.world().resource::<AnimationGraphDoc>().def);
    call(&mut app, "animation.graph.save", &[]);
    let path = app
        .world()
        .resource::<AnimationGraphDoc>()
        .path
        .clone()
        .unwrap();
    call(&mut app, "animation.graph.open", &[("path", path.into())]);
    assert_eq!(expected, app.world().resource::<AnimationGraphDoc>().def);
    let legacy = jackdaw_editor_animation::graph_doc::read_graph_file(
        app.world(),
        "animation/MultiPoseTyping.animgraph.bsn",
    )
    .unwrap();
    let mut reference = legacy.clone();
    if let AnimationMotion::Blend2d { points, .. } = &mut reference.states[0].motion {
        points.push(jackdaw_animation_runtime::graph::BlendPoint2d {
            position: Vec2::splat(0.5),
            clip: jackdaw_animation_runtime::AnimationClipRef {
                source: "jan/jan.gltf".into(),
                clip: "typing".into(),
            },
        });
    }
    let asset = app
        .world()
        .resource::<AnimationGraphDoc>()
        .path
        .clone()
        .unwrap();
    let (authored, baseline) = (
        spawn(&mut app, &asset, Some(expected)),
        spawn(&mut app, &asset, Some(reference)),
    );
    settle(&mut app, &[authored, baseline]);
    for rig in [authored, baseline] {
        let mut p = app.world_mut().get_mut::<AnimationParams>(rig).unwrap();
        p.set_float("walk", 0.6);
        p.set_float("dance", 0.1);
        p.set_float("upper_weight", 0.65);
    }
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        1. / 30.,
    )));
    let (a, b) = (bones(&app, authored), bones(&app, baseline));
    assert_eq!(a.len(), 65);
    for _ in 0..10 {
        app.update();
        for (n, (e, _)) in &a {
            close(
                app.world().get::<Transform>(*e).unwrap(),
                app.world().get::<Transform>(b[n].0).unwrap(),
            );
        }
    }
}
