//! Authoring an animation graph: the operators write a file the runtime loader
//! reads back, the canvas and the definition follow each other, and a
//! parameter written in the window reaches the rig previewing it.

use crate::util;

use bevy::prelude::*;
use bevy_animation_bsn::{
    AnimationConditionOp, AnimationGraphDef, AnimationGraphRef, AnimationMotion, AnimationParams,
    parse_animation_graph,
};
use jackdaw_api::prelude::*;
use jackdaw_api_internal::operator::{CallOperatorSettings, ExecutionContext};
use jackdaw_editor_animation::graph_doc::AnimationGraphDoc;
use jackdaw_node_graph::GraphNode;
use jackdaw_scene_types::PropertyValue;

/// An editor holding a project of its own, so the graphs these tests write go
/// to a directory nothing else reads.
fn editor_in_a_fresh_project() -> (App, tempfile::TempDir) {
    let project = tempfile::tempdir().expect("a project directory");
    std::fs::create_dir_all(project.path().join("assets")).expect("an assets directory");
    let mut app = util::editor_test_app();
    open_test_project(&mut app, &project);
    (app, project)
}

fn open_test_project(app: &mut App, project: &tempfile::TempDir) {
    app.world_mut()
        .insert_resource(jackdaw_editor_core::project::ProjectRoot {
            root: project.path().to_path_buf(),
            config: default(),
        });
    app.world_mut()
        .resource_mut::<NextState<jackdaw_editor_core::AppState>>()
        .set(jackdaw_editor_core::AppState::Editor);
    app.update();
}

#[track_caller]
fn call(app: &mut App, id: &'static str, params: &[(&'static str, PropertyValue)]) {
    let mut call = app.world_mut().operator(id).settings(CallOperatorSettings {
        execution_context: ExecutionContext::Invoke,
        creates_history_entry: true,
    });
    for (key, value) in params {
        call = call.param(*key, value.clone());
    }
    let result = call.call().expect("the operator dispatched");
    assert_eq!(result, OperatorResult::Finished, "{id} did not finish");
    app.update();
}

/// Author the same small locomotion graph every test here starts from.
fn author_a_locomotion_graph(app: &mut App) {
    call(
        app,
        "animation.graph.new",
        &[("name", PropertyValue::String("locomotion".into()))],
    );
    call(
        app,
        "animation.graph.add_param",
        &[
            ("name", PropertyValue::String("speed".into())),
            ("kind", PropertyValue::String("float".into())),
        ],
    );
    call(
        app,
        "animation.graph.add_state",
        &[
            ("name", PropertyValue::String("idle".into())),
            ("clip", PropertyValue::String("rig.glb#Idle".into())),
        ],
    );
    call(
        app,
        "animation.graph.add_state",
        &[
            ("name", PropertyValue::String("run".into())),
            ("clip", PropertyValue::String("rig.glb#Run".into())),
            ("speed", PropertyValue::Float(1.5)),
        ],
    );
    call(
        app,
        "animation.graph.add_transition",
        &[
            ("from", PropertyValue::String("idle".into())),
            ("to", PropertyValue::String("run".into())),
            ("when", PropertyValue::String("speed > 0.1".into())),
            ("fade", PropertyValue::Float(0.2)),
        ],
    );
    call(
        app,
        "animation.graph.set_entry",
        &[("name", PropertyValue::String("idle".into()))],
    );
}

/// The graph on disk, read the way the runtime loader reads it.
fn saved_graph(app: &App, project: &tempfile::TempDir) -> AnimationGraphDef {
    let file = project
        .path()
        .join("assets/animation/locomotion.animgraph.bsn");
    let text = std::fs::read_to_string(&file).expect("the graph file was written");
    let registry = app.world().resource::<AppTypeRegistry>().read();
    parse_animation_graph(&text, &registry).expect("the graph file reads back")
}

#[test]
fn graph_import_writes_a_runtime_readable_asset_without_overwriting() {
    let (mut app, project) = editor_in_a_fresh_project();
    let source_root = tempfile::tempdir().unwrap();
    let source = source_root.path().join("hero.animgraph.bsb");
    let def = AnimationGraphDef {
        entry: "Idle".into(),
        states: vec![bevy_animation_bsn::AnimationGraphState {
            name: "Idle".into(),
            ..default()
        }],
        ..default()
    };
    let text = jackdaw_editor_animation::graph_doc::graph_to_bsn(
        &def,
        &app.world().resource::<AppTypeRegistry>().read(),
    );
    std::fs::write(
        &source,
        jackdaw_bsn::document_bytes(&source, &text).unwrap(),
    )
    .unwrap();
    let do_import = |app: &mut App| {
        call(
            app,
            "animation.graph.import",
            &[("path", PropertyValue::from(source.display().to_string()))],
        );
    };
    do_import(&mut app);

    let destination = project.path().join("assets/animation/hero.animgraph.bsn");
    let bytes = std::fs::read(&destination).unwrap();
    let imported = bevy_animation_bsn::graph::decode_animation_graph(
        &bytes,
        &destination,
        &app.world().resource::<AppTypeRegistry>().read(),
    )
    .unwrap();
    assert_eq!(imported, def);
    assert_eq!(
        app.world().resource::<AnimationGraphDoc>().path.as_deref(),
        Some("animation/hero.animgraph.bsn"),
    );

    do_import(&mut app);
    assert_eq!(std::fs::read(&destination).unwrap(), bytes);
}

