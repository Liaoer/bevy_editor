use bevy::prelude::*;

pub use jackdaw_editor_core::testing::fixed_frame_clock;

/// The repository root, whose `assets/` holds the animated glTF files these
/// tests index.
pub fn workspace_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Run from the workspace root, as the editor's own tests do. Done once,
/// before the first app is built.
fn run_from_workspace_root() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::env::set_current_dir(workspace_root()).expect("the workspace root exists");
    });
}

fn isolate_config_dir() {
    jackdaw_editor_core::testing::isolate_config_dir(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("jackdaw-config-{}", std::process::id())),
    );
}

/// The editor with the animation editor, past its startup frame.
pub fn editor_test_app() -> App {
    editor_test_app_with_assets(&workspace_root().join("assets"))
}

pub fn editor_test_app_with_assets(assets: &std::path::Path) -> App {
    run_from_workspace_root();
    isolate_config_dir();
    jackdaw_editor_core::project::set_open_project_assets_dir(None);
    jackdaw_editor_core::testing::editor_test_app_with(Some(assets), |app| {
        app.add_plugins(jackdaw_editor_animation::AnimationEditorPlugin);
    })
}

/// Keep the GLTF source resident while the graph loads its clips. Requesting
/// Scene0 first and the containing file later can republish the same scene.
#[derive(Resource)]
struct JanModel(Handle<bevy::gltf::Gltf>);

pub fn jan_scene(app: &mut App) -> Handle<bevy::world_serialization::WorldAsset> {
    if !app.world().contains_resource::<JanModel>() {
        let model = app.world().resource::<AssetServer>().load("jan/jan.gltf");
        jackdaw_editor_core::testing::update_until(
            app,
            "Jan GLTF and its dependencies",
            std::time::Duration::from_secs(15),
            |app| {
                app.world()
                    .resource::<AssetServer>()
                    .is_loaded_with_dependencies(model.id())
            },
        );
        app.insert_resource(JanModel(model));
    }
    let world = app.world();
    let model = &world.resource::<JanModel>().0;
    world
        .resource::<Assets<bevy::gltf::Gltf>>()
        .get(model)
        .unwrap()
        .scenes[0]
        .clone()
}

pub fn wait_for_jan_rigs(app: &mut App, rigs: &[Entity], limit: std::time::Duration) {
    use bevy::animation::{AnimatedBy, graph::AnimationGraphHandle};
    use bevy::world_serialization::{WorldInstance, WorldInstanceSpawner};
    use bevy_animation_bsn::AnimationGraphBound;

    jackdaw_editor_core::testing::update_until(
        app,
        "Jan players with their installed graphs and 65 owned joints",
        limit,
        |app| {
            let mut joints = app.world_mut().query::<(&Name, &AnimatedBy, &Transform)>();
            let world = app.world();
            rigs.iter().all(|&rig| {
                let Some(bound) = world.get::<AnimationGraphBound>(rig) else {
                    return false;
                };
                let Some(instance) = world.get::<WorldInstance>(rig) else {
                    return false;
                };
                world
                    .resource::<WorldInstanceSpawner>()
                    .iter_instance_entities(**instance)
                    .any(|e| e == bound.player)
                    && world.get::<AnimationPlayer>(bound.player).is_some()
                    && world
                        .get::<AnimationGraphHandle>(bound.player)
                        .is_some_and(|h| h.0 == bound.graph)
                    && joints
                        .iter(world)
                        .filter(|(n, owner, _)| {
                            owner.0 == bound.player && n.starts_with("mixamorig:")
                        })
                        .count()
                        == 65
            })
        },
    );
}

pub fn select_graph_preview(app: &mut App, rig: Entity) {
    jackdaw_editor_core::selection::select_only(app.world_mut(), rig);
    assert_eq!(
        jackdaw_editor_animation::graph_window::graph_preview_target(app.world_mut()),
        Some(rig)
    );
}
