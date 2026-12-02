use super::{call, editor_in_a_fresh_project, util};
use bevy::{
    camera::RenderTarget,
    picking::{
        events::{Pointer, PointerDrag, PointerDragEnd},
        pointer::{Location, PointerId},
    },
    prelude::*,
    window::{PrimaryWindow, WindowRef},
    world_serialization::WorldAssetRoot,
};
use jackdaw_animation_runtime::{
    AnimationGraphBound, AnimationGraphRef, AnimationMotion, AnimationParams,
    AnimationRuntimePlugin,
};
use jackdaw_editor_animation::{
    AnimationPanelState,
    graph_doc::{AnimationGraphDoc, GraphStateNode},
};
use jackdaw_feathers::button::ButtonOperatorCall;
use jackdaw_node_graph::GraphSelection;
use std::{path::Path, time::Duration};

const EXAMPLE: &str = "animation/PoseTriangle.animgraph.bsn";

fn copy_fixture(root: &Path) {
    let assets = util::workspace_root().join("assets");
    let dest = root.join("assets");
    std::fs::create_dir_all(dest.join("jan")).unwrap();
    for entry in std::fs::read_dir(assets.join("jan")).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), dest.join("jan").join(entry.file_name())).unwrap();
    }
    std::fs::create_dir_all(dest.join("animation")).unwrap();
    std::fs::copy(assets.join(EXAMPLE), dest.join(EXAMPLE)).unwrap();
}
fn doc(app: &App) -> &AnimationGraphDoc {
    app.world().resource::<AnimationGraphDoc>()
}
fn point(app: &App, index: usize) -> (Vec2, String) {
    let AnimationMotion::Blend2d { points, .. } = &doc(app).state("Pose").unwrap().motion else {
        panic!("expected triangular motion")
    };
    (points[index].position, points[index].clip.clip.clone())
}
fn named(app: &mut App, name: &str) -> Entity {
    app.world_mut()
        .query::<(Entity, &Name)>()
        .iter(app.world())
        .find(|(_, n)| n.as_str() == name)
        .expect(name)
        .0
}
fn activate(app: &mut App, id: &str, index: Option<i64>) {
    let e = app
        .world_mut()
        .query::<(Entity, &ButtonOperatorCall)>()
        .iter(app.world())
        .find(|(_, b)| {
            b.id == id
                && index.is_none_or(|i| {
                    b.params
                        .iter()
                        .any(|(key, v)| key == "index" && v == &i.into())
                })
        })
        .expect("visible action")
        .0;
    app.world_mut()
        .trigger(bevy::ui_widgets::Activate { entity: e });
    app.update();
    app.update();
}

#[test]
fn graph_controls_author_three_points_and_commit_a_drag_once() {
    let (mut app, project) = editor_in_a_fresh_project();
    copy_fixture(project.path());
    call(
        &mut app,
        "animation.graph.new",
        &[("name", "PoseTriangle".into())],
    );
    call(
        &mut app,
        "animation.graph.add_state",
        &[
            ("name", "Pose".into()),
            ("clip", "jan/jan.gltf#idle".into()),
        ],
    );
    app.world_mut()
        .spawn(jackdaw_editor_animation::animation_graph_window_content());
    let state = app
        .world_mut()
        .query_filtered::<Entity, With<GraphStateNode>>()
        .single(app.world())
        .unwrap();
    app.world_mut().resource_mut::<GraphSelection>().entities = vec![state];
    app.update();
    activate(&mut app, "animation.graph.configure_triangle", None);
    for (i, clip) in [(1, "typing"), (2, "dance")] {
        let mut panel = app.world_mut().resource_mut::<AnimationPanelState>();
        panel.file = Some("jan/jan.gltf".into());
        panel.clip = Some(clip.into());
        app.update();
        activate(&mut app, "animation.graph.edit_triangle_sample", Some(i));
    }
    assert_eq!(point(&app, 1).1, "typing");
    assert_eq!(point(&app, 2).1, "dance");
    let vertex = named(&mut app, "Blend vertex B");
    let field = app.world().get::<ChildOf>(vertex).unwrap().parent();
    let mut layout = app.world_mut().get_mut::<ComputedNode>(field).unwrap();
    layout.size = Vec2::new(168., 116.);
    layout.inverse_scale_factor = 1.0;
    let win = app
        .world_mut()
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .single(app.world())
        .unwrap();
    let pointer = Pointer::new(
        PointerId::Mouse,
        Location {
            target: RenderTarget::Window(WindowRef::Primary)
                .normalize(Some(win))
                .unwrap(),
            position: Vec2::ZERO,
        },
    );
    let distance = Vec2::new(-24., 0.);
    app.world_mut().trigger(PointerDrag {
        entity: vertex,
        pointer: pointer.clone(),
        button: PointerButton::Primary,
        delta: distance,
        distance,
    });
    assert_eq!(point(&app, 1).0, Vec2::X);
    app.world_mut().trigger(PointerDragEnd {
        entity: vertex,
        pointer,
        button: PointerButton::Primary,
        distance,
    });
    app.update();
    app.update();
    assert!((point(&app, 1).0.x - 0.8).abs() < 1e-5);
    call(&mut app, "history.undo", &[]);
    assert_eq!(point(&app, 1).0, Vec2::X);
    assert_eq!(point(&app, 2).1, "dance");
    call(&mut app, "history.redo", &[]);
    let moved = point(&app, 1);
    {
        let (key, value) = ("x", 0.0_f64);
        call(
            &mut app,
            "animation.graph.edit_triangle_sample",
            &[
                ("name", "Pose".into()),
                ("index", 1_i64.into()),
                (key, value.into()),
            ],
        );
        assert_eq!(point(&app, 1), moved);
    }
    call(
        &mut app,
        "animation.graph.edit_triangle_sample",
        &[
            ("name", "Pose".into()),
            ("index", 1_i64.into()),
            ("clip", "jan/jan.gltf#missing".into()),
        ],
    );
    assert_eq!(point(&app, 1), moved);
    call(&mut app, "animation.graph.save", &[]);
    let saved = doc(&app).def.clone();
    call(
        &mut app,
        "animation.graph.open",
        &[("path", EXAMPLE.into())],
    );
    assert_eq!(doc(&app).def, saved);
}