#[test]
fn upstream_graph_import_edit_and_preview_use_the_saved_bsn_definition() {
    use bevy::world_serialization::WorldAssetRoot;
    use bevy_animation_bsn::{AnimationGraphAsset, AnimationGraphPlayback, AnimationGraphSource};

    let project = tempfile::tempdir().unwrap();
    let upstream = tempfile::tempdir().unwrap();
    let source_assets = upstream.path().join("assets");
    std::fs::create_dir_all(source_assets.join("animation_graphs")).unwrap();
    std::fs::create_dir_all(source_assets.join("animations")).unwrap();
    let project_models = project.path().join("assets/jan");
    std::fs::create_dir_all(&project_models).unwrap();
    for entry in std::fs::read_dir(util::workspace_root().join("assets/jan")).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), project_models.join(entry.file_name())).unwrap();
    }
    let mut app = util::editor_test_app_with_assets(&project.path().join("assets"));
    open_test_project(&mut app, &project);
    let source = source_assets.join("animation_graphs/hero.animgraph.ron");
    let fixture = r#"(
        nodes: [
            (id: "walk", name: "", inner: {
                "bevy_animation_graph::builtin_nodes::ClipNode": (clip: "animations/walk.anim.ron"),
            }),
            (id: "run", name: "", inner: {
                "bevy_animation_graph::builtin_nodes::ClipNode": (clip: "animations/run.anim.ron"),
            }),
            (id: "blend", name: "Move", inner: {
                "bevy_animation_graph::builtin_nodes::BlendNode": (
                    mode: LinearInterpolate, sync_mode: NoSync, use_bone_mask: false,
                ),
            }),
            (id: "loop", name: "", inner: {
                "bevy_animation_graph::builtin_nodes::LoopNode": (interpolation_period: 0.0),
            }),
        ],
        edges_inverted: {
            NodeData("blend", "pose_a"): NodeData("walk", "pose"),
            NodeTime("blend", "time_a"): NodeTime("walk"),
            NodeData("blend", "pose_b"): NodeData("run", "pose"),
            NodeTime("blend", "time_b"): NodeTime("run"),
            NodeData("blend", "factor"): InputData(Passthrough("speed")),
            NodeData("loop", "pose"): NodeData("blend", "pose"),
            NodeTime("loop", "time"): NodeTime("blend"),
            OutputData("pose"): NodeData("loop", "pose"),
            OutputTime: NodeTime("loop"),
        },
        default_data: { Passthrough("speed"): F32(0.25) },
        editor_metadata: (node_positions: { "blend": (260.0, 180.0) }),
    )"#;
    for clip in ["walk", "run"] {
        std::fs::write(
            source_assets.join(format!("animations/{clip}.anim.ron")),
            format!(
                "(source: GltfNamed(path: \"jan/jan.gltf\", animation_name: \"{clip}\"), skeleton: \"jan.skn.ron\")"
            ),
        )
        .unwrap();
    }
    let do_import = |app: &mut App| {
        call(
            app,
            "animation.graph.import",
            &[("path", source.display().to_string().into())],
        );
    };
    let path = "animation/hero.animgraph.bsn";
    let destination = project.path().join("assets").join(path);
    std::fs::write(&source, fixture.replace("LoopNode", "FlipLRNode")).unwrap();
    do_import(&mut app);
    assert!(!destination.exists());
    assert!(app.world().resource::<AnimationGraphDoc>().path.is_none());

    std::fs::write(&source, fixture).unwrap();
    do_import(&mut app);
    assert!(jackdaw_editor_animation::graph_doc::graph_files(app.world()).contains(&path.into()));
    let saved = jackdaw_editor_animation::graph_doc::read_graph_file(app.world(), path).unwrap();
    assert_eq!(saved.entry, "Move");
    assert_eq!(saved.states[0].position, Vec2::new(260.0, 180.0));
    assert_eq!(saved.parameters[0].default, 0.25);
    assert!(saved.states[0].looped);
    let AnimationMotion::Blend1d { parameter, points } = &saved.states[0].motion else {
        panic!("expected the imported two-clip blend");
    };
    assert_eq!(parameter, "speed");
    assert_eq!(points[0].clip.clip, "walk");
    assert_eq!(points[1].clip.clip, "run");

    app.world_mut()
        .spawn(jackdaw_editor_animation::animation_graph_window_content());
    let scene = util::jan_scene(&mut app);
    let rig = app
        .world_mut()
        .spawn((
            WorldAssetRoot(scene),
            Transform::default(),
            AnimationGraphRef {
                path: path.into(),
                ..default()
            },
        ))
        .id();
    util::wait_for_jan_rigs(&mut app, &[rig], std::time::Duration::from_secs(15));
    let original = app
        .world()
        .get::<AnimationGraphSource>(rig)
        .unwrap()
        .0
        .clone();
    util::select_graph_preview(&mut app, rig);

    call(
        &mut app,
        "animation.graph.set_state",
        &[("name", "Move".into()), ("rename", "Previewed".into())],
    );
    jackdaw_editor_core::testing::update_until(
        &mut app,
        "the imported rig drives the renamed state from the draft",
        std::time::Duration::from_secs(15),
        |app| {
            app.world()
                .get::<AnimationGraphPlayback>(rig)
                .is_some_and(|playback| playback.state == "Previewed")
        },
    );
    assert_ne!(
        app.world().get::<AnimationGraphSource>(rig).unwrap().0,
        original
    );
    assert_eq!(
        app.world()
            .resource::<Assets<AnimationGraphAsset>>()
            .get(&original)
            .unwrap()
            .def,
        saved,
    );

    call(&mut app, "animation.graph.save", &[]);
    jackdaw_editor_core::testing::update_until(
        &mut app,
        "the draft hands the rig back to the reloaded BSN asset",
        std::time::Duration::from_secs(15),
        |app| {
            let world = app.world();
            world
                .get::<AnimationGraphSource>(rig)
                .is_some_and(|source| source.0 == original)
                && world
                    .resource::<Assets<AnimationGraphAsset>>()
                    .get(&original)
                    .is_some_and(|asset| asset.def.entry == "Previewed")
        },
    );
    call(&mut app, "animation.graph.open", &[("path", path.into())]);
    assert_eq!(
        app.world().resource::<AnimationGraphDoc>().def.entry,
        "Previewed"
    );
    assert_eq!(
        app.world().resource::<AnimationGraphDoc>().def.states[0].motion,
        saved.states[0].motion
    );
}

