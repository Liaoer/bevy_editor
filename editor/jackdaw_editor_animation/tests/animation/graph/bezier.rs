use super::*;
use bevy::{
    camera::RenderTarget,
    picking::{
        events::Pointer,
        pointer::{Location, PointerId},
    },
    window::{PrimaryWindow, WindowRef},
};
use jackdaw_animation_runtime::graph::pose::PoseNodeKind;
use jackdaw_editor_animation::PoseNodeId;
use jackdaw_node_graph::GraphSelection;

#[test]
#[ignore = "set JACKDAW_GRAPH_FIXTURE to the chapter locomotion graph"]
fn external_bezier_projection() {
    let source = std::path::PathBuf::from(std::env::var_os("JACKDAW_GRAPH_FIXTURE").unwrap());
    let (mut app, project) = editor_in_a_fresh_project();
    let path = "animation/locomotion.animgraph.bsn";
    let file = project.path().join("assets").join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::copy(&source, &file).unwrap();
    let original = std::fs::read(&file).unwrap();
    app.world_mut()
        .spawn(jackdaw_editor_animation::animation_graph_window_content());
    call(&mut app, "animation.graph.open", &[("path", path.into())]);
    call(&mut app, "animation.pose.edit", &[("state", "Idle".into())]);
    app.update();
    let before = app.world().resource::<AnimationGraphDoc>().def.clone();
    let rest = before
        .pose_graphs
        .iter()
        .find(|g| g.name == "Rest")
        .unwrap();
    let weight = rest
        .nodes
        .iter()
        .find(|n| matches!(&n.kind,PoseNodeKind::Float(p) if p=="arm_weight"))
        .unwrap()
        .id;
    let node = app
        .world_mut()
        .query::<(Entity, &PoseNodeId)>()
        .iter(app.world())
        .find(|(_, n)| n.0 == weight)
        .unwrap()
        .0;
    app.world_mut().resource_mut::<GraphSelection>().entities = vec![node];
    app.update();
    call(
        &mut app,
        "animation.pose.edit",
        &[("action", "bezier".into())],
    );
    app.update();
    let identity = app.world().resource::<AnimationGraphDoc>().def.clone();
    assert_ne!(identity, before);
    let handle = app
        .world_mut()
        .query::<(Entity, &Name)>()
        .iter(app.world())
        .find(|(_, name)| name.as_str() == "Bezier outgoing handle")
        .unwrap()
        .0;
    let window = app
        .world_mut()
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .single(app.world())
        .unwrap();
    let pointer = Pointer::new(
        PointerId::Mouse,
        Location {
            target: RenderTarget::Window(WindowRef::Primary)
                .normalize(Some(window))
                .unwrap(),
            position: Vec2::ZERO,
        },
    );
    let distance = Vec2::splat(-800.);
    app.world_mut().trigger(PointerDrag {
        entity: handle,
        button: PointerButton::Primary,
        pointer: pointer.clone(),
        delta: distance,
        distance,
    });
    app.update();
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, identity);
    assert!(
        app.world().get::<Node>(handle).is_some(),
        "drag target replaced"
    );
    app.world_mut().trigger(PointerDragEnd {
        entity: handle,
        button: PointerButton::Primary,
        pointer,
        distance,
    });
    assert!(
        !app.world()
            .resource::<Messages<jackdaw_animation::bezier::BezierEdited>>()
            .is_empty(),
        "no completed drag"
    );
    app.update();
    app.update();
    let edited = app.world().resource::<AnimationGraphDoc>().def.clone();
    assert_ne!(edited, identity);
    let layer = edited
        .pose_graphs
        .iter()
        .find(|g| g.name == "Rest")
        .unwrap();
    let curve = layer
        .nodes
        .iter()
        .find_map(|n| match &n.kind {
            PoseNodeKind::Extension(x) if x.kind == "shanhaiwu.bezier" => Some(x),
            _ => None,
        })
        .unwrap();
    let (handles, knots): ([f32; 4], Vec<f32>) = serde_json::from_str(&curve.settings).unwrap();
    assert_eq!(handles, [0., 1., 0.75, 0.75]);
    assert_eq!(knots, [0., 1.]);
    call(
        &mut app,
        "animation.pose.edit",
        &[("action", "remove_bezier".into())],
    );
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, before);
    app.world_mut()
        .resource_scope(|w, mut history: Mut<jackdaw_commands::CommandHistory>| {
            history.undo(w);
            assert_eq!(w.resource::<AnimationGraphDoc>().def, edited);
            history.undo(w);
            assert_eq!(w.resource::<AnimationGraphDoc>().def, identity);
            history.redo(w);
        });
    assert_eq!(std::fs::read(&file).unwrap(), original);
    call(&mut app, "animation.graph.save", &[]);
    assert_eq!(saved_graph(&app, &project), edited);
    call(&mut app, "animation.graph.open", &[("path", path.into())]);
    assert_eq!(app.world().resource::<AnimationGraphDoc>().def, edited);
    if let Some(output) = std::env::var_os("JACKDAW_GRAPH_RESULT") {
        use std::io::Write;
        let mut target = std::fs::File::create_new(output).expect("new verification file");
        target.write_all(&std::fs::read(file).unwrap()).unwrap();
    }
}