fn spawn_rig(app: &mut App) -> Entity {
    let scene = util::jan_scene(app);
    app.world_mut()
        .spawn((
            Name::new("Triangle Rig"),
            WorldAssetRoot(scene),
            Transform::default(),
            AnimationGraphRef {
                path: EXAMPLE.into(),
                ..default()
            },
        ))
        .id()
}
fn sample(app: &mut App, rig: Entity) -> ([f32; 3], Quat) {
    let player = app.world().get::<AnimationGraphBound>(rig).unwrap().player;
    for (_, clip) in app
        .world_mut()
        .get_mut::<AnimationPlayer>(player)
        .unwrap()
        .playing_animations_mut()
    {
        clip.set_seek_time(0.21);
    }
    app.update();
    let bound = app.world().get::<AnimationGraphBound>(rig).unwrap();
    let weights = bound
        .triangle_weights(app.world().get::<AnimationPlayer>(player).unwrap(), "Pose")
        .unwrap();
    let (_, _, transform) = app
        .world_mut()
        .query::<(&Name, &bevy::animation::AnimatedBy, &Transform)>()
        .iter(app.world())
        .find(|(n, owner, _)| n.as_str() == "mixamorig:LeftArm" && owner.0 == player)
        .unwrap();
    (weights, transform.rotation)
}