#[test]
fn native_pose_graph_uses_the_canvas_and_saves_a_registered_node() {
    use bevy_animation_bsn::upstream::{
        UpstreamAnimationDocument, UpstreamAssetKind,
        engine::{
            builtin_nodes::f32::add_f32::AddF32,
            core::{
                animation_graph::{
                    AnimationGraph, GraphInputPin, SourcePin, TargetPin,
                    serial::AnimationGraphDeserializer,
                },
                animation_graph_player::AnimationGraphPlayer,
                edge_data::DataSpec,
            },
        },
    };
    use jackdaw_node_graph::{CanvasEdit, GraphEditDelegate, NodePalette};

    let project = tempfile::tempdir().unwrap();
    let assets = project.path().join("assets");
    let models = assets.join("jan");
    std::fs::create_dir_all(&models).unwrap();
    for entry in std::fs::read_dir(util::workspace_root().join("assets/jan")).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), models.join(entry.file_name())).unwrap();
    }
    let mut app = util::editor_test_app_with_assets(&assets);
    util::fixed_frame_clock(&mut app);
    open_test_project(&mut app, &project);
    let path = "pose.posegraph.bsn";
    let file = assets.join(path);
    {
        let registry = app.world().resource::<AppTypeRegistry>().read();
        let mut graph = AnimationGraph::new();
        for (pin, value) in [("a", 2.0_f32), ("b", 3.0)] {
            let pin = GraphInputPin::passthrough(pin);
            graph.add_input_data(pin.clone(), DataSpec::F32);
            graph.set_default_data(pin, value.into());
        }
        graph.add_output_data("result".into(), DataSpec::F32);
        graph.add_edge(
            SourcePin::InputData(GraphInputPin::passthrough("a")),
            TargetPin::OutputData("result".into()),
        );
        let document = UpstreamAnimationDocument::from_graph(&graph, &registry).unwrap();
        std::fs::write(&file, document.encode(&file, &registry).unwrap()).unwrap();
        for (kind, filename, source) in [
            (
                UpstreamAssetKind::Skeleton,
                "jan.skn.bsn",
                r#"(source: Gltf(source: "jan/jan.gltf", label: "Scene0"))"#,
            ),
            (
                UpstreamAssetKind::Scene,
                "jan.animscn.bsn",
                r#"(source: "jan/jan.gltf#Scene0", animation_graph: "pose.posegraph.bsn", skeleton: "jan.skn.bsn")"#,
            ),
        ] {
            let file = assets.join(filename);
            let document = UpstreamAnimationDocument::new(kind, source.to_owned()).unwrap();
            std::fs::write(&file, document.encode(&file, &registry).unwrap()).unwrap();
        }
    }

    app.world_mut()
        .spawn(jackdaw_editor_animation::animation_graph_window_content());
    call(&mut app, "animation.graph.open", &[("path", path.into())]);
    jackdaw_editor_core::testing::update_until(
        &mut app,
        "the upstream graph canvas appears",
        std::time::Duration::from_secs(15),
        |app| {
            let world = app.world_mut();
            let mut canvases =
                world.query_filtered::<Entity, (With<NodePalette>, With<GraphEditDelegate>)>();
            canvases.iter(world).next().is_some()
        },
    );
    let world = app.world_mut();
    let mut canvases = world.query_filtered::<(Entity, &GraphEditDelegate), With<NodePalette>>();
    let (root, delegate) = canvases.single(world).unwrap();
    let edit = delegate.0;
    let position = Vec2::new(21., 37.);
    edit(
        world,
        root,
        CanvasEdit::Add(AddF32::type_path().into(), position),
    );
    app.update();

    for (from, output, to, input) in [
        ("upstream.input", 0, AddF32::type_path(), 0),
        ("upstream.input", 1, AddF32::type_path(), 1),
        (AddF32::type_path(), 0, "upstream.output", 0),
    ] {
        let world = app.world_mut();
        let (root, edit) = {
            let mut canvases =
                world.query_filtered::<(Entity, &GraphEditDelegate), With<NodePalette>>();
            let (root, delegate) = canvases.single(world).unwrap();
            (root, delegate.0)
        };
        let mut nodes = world.query::<(Entity, &ChildOf, &GraphNode)>();
        let mut node = |kind| {
            nodes
                .iter(world)
                .find(|(_, parent, node)| parent.parent() == root && node.node_type == kind)
                .unwrap()
                .0
        };
        let (source, target) = (node(from), node(to));
        edit(
            world,
            root,
            CanvasEdit::Connect(source, output, target, input),
        );
        app.update();
    }
    let saved_before_preview = std::fs::read(&file).unwrap();
    call(
        &mut app,
        "animation.upstream.preview",
        &[("scene", "jan.animscn.bsn".into())],
    );
    jackdaw_editor_core::testing::update_until(
        &mut app,
        "the preview evaluates the unsaved Add node",
        std::time::Duration::from_secs(20),
        |app| {
            let world = app.world_mut();
            let mut players = world.query::<&AnimationGraphPlayer>();
            players.iter(world).any(|player| {
                player
                    .get_outputs()
                    .get("result")
                    .and_then(|value| value.as_f32().ok())
                    == Some(5.0)
            })
        },
    );
    assert_eq!(std::fs::read(&file).unwrap(), saved_before_preview);
    call(&mut app, "animation.graph.save", &[]);

    let bytes = std::fs::read(&file).unwrap();
    let document = UpstreamAnimationDocument::read(&bytes, &file).unwrap();
    let serialized: AnimationGraphDeserializer = ron::from_str(document.source()).unwrap();
    assert_eq!(serialized.nodes.len(), 1);
    assert_eq!(serialized.edges_inverted.len(), 3);
    assert!(document.source().contains(AddF32::type_path()));
    assert_eq!(
        serialized
            .editor_metadata
            .node_positions
            .values()
            .copied()
            .next(),
        Some(position)
    );
}

#[test]
fn a_graph_authored_through_the_operators_reads_back_off_the_disk() {
    let (mut app, project) = editor_in_a_fresh_project();
    author_a_locomotion_graph(&mut app);
    call(&mut app, "animation.graph.save", &[]);

    let def = saved_graph(&app, &project);
    assert_eq!(def.entry, "idle");
    assert_eq!(
        def.states
            .iter()
            .map(|state| &state.name)
            .collect::<Vec<_>>(),
        vec!["idle", "run"]
    );
    assert_eq!(def.states[1].speed, 1.5);
    assert!(matches!(
        &def.states[0].motion,
        AnimationMotion::Clip(clip) if clip.source == "rig.glb" && clip.clip == "Idle"
    ));
    assert_eq!(def.parameters.len(), 1);
    assert_eq!(def.parameters[0].name, "speed");

    let transition = def.transitions.first().expect("the transition was written");
    assert_eq!(transition.from, "idle");
    assert_eq!(transition.to, "run");
    assert_eq!(transition.crossfade_secs, 0.2);
    assert_eq!(transition.conditions[0].parameter, "speed");
    assert_eq!(transition.conditions[0].op, AnimationConditionOp::Greater);
    assert_eq!(transition.conditions[0].value, 0.1);
}

#[test]
fn a_saved_graph_opens_again_with_a_node_for_every_state() {
    let (mut app, _project) = editor_in_a_fresh_project();
    author_a_locomotion_graph(&mut app);
    call(&mut app, "animation.graph.save", &[]);
    call(
        &mut app,
        "animation.graph.open",
        &[(
            "path",
            PropertyValue::String("animation/locomotion.animgraph.bsn".into()),
        )],
    );

    let states = app.world().resource::<AnimationGraphDoc>().def.states.len();
    assert_eq!(states, 2);
    let nodes = app
        .world_mut()
        .query::<&GraphNode>()
        .iter(app.world())
        .filter(|node| node.node_type == "anim.state")
        .count();
    assert_eq!(nodes, 2, "each state is drawn as a node");
}

#[test]
fn a_state_renamed_in_the_window_carries_its_transitions_with_it() {
    let (mut app, project) = editor_in_a_fresh_project();
    author_a_locomotion_graph(&mut app);
    call(
        &mut app,
        "animation.graph.set_state",
        &[
            ("name", PropertyValue::String("run".into())),
            ("rename", PropertyValue::String("sprint".into())),
        ],
    );
    call(&mut app, "animation.graph.save", &[]);

    let def = saved_graph(&app, &project);
    assert!(def.states.iter().any(|state| state.name == "sprint"));
    assert_eq!(def.transitions[0].to, "sprint");
}

#[test]
fn a_node_taken_off_the_canvas_takes_its_state_and_wires_with_it() {
    let (mut app, _project) = editor_in_a_fresh_project();
    author_a_locomotion_graph(&mut app);

    let node = app
        .world_mut()
        .query::<(Entity, &GraphNode)>()
        .iter(app.world())
        .find(|(_, node)| node.node_type == "anim.state")
        .map(|(entity, _)| entity)
        .expect("a state is drawn on the canvas");
    app.world_mut().entity_mut(node).despawn();
    app.update();

    let doc = app.world().resource::<AnimationGraphDoc>();
    assert_eq!(doc.def.states.len(), 1, "the state left with its node");
    assert!(
        doc.def.transitions.is_empty(),
        "a transition to a state that is gone leaves with it"
    );
}

#[test]
fn undoing_an_added_state_takes_its_node_off_the_canvas() {
    let (mut app, _project) = editor_in_a_fresh_project();
    author_a_locomotion_graph(&mut app);
    call(&mut app, "history.undo", &[]);
    call(&mut app, "history.undo", &[]);

    let doc = app.world().resource::<AnimationGraphDoc>();
    assert!(
        doc.def.transitions.is_empty(),
        "the first undo took the transition back"
    );
    assert_eq!(
        doc.def
            .states
            .iter()
            .map(|state| &state.name)
            .collect::<Vec<_>>(),
        vec!["idle"],
        "the second undo took the state back"
    );
    let nodes = app
        .world_mut()
        .query::<&GraphNode>()
        .iter(app.world())
        .filter(|node| node.node_type == "anim.state")
        .count();
    assert_eq!(nodes, 1, "the canvas follows the definition undo restored");
}