#[test]
fn pose_triangle_preview_matches_an_independent_game_player() {
    let (mut editor, project) = editor_in_a_fresh_project();
    copy_fixture(project.path());
    call(
        &mut editor,
        "animation.graph.open",
        &[("path", EXAMPLE.into())],
    );
    let definition = doc(&editor).def.clone();
    let mut game = jackdaw_editor_core::testing::ambient_app(AssetPlugin {
        file_path: project.path().join("assets").to_string_lossy().into_owned(),
        ..default()
    });
    game.add_plugins(AnimationRuntimePlugin);
    game.finish();
    game.cleanup();
    let actor = spawn_rig(&mut game);
    let preview = spawn_rig(&mut editor);
    let other = spawn_rig(&mut editor);
    util::wait_for_jan_rigs(&mut game, &[actor], Duration::from_secs(15));
    util::wait_for_jan_rigs(&mut editor, &[preview, other], Duration::from_secs(15));
    util::select_graph_preview(&mut editor, preview);
    for app in [&mut game, &mut editor] {
        app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
            Duration::ZERO,
        ));
    }
    editor
        .world_mut()
        .spawn(jackdaw_editor_animation::animation_graph_window_content());
    let state = editor
        .world_mut()
        .query_filtered::<Entity, With<GraphStateNode>>()
        .single(editor.world())
        .unwrap();
    editor.world_mut().resource_mut::<GraphSelection>().entities = vec![state];
    editor.update();
    let mut poses = Vec::new();
    for (x, y, expected) in [
        (0., 0., [1., 0., 0.]),
        (1., 0., [0., 1., 0.]),
        (0., 1., [0., 0., 1.]),
        (0.5, 0., [0.5, 0.5, 0.]),
        (1. / 3., 1. / 3., [1. / 3.; 3]),
        (0.5, 0.4999, [0.0001, 0.5, 0.4999]),
        (0.5, 0.5001, [0., 0.49995, 0.50005]),
        (1., 1., [0., 0.5, 0.5]),
    ] {
        let field = named(&mut editor, "2D blend field");
        let size = Vec2::new(168.0, 116.0);
        let mut layout = editor.world_mut().get_mut::<ComputedNode>(field).unwrap();
        layout.size = size;
        layout.inverse_scale_factor = 1.0;
        editor
            .world_mut()
            .entity_mut(field)
            .insert(UiGlobalTransform::default());
        let win = editor
            .world_mut()
            .query_filtered::<Entity, With<PrimaryWindow>>()
            .single(editor.world())
            .unwrap();
        let position = Vec2::new((x - 0.5) / 1.4, (0.5 - y) / 1.4) * size;
        let pointer = Pointer::new(
            PointerId::Mouse,
            Location {
                target: RenderTarget::Window(WindowRef::Primary)
                    .normalize(Some(win))
                    .unwrap(),
                position,
            },
        );
        editor.world_mut().trigger(PointerDrag {
            entity: field,
            pointer,
            button: PointerButton::Primary,
            delta: Vec2::ZERO,
            distance: Vec2::ZERO,
        });
        editor.update();
        let mut p = game.world_mut().get_mut::<AnimationParams>(actor).unwrap();
        p.set_float("typing", x);
        p.set_float("dance", y);
        game.update();
        let (a, pa) = sample(&mut editor, preview);
        let (b, pb) = sample(&mut game, actor);
        assert!(Vec3::from_array(a).distance(Vec3::from_array(expected)) < 0.00001);
        assert!(Vec3::from_array(a).distance(Vec3::from_array(b)) < 1e-5);
        assert!(pa.abs_diff_eq(pb, 1e-5) || pa.abs_diff_eq(-pb, 1e-5));
        poses.push(pa);
    }
    assert!(
        poses[0].angle_between(poses[2]) > 0.01,
        "distinct input poses"
    );
    assert!(
        poses[5].angle_between(poses[6]) < 0.003,
        "continuous at the triangle edge"
    );
    let untouched = editor.world().get::<AnimationParams>(other).unwrap();
    assert_eq!(
        (untouched.float("typing"), untouched.float("dance")),
        (0., 0.)
    );
    assert_eq!(doc(&editor).def, definition);
    assert!(!doc(&editor).dirty);
}

#[test]
fn respawning_the_scene_rebinds_the_selected_triangle_rig() {
    use bevy::world_serialization::WorldInstanceSpawner;

    let (mut app, project) = editor_in_a_fresh_project();
    copy_fixture(project.path());
    call(
        &mut app,
        "animation.graph.open",
        &[("path", EXAMPLE.into())],
    );
    let rig = spawn_rig(&mut app);
    util::wait_for_jan_rigs(&mut app, &[rig], Duration::from_secs(15));
    util::select_graph_preview(&mut app, rig);
    call(
        &mut app,
        "animation.graph.preview_triangle",
        &[
            ("name", "Pose".into()),
            ("x", 0.25_f64.into()),
            ("y", 0.5_f64.into()),
        ],
    );
    let old = app.world().get::<AnimationGraphBound>(rig).unwrap().player;
    let scene = app.world().get::<WorldAssetRoot>(rig).unwrap().0.id();
    // The same spawner operation Bevy runs for a Modified world asset.
    app.world_mut()
        .resource_scope(|world, mut spawner: Mut<WorldInstanceSpawner>| {
            spawner.update_spawned_instances(world, &[scene]).unwrap();
        });
    assert!(app.world().get_entity(old).is_err());
    util::wait_for_jan_rigs(&mut app, &[rig], Duration::from_secs(15));
    assert_ne!(
        app.world().get::<AnimationGraphBound>(rig).unwrap().player,
        old
    );
    assert_eq!(
        jackdaw_editor_animation::graph_window::graph_preview_target(app.world_mut()),
        Some(rig)
    );
    assert_eq!(sample(&mut app, rig).0, [0.25, 0.25, 0.5]);
}