#[test]
fn a_parameter_written_in_the_window_reaches_the_rig_being_previewed() {
    let (mut app, _project) = editor_in_a_fresh_project();
    author_a_locomotion_graph(&mut app);

    let rig = app
        .world_mut()
        .spawn((
            Name::new("Rig"),
            AnimationGraphRef {
                path: "animation/locomotion.animgraph.bsn".to_string(),
                ..default()
            },
        ))
        .id();
    let other = app
        .world_mut()
        .spawn((
            Name::new("Other rig"),
            AnimationGraphRef {
                path: "animation/locomotion.animgraph.bsn".into(),
                ..default()
            },
            AnimationParams::default(),
        ))
        .id();
    jackdaw_api_internal::selection::select_only(app.world_mut(), rig);
    app.update();

    call(
        &mut app,
        "animation.graph.set_param",
        &[
            ("name", PropertyValue::String("speed".into())),
            ("value", PropertyValue::Float(4.0)),
        ],
    );

    let written = app
        .world()
        .get::<AnimationParams>(rig)
        .expect("the preview target was written");
    assert_eq!(written.float("speed"), 4.0);
    assert_eq!(
        app.world()
            .get::<AnimationParams>(other)
            .unwrap()
            .float("speed"),
        0.0
    );
}

#[test]
fn a_graph_held_in_the_binary_form_is_titled_without_its_extension() {
    let (mut app, project) = editor_in_a_fresh_project();
    author_a_locomotion_graph(&mut app);
    call(&mut app, "animation.graph.save", &[]);
    jackdaw_bsn::convert_to_binary(
        &project
            .path()
            .join("assets/animation/locomotion.animgraph.bsn"),
    )
    .expect("the graph is written as binary");
    call(
        &mut app,
        "animation.graph.open",
        &[(
            "path",
            PropertyValue::String("animation/locomotion.animgraph.bsb".into()),
        )],
    );

    let graph = app
        .world()
        .resource::<AnimationGraphDoc>()
        .graph
        .expect("the canvas holds the open graph");
    let title = app
        .world()
        .get::<jackdaw_node_graph::NodeGraph>(graph)
        .map(|graph| graph.title.clone())
        .expect("the graph root is titled");
    assert_eq!(title, "locomotion");
}

#[test]
fn a_graph_opened_from_its_binary_file_is_saved_back_as_binary() {
    let (mut app, project) = editor_in_a_fresh_project();
    author_a_locomotion_graph(&mut app);
    call(&mut app, "animation.graph.save", &[]);
    let text_file = project
        .path()
        .join("assets/animation/locomotion.animgraph.bsn");
    jackdaw_bsn::convert_to_binary(&text_file).expect("the graph is written as binary");
    let binary_file = project
        .path()
        .join("assets/animation/locomotion.animgraph.bsb");
    call(
        &mut app,
        "animation.graph.open",
        &[(
            "path",
            PropertyValue::String("animation/locomotion.animgraph.bsb".into()),
        )],
    );

    call(&mut app, "animation.graph.save", &[]);

    let bytes = std::fs::read(&binary_file).expect("the graph file is there");
    assert!(
        jackdaw_bsn::is_binary(&bytes),
        "the file holds the form its name says"
    );
    let registry = app.world().resource::<AppTypeRegistry>().read();
    let text = jackdaw_bsn::read_document_text(&binary_file).expect("the graph reads back");
    parse_animation_graph(&text, &registry).expect("the graph reads back as a definition");
}

#[test]
fn blend_points_round_trip_and_undo_one_threshold_change() {
    let (mut app, project) = editor_in_a_fresh_project();
    author_a_locomotion_graph(&mut app);
    let state = ("name", PropertyValue::from("idle"));
    call(
        &mut app,
        "animation.graph.set_state",
        &[state.clone(), ("clip", "jan/jan.gltf#idle".into())],
    );
    call(
        &mut app,
        "animation.graph.set_blend_parameter",
        &[state.clone(), ("parameter", "speed".into())],
    );
    let edit = "animation.graph.edit_blend_point";
    for (i, clip, threshold) in [
        (1_i64, "jan/jan.gltf#walk", 1.5),
        (2, "jan/jan.gltf#run", 6.0),
    ] {
        call(
            &mut app,
            edit,
            &[
                state.clone(),
                ("action", "add".into()),
                ("clip", clip.into()),
            ],
        );
        call(
            &mut app,
            edit,
            &[
                state.clone(),
                ("action", "set".into()),
                ("index", i.into()),
                ("threshold", PropertyValue::Float(threshold)),
            ],
        );
    }
    for value in [2.0, 6.0] {
        call(
            &mut app,
            edit,
            &[
                state.clone(),
                ("action", "set".into()),
                ("index", 1_i64.into()),
                ("threshold", PropertyValue::Float(value)),
            ],
        );
    }
    call(&mut app, "history.undo", &[]);
    call(
        &mut app,
        edit,
        &[state, ("action", "remove".into()), ("index", 2_i64.into())],
    );
    call(&mut app, "history.undo", &[]);
    call(&mut app, "animation.graph.save", &[]);
    let def = saved_graph(&app, &project);
    let AnimationMotion::Blend1d { parameter, points } = &def.states[0].motion else {
        panic!("expected a blend")
    };
    assert_eq!(parameter, "speed");
    assert!(points.iter().all(|p| p.clip.source == "jan/jan.gltf"));
    assert_eq!(
        points
            .iter()
            .map(|p| (p.clip.clip.as_str(), p.threshold))
            .collect::<Vec<_>>(),
        [("idle", 0.0), ("walk", 1.5), ("run", 6.0)]
    );
    call(
        &mut app,
        "animation.graph.open",
        &[("path", "animation/locomotion.animgraph.bsn".into())],
    );
    assert_eq!(
        app.world().resource::<AnimationGraphDoc>().def.states[0].motion,
        def.states[0].motion
    );
}

#[test]
fn jan_preview_and_game_parameters_drive_the_same_walk_run_pose() {
    use bevy::animation::graph::{AnimationGraph, AnimationNodeType};
    use bevy::world_serialization::WorldAssetRoot;
    use bevy_animation_bsn::{AnimationGraphAsset, AnimationGraphBound, AnimationGraphSource};
    let (mut app, project) = editor_in_a_fresh_project();
    util::fixed_frame_clock(&mut app);
    call(
        &mut app,
        "animation.graph.new",
        &[("name", "locomotion".into())],
    );
    let state = ("name", PropertyValue::from("move"));
    call(
        &mut app,
        "animation.graph.add_state",
        &[state.clone(), ("clip", "jan/jan.gltf#idle".into())],
    );
    // Activate the control built by the Graph window on the selected state.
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
    let button = app
        .world_mut()
        .query::<(Entity, &jackdaw_feathers::button::ButtonOperatorCall)>()
        .iter(app.world())
        .find(|(_, b)| b.id == "animation.graph.set_blend_parameter")
        .expect("Graph has a blend control")
        .0;
    app.world_mut()
        .trigger(bevy::ui_widgets::Activate { entity: button });
    app.update();
    app.update();
    for (clip, threshold) in [("walk", 1.5_f32), ("run", 6.0)] {
        let mut panel = app
            .world_mut()
            .resource_mut::<jackdaw_editor_animation::AnimationPanelState>();
        panel.file = Some("jan/jan.gltf".into());
        panel.clip = Some(clip.into());
        app.update();
        let add = app
            .world_mut()
            .query::<(Entity, &jackdaw_feathers::button::ButtonOperatorCall)>()
            .iter(app.world())
            .find(|(_, b)| {
                b.id == "animation.graph.edit_blend_point"
                    && b.params
                        .iter()
                        .any(|(k, v)| k == "action" && v == &PropertyValue::from("add"))
            })
            .expect("Add Library clip control")
            .0;
        app.world_mut()
            .trigger(bevy::ui_widgets::Activate { entity: add });
        app.update();
        app.update();
        let field = app.world_mut().query_filtered::<(Entity,&ChildOf), With<jackdaw_feathers::number_input::ScrubNumberInputValue>>().iter(app.world())
            .find(|(_,parent)| app.world().get::<Children>(parent.parent()).is_some_and(|children| children.iter().any(|e| app.world().get::<Text>(e).is_some_and(|t| t.0 == clip))))
            .expect("threshold control labelled with its clip").0;
        for is_final in [false, true] {
            app.world_mut().trigger(bevy::ui_widgets::ValueChange {
                source: field,
                value: threshold,
                is_final,
            });
            app.update();
            let AnimationMotion::Blend1d { points, .. } = &app
                .world()
                .resource::<AnimationGraphDoc>()
                .state("move")
                .unwrap()
                .motion
            else {
                panic!("expected 1D blend")
            };
            assert_eq!(
                points.last().unwrap().threshold == threshold,
                is_final,
                "only release commits a scrub"
            );
        }
    }
    call(&mut app, "animation.graph.save", &[]);
    let disk = saved_graph(&app, &project);
    let scene = util::jan_scene(&mut app);
    let graph = app
        .world_mut()
        .resource_mut::<Assets<AnimationGraphAsset>>()
        .add(AnimationGraphAsset { def: disk });
    let mut spawn = |label| {
        app.world_mut()
            .spawn((
                Name::new(label),
                WorldAssetRoot(scene.clone()),
                Transform::default(),
                AnimationGraphRef {
                    path: "animation/locomotion.animgraph.bsn".into(),
                    ..default()
                },
                AnimationGraphSource(graph.clone()),
            ))
            .id()
    };
    let preview = spawn("Preview Jan");
    let game = spawn("Game Jan");
    util::wait_for_jan_rigs(
        &mut app,
        &[preview, game],
        std::time::Duration::from_secs(15),
    );
    jackdaw_editor_core::selection::select_only(app.world_mut(), preview);
    let gltf = app
        .world()
        .resource::<AssetServer>()
        .load::<bevy::gltf::Gltf>("jan/jan.gltf");
    let [walk, run] = ["walk", "run"].map(|name| {
        app.world()
            .resource::<Assets<bevy::gltf::Gltf>>()
            .get(&gltf)
            .unwrap()
            .named_animations[name]
            .clone()
    });
    let mut previous = None;
    for (speed, walk_weight) in [(1.5_f32, 1.0_f32), (3.75, 0.5), (6.0, 0.0)] {
        call(
            &mut app,
            "animation.graph.set_param",
            &[("name", "speed".into()), ("value", f64::from(speed).into())],
        );
        app.world_mut()
            .get_mut::<AnimationParams>(game)
            .unwrap()
            .set_float("speed", speed);
        // Apply both parameter writes before sampling their players at a common time.
        app.update();
        for rig in [preview, game] {
            let player = app.world().get::<AnimationGraphBound>(rig).unwrap().player;
            for (_, clip) in app
                .world_mut()
                .get_mut::<AnimationPlayer>(player)
                .unwrap()
                .playing_animations_mut()
            {
                clip.seek_to(0.2);
            }
        }
        app.update();
        let [a,b] = [preview,game].map(|rig| {
            let w = app.world();
            let bound = w.get::<AnimationGraphBound>(rig).unwrap();
            let graph = w.resource::<Assets<AnimationGraph>>().get(&bound.graph).unwrap();
            let player = w.get::<AnimationPlayer>(bound.player).unwrap();
            for (handle, expected) in [(&walk,walk_weight),(&run,1.0-walk_weight)] {
                let node = graph.nodes().find(|&n| matches!(&graph[n].node_type, AnimationNodeType::Clip(h) if h == handle)).unwrap();
                assert!((player.animation(node).unwrap().weight()-expected).abs() < 0.0001);
            }
            let mut todo = vec![rig];
            loop {
                let e = todo.pop().expect("Jan's left thigh");
                if w.get::<Name>(e).is_some_and(|n| n.as_str() == "mixamorig:LeftUpLeg") {
                    break w.get::<Transform>(e).unwrap().rotation;
                }
                if let Some(children) = w.get::<Children>(e) {todo.extend(children.iter());}
            }
        });
        assert!(
            a.abs_diff_eq(b, 0.00001) || a.abs_diff_eq(-b, 0.00001),
            "speed {speed}: preview thigh {a:?}, game thigh {b:?}"
        );
        if let Some(prev) = previous {
            assert!(
                a.angle_between(prev).abs() > 0.001,
                "speed changed but the leg pose did not"
            );
        }
        previous = Some(a);
    }
    // Pure run is still selected. Its first exported pose also closes the
    // loop. Holding it for the first 1/30 s made the planted right foot slide.
    let player = app.world().get::<AnimationGraphBound>(game).unwrap().player;
    let toe = app
        .world_mut()
        .query::<(Entity, &Name, &bevy::animation::AnimatedBy)>()
        .iter(app.world())
        .find(|(_, name, owner)| name.as_str() == "mixamorig:RightToeBase" && owner.0 == player)
        .expect("Jan's right toe belongs to this player")
        .0;
    app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
        std::time::Duration::ZERO,
    ));
    let toe_z = [0.0, 1.0 / 60.0, 1.0 / 30.0].map(|time| {
        for (_, clip) in app
            .world_mut()
            .get_mut::<AnimationPlayer>(player)
            .unwrap()
            .playing_animations_mut()
        {
            clip.set_seek_time(time);
        }
        app.update();
        app.world()
            .get::<GlobalTransform>(toe)
            .unwrap()
            .translation()
            .z
    });
    assert!(
        toe_z.windows(2).all(|pair| pair[0] - pair[1] > 0.01),
        "the right toe must keep moving backwards across the first run interval: {toe_z:?}"
    );
}

#[test]
fn jan_gait_sync_keeps_one_contact_clock_through_the_walk_run_crossover() {
    use bevy::{ecs::message::MessageCursor, world_serialization::WorldAssetRoot};
    use bevy_animation_bsn::graph::{GaitFoot, GaitFootstep};
    use bevy_animation_bsn::{AnimationGraphAsset, AnimationGraphBound, AnimationGraphSource};
    let (mut app, project) = editor_in_a_fresh_project();
    util::fixed_frame_clock(&mut app);
    let path = "animation/JanGait.animgraph.bsn";
    let file = project.path().join("assets").join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::copy(util::workspace_root().join("assets").join(path), &file).unwrap();
    call(&mut app, "animation.graph.open", &[("path", path.into())]);
    let original = app.world().resource::<AnimationGraphDoc>().def.clone();
    let edit_contacts = |app: &mut App, left: f64, right: f64| {
        call(
            app,
            "animation.graph.edit_blend_point",
            &[
                ("name", "Locomotion".into()),
                ("index", 1_i64.into()),
                ("action", "contacts".into()),
                ("left", left.into()),
                ("right", right.into()),
            ],
        );
    };
    edit_contacts(&mut app, 0.25, 0.75);
    let modified = app.world().resource::<AnimationGraphDoc>().def.clone();
    assert_ne!(modified, original);
    edit_contacts(&mut app, 0.75, 0.75);
    assert_eq!(modified, app.world().resource::<AnimationGraphDoc>().def);
    call(&mut app, "history.undo", &[]);
    assert_eq!(original, app.world().resource::<AnimationGraphDoc>().def);
    call(&mut app, "animation.graph.save", &[]);
    call(&mut app, "animation.graph.open", &[("path", path.into())]);
    assert_eq!(original, app.world().resource::<AnimationGraphDoc>().def);
    let scene = util::jan_scene(&mut app);
    let [sync, plain] = [true, false].map(|enabled| {
        let mut def = original.clone();
        let AnimationMotion::Blend1d { points, .. } = &mut def.states[0].motion else {
            panic!("Jan blend")
        };
        assert!(points[0].contacts.is_none());
        assert!(
            points[1..]
                .iter()
                .all(|p| p.contacts.is_some_and(|c| c.valid()))
        );
        if !enabled {
            for point in points {
                point.contacts = None;
            }
        }
        let graph = app
            .world_mut()
            .resource_mut::<Assets<AnimationGraphAsset>>()
            .add(AnimationGraphAsset { def });
        app.world_mut()
            .spawn((
                WorldAssetRoot(scene.clone()),
                Transform::default(),
                AnimationGraphRef {
                    path: path.into(),
                    ..default()
                },
                AnimationGraphSource(graph),
            ))
            .id()
    });
    let mut events = MessageCursor::<GaitFootstep>::default();
    util::wait_for_jan_rigs(&mut app, &[sync, plain], std::time::Duration::from_secs(15));
    let feet = [sync, plain].map(|rig| {
        ["mixamorig:LeftToeBase", "mixamorig:RightToeBase"].map(|name| {
            let mut todo = vec![rig];
            loop {
                let e = todo.pop().expect("Jan toe");
                if app
                    .world()
                    .get::<Name>(e)
                    .is_some_and(|n| n.as_str() == name)
                {
                    break e;
                }
                if let Some(kids) = app.world().get::<Children>(e) {
                    todo.extend(kids.iter());
                }
            }
        })
    });
    let positions = |app: &App| {
        feet.map(|pair| pair.map(|e| app.world().get::<GlobalTransform>(e).unwrap().translation()))
    };
    let gltf_handle = app
        .world()
        .resource::<AssetServer>()
        .load::<bevy::gltf::Gltf>("jan/jan.gltf");
    let walk = app
        .world()
        .resource::<Assets<bevy::gltf::Gltf>>()
        .get(&gltf_handle)
        .unwrap()
        .named_animations["walk"]
        .clone();
    let walk_duration = app
        .world()
        .resource::<Assets<AnimationClip>>()
        .get(&walk)
        .unwrap()
        .duration();
    let bound = app.world().get::<AnimationGraphBound>(sync).unwrap();
    let skeleton = bound.player;
    let compiled = app
        .world()
        .resource::<Assets<AnimationGraph>>()
        .get(&bound.graph)
        .unwrap();
    let walk_node=compiled.nodes().find(|&n|matches!(&compiled[n].node_type,bevy::animation::graph::AnimationNodeType::Clip(h) if h==&walk)).unwrap();
    let mut prev = positions(&app);
    let mut path_lengths = [0.0; 2];
    let mut stance = None;
    let mut last_foot = None;
    let mut count = 0;
    let mut compared = 0;
    let mut mismatch = [0; 2];
    for frame in 0..600 {
        let dt = 0.016;
        let speed = 3.75 + 0.5 * (frame as f32 * dt * 3.0).sin();
        for rig in [sync, plain] {
            app.world_mut()
                .get_mut::<AnimationParams>(rig)
                .unwrap()
                .set_float("speed", speed);
            app.world_mut()
                .get_mut::<Transform>(rig)
                .unwrap()
                .translation
                .z += speed * dt;
        }
        app.update();
        let sample = positions(&app);
        let played = app
            .world()
            .get::<AnimationPlayer>(skeleton)
            .unwrap()
            .animation(walk_node)
            .unwrap();
        let from = played.last_seek_time().unwrap() / walk_duration;
        let to = played.seek_time() / walk_duration;
        let mut expected = None;
        for (contact, foot) in [(0.3125, GaitFoot::Left), (0.8125, GaitFoot::Right)] {
            if if to >= from {
                from < contact && contact <= to
            } else {
                contact > from || contact <= to
            } {
                expected = Some(foot);
            }
        }
        for ev in events.read(app.world().resource()) {
            assert_eq!(ev.entity, sync);
            assert_eq!(
                expected.take(),
                Some(ev.foot),
                "event and actual sampled contact must agree at frame {frame}"
            );
            assert_eq!(ev.count, 1);
            assert_ne!(last_foot, Some(ev.foot), "a foot fired twice");
            last_foot = Some(ev.foot);
            stance = Some((frame, if ev.foot == GaitFoot::Left { 0 } else { 1 }));
            count += 1;
        }
        assert_eq!(expected, None, "missing contact at frame {frame}");
        if let Some((start, foot)) = stance
            && frame > start
            && frame <= start + 5
        {
            compared += 1;
            for i in 0..2 {
                let travel = sample[i][foot] - prev[i][foot];
                path_lengths[i] += Vec2::new(travel.x, travel.z).length();
                if sample[i][foot].y > sample[i][1 - foot].y + 0.02 {
                    mismatch[i] += 1;
                }
            }
        }
        prev = sample;
    }
    eprintln!(
        "Jan 9.6s crossover: {count} contacts; {compared} support samples; horizontal toe travel (sync,plain) {path_lengths:?} m; opposite toe lower by >2cm {mismatch:?}"
    );
    assert!(
        (20..=24).contains(&count),
        "unexpected stride cadence: {count}"
    );
    // Each measured stance covers five 16 ms samples inside the short lock.
    assert!(
        compared > 0 && path_lengths[0] / (compared as f32) < 0.001,
        "Jan's support toe should drift less than 1 mm per sample on average while planted"
    );
    assert!(
        path_lengths[0] < path_lengths[1],
        "sync should reduce contact-window horizontal travel"
    );
    assert!(
        mismatch[0] < mismatch[1],
        "sync should reduce wrong-side support"
    );
}

#[path = "triangle.rs"]
mod triangle;

#[path = "overlay.rs"]
mod overlay;
