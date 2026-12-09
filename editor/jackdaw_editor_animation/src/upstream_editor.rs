//! Jackdaw's document and preview session for upstream animation assets.
use std::{io::Write, path::Path};

use bevy::{
    asset::{AssetEvent, RecursiveDependencyLoadState, UntypedAssetId},
    prelude::*,
    reflect::TypePath,
};
use bevy_animation_bsn::upstream::{
    UpstreamAnimationDocument, UpstreamAnimationPlugin, UpstreamAssetKind,
    engine::{
        builtin_nodes::fsm_node::FsmNode,
        core::{
            animated_scene::{AnimatedScene, AnimatedSceneHandle, AnimatedSceneInstance},
            animation_graph::AnimationGraph,
            animation_graph_player::{AnimationGraphPlayer, AnimationSource},
            animation_node::dyn_node_like::DynNodeLike,
            edge_data::events::AnimationEvent,
            state_machine::high_level::StateMachine,
        },
    },
    physics::prelude::PhysicsPlugins,
};
use jackdaw_api::prelude::*;
use jackdaw_commands::{CommandHistory, EditorCommand};
use jackdaw_editor_core::{EditorEntity, asset_index, definition_assets, status_bar};
use jackdaw_feathers::{
    button::{ButtonOperatorCall, ButtonProps, ButtonSize, button},
    text_edit::{TextEditCommitEvent, TextEditProps, text_edit},
};

use crate::graph_doc::{AnimationGraphDoc, graph_file_path, sanitize_graph_name};

pub(super) const ASSET_KIND: &str = "upstream_animation";

#[derive(Clone)]
pub(super) enum Draft {
    Graph(AnimationGraph),
    Fsm(StateMachine),
    Other(UpstreamAnimationDocument),
}

enum Loading {
    Graph(Handle<AnimationGraph>),
    Fsm(Handle<StateMachine>),
}

impl Loading {
    fn id(&self) -> UntypedAssetId {
        match self {
            Self::Graph(handle) => handle.id().untyped(),
            Self::Fsm(handle) => handle.id().untyped(),
        }
    }

    fn draft(&self, world: &World) -> Option<Draft> {
        match self {
            Self::Graph(handle) => world
                .resource::<Assets<AnimationGraph>>()
                .get(handle)
                .cloned()
                .map(Draft::Graph),
            Self::Fsm(handle) => world
                .resource::<Assets<StateMachine>>()
                .get(handle)
                .cloned()
                .map(Draft::Fsm),
        }
    }
}

#[derive(Resource, Default)]
pub(super) struct Workspace {
    pub(super) path: Option<String>,
    pub(super) root: Option<Entity>,
    pub(super) draft: Option<Draft>,
    pub(super) dirty: bool,
    loading: Option<Loading>,
    redraw: bool,
    revision: u64,
    scene_path: String,
    preview_state: String,
    preview: Option<Entity>,
    preview_scene: Option<Handle<AnimatedScene>>,
    preview_dirty: bool,
    toolbar: Option<(Entity, String, bool)>,
}

pub(super) fn is_bsn(path: &Path) -> bool {
    jackdaw_bsn::is_document_path(path) && UpstreamAssetKind::from_path(path).is_some()
}

pub(super) fn leave(world: &mut World) -> bool {
    let Some(workspace) = world.get_resource::<Workspace>() else {
        return true;
    };
    if workspace.dirty {
        status_bar::notify_error(
            world,
            "Save the open upstream animation before opening another asset.",
        );
        return false;
    }
    if workspace.path.is_some() {
        close(world);
    }
    true
}

pub(super) fn open(world: &mut World, path: &str) -> Result<(), String> {
    let workspace = world.resource::<Workspace>();
    let same_path = workspace.path.as_deref() == Some(path);
    if same_path && (workspace.draft.is_some() || workspace.loading.is_some()) {
        return Ok(());
    }
    if world.resource::<Workspace>().dirty || world.resource::<AnimationGraphDoc>().dirty {
        return Err("Save the open animation before opening another asset.".into());
    }
    let project = world
        .get_resource::<jackdaw_editor_core::project::ProjectRoot>()
        .ok_or("Open a project before opening an animation asset.")?;
    let file = graph_file_path(project, path).ok_or("Invalid animation asset path.")?;
    let document =
        UpstreamAnimationDocument::read(&std::fs::read(&file).map_err(|e| e.to_string())?, &file)
            .map_err(|e| e.to_string())?;
    let server = world.resource::<AssetServer>();
    let loading = match UpstreamAssetKind::from_path(&file) {
        Some(UpstreamAssetKind::Graph) => Some(Loading::Graph(server.load(path.to_owned()))),
        Some(UpstreamAssetKind::StateMachine) => Some(Loading::Fsm(server.load(path.to_owned()))),
        _ => None,
    };
    if same_path {
        server.reload(path.to_owned());
    }
    close(world);
    crate::graph_doc::clear_canvas(world);
    *world.resource_mut::<AnimationGraphDoc>() = default();
    let mut workspace = world.resource_mut::<Workspace>();
    workspace.path = Some(path.to_owned());
    workspace.draft = loading.is_none().then_some(Draft::Other(document));
    workspace.loading = loading;
    Ok(())
}

pub(super) fn import(world: &mut World, file: &Path) -> Result<String, String> {
    if world.resource::<Workspace>().dirty || world.resource::<AnimationGraphDoc>().dirty {
        return Err("Save the open animation before importing another asset.".into());
    }
    let kind = UpstreamAssetKind::from_path(file).ok_or("Choose an upstream animation asset.")?;
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    let document = if is_bsn(file) {
        UpstreamAnimationDocument::read(&bytes, file)
    } else {
        UpstreamAnimationDocument::new(kind, String::from_utf8(bytes).map_err(|e| e.to_string())?)
    }
    .map_err(|e| e.to_string())?;
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Invalid filename.")?;
    let stem = name
        .strip_suffix(kind.ron_extension())
        .or_else(|| name.strip_suffix(kind.bsn_extensions()[0]))
        .or_else(|| name.strip_suffix(kind.bsn_extensions()[1]))
        .ok_or("Invalid upstream animation asset suffix.")?;
    let path = format!(
        "animation/{}.{}",
        sanitize_graph_name(stem.trim_end_matches('.')),
        kind.bsn_extensions()[0]
    );
    let project = world
        .get_resource::<jackdaw_editor_core::project::ProjectRoot>()
        .ok_or("Open a project before importing an animation asset.")?;
    let target = graph_file_path(project, &path).ok_or("Invalid animation destination.")?;
    if jackdaw_bsn::binary_twin(&target).exists() {
        return Err(format!("{path} already has a binary asset."));
    }
    let bytes = document
        .encode(&target, &world.resource::<AppTypeRegistry>().read())
        .map_err(|e| e.to_string())?;
    let parent = target.parent().ok_or("Invalid animation destination.")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    staged.write_all(&bytes).map_err(|e| e.to_string())?;
    staged
        .persist_noclobber(&target)
        .map_err(|e| e.error.to_string())?;
    definition_assets::entry_for_file(world, Path::new(&path));
    open(world, &path)?;
    Ok(path)
}

pub(super) fn save(world: &mut World) -> Result<(), String> {
    let workspace = world.resource::<Workspace>();
    let path = workspace
        .path
        .clone()
        .ok_or("No upstream animation is open.")?;
    let draft = workspace
        .draft
        .as_ref()
        .ok_or("The upstream animation has not loaded.")?;
    let project = world
        .get_resource::<jackdaw_editor_core::project::ProjectRoot>()
        .ok_or("Open a project before saving an animation asset.")?;
    let file = graph_file_path(project, &path).ok_or("Invalid animation path.")?;
    let bytes = {
        let registry = world.resource::<AppTypeRegistry>().read();
        let document = match draft {
            Draft::Graph(graph) => UpstreamAnimationDocument::from_graph(graph, &registry),
            Draft::Fsm(fsm) => UpstreamAnimationDocument::from_state_machine(fsm),
            Draft::Other(document) => Ok(document.clone()),
        }
        .map_err(|e| e.to_string())?;
        document
            .encode(&file, &registry)
            .map_err(|e| e.to_string())?
    };
    jackdaw_editor_core::scene_io::save::write_atomic(&file, &bytes).map_err(|e| e.to_string())?;
    asset_index::note_written(world, &file);
    world.resource_mut::<Workspace>().dirty = false;
    world.resource::<AssetServer>().reload(path);
    Ok(())
}

fn close(world: &mut World) {
    let workspace = std::mem::take(&mut *world.resource_mut::<Workspace>());
    for entity in [workspace.root, workspace.preview].into_iter().flatten() {
        if let Ok(entity) = world.get_entity_mut(entity) {
            entity.despawn();
        }
    }
    world.resource_mut::<Workspace>().revision = workspace.revision.wrapping_add(1);
}

struct DraftEdit {
    revision: u64,
    before: Draft,
    after: Draft,
}

impl DraftEdit {
    fn set(&self, world: &mut World, draft: Draft) {
        let mut workspace = world.resource_mut::<Workspace>();
        if workspace.revision == self.revision {
            workspace.draft = Some(draft);
            workspace.dirty = true;
            workspace.redraw = true;
            workspace.preview_dirty = true;
        }
    }
}

impl EditorCommand for DraftEdit {
    fn execute(&mut self, world: &mut World) {
        self.set(world, self.after.clone());
    }

    fn undo(&mut self, world: &mut World) {
        self.set(world, self.before.clone());
    }

    fn description(&self) -> &str {
        "Edit upstream animation"
    }
}

pub(super) fn commit(world: &mut World, after: Draft) {
    let workspace = world.resource::<Workspace>();
    let Some(before) = workspace.draft.clone() else {
        return;
    };
    let revision = workspace.revision;
    world.resource_scope(|world, mut history: Mut<CommandHistory>| {
        history.execute(
            Box::new(DraftEdit {
                revision,
                before,
                after,
            }),
            world,
        );
    });
}

fn poll_load(world: &mut World) {
    let Some(loading) = world.resource::<Workspace>().loading.as_ref() else {
        return;
    };
    let server = world.resource::<AssetServer>();
    let id = loading.id();
    if let Some(draft) = loading.draft(world) {
        let mut workspace = world.resource_mut::<Workspace>();
        workspace.draft = Some(draft);
        workspace.loading = None;
        workspace.redraw = true;
    } else if server.load_state(id).is_failed() {
        world.resource_mut::<Workspace>().loading = None;
        status_bar::notify_error(world, "The upstream animation document failed to load.");
    }
}

fn update_ports_on_load(
    mut graphs: MessageReader<AssetEvent<AnimationGraph>>,
    mut machines: MessageReader<AssetEvent<StateMachine>>,
    server: Res<AssetServer>,
    mut workspace: ResMut<Workspace>,
) {
    let changed = |id: UntypedAssetId| server.get_path(id).is_some();
    let graph_loaded = graphs.read().fold(false, |loaded, event| {
        loaded
            || matches!(event, AssetEvent::LoadedWithDependencies { id } if changed(id.untyped()))
    });
    let machine_loaded = machines.read().fold(false, |loaded, event| {
        loaded
            || matches!(event, AssetEvent::LoadedWithDependencies { id } if changed(id.untyped()))
    });
    if (graph_loaded || machine_loaded) && matches!(workspace.draft, Some(Draft::Graph(_))) {
        workspace.redraw = true;
    }
}

#[derive(Component)]
pub(super) struct Toolbar;

#[derive(Component)]
enum PreviewInput {
    Scene,
    State,
}

fn preview_input_changed(
    event: On<TextEditCommitEvent>,
    fields: Query<&PreviewInput>,
    mut workspace: ResMut<Workspace>,
) {
    match fields.get(event.entity) {
        Ok(PreviewInput::Scene) => workspace.scene_path = event.text.clone(),
        Ok(PreviewInput::State) => workspace.preview_state = event.text.clone(),
        Err(_) => {}
    }
}

fn toolbar(world: &mut World) {
    let host = world
        .query_filtered::<Entity, With<Toolbar>>()
        .iter(world)
        .next();
    let workspace = world.resource::<Workspace>();
    let Some(host) = host else { return };
    let signature = (
        host,
        workspace.path.clone().unwrap_or_default(),
        workspace.dirty,
    );
    if workspace.toolbar.as_ref() == Some(&signature) {
        return;
    }
    let scene = workspace.scene_path.clone();
    let state = workspace.preview_state.clone();
    world.resource_mut::<Workspace>().toolbar = Some(signature.clone());
    for child in world
        .get::<Children>(host)
        .into_iter()
        .flat_map(|c| c.iter())
        .collect::<Vec<_>>()
    {
        world.entity_mut(child).despawn();
    }
    let Some(path) = (!signature.1.is_empty()).then_some(signature.1) else {
        return;
    };
    world.spawn((
        Text::new(if signature.2 {
            format!("{path} (unsaved)")
        } else {
            path
        }),
        ChildOf(host),
    ));
    world.spawn((
        button(ButtonProps::new("Save").with_size(ButtonSize::MD)),
        ButtonOperatorCall::new(crate::graph_ops::AnimationGraphSaveOp::ID),
        ChildOf(host),
    ));
    world.spawn((
        PreviewInput::Scene,
        text_edit(
            TextEditProps::default()
                .with_placeholder("Animated scene asset path")
                .with_default_value(scene)
                .allow_empty(),
        ),
        ChildOf(host),
    ));
    for (label, action) in [("Preview", "start"), ("Stop", "stop")] {
        world.spawn((
            button(ButtonProps::new(label).with_size(ButtonSize::MD)),
            ButtonOperatorCall::new(UpstreamPreviewOp::ID).with_param("action", action.to_owned()),
            ChildOf(host),
        ));
    }
    world.spawn((
        PreviewInput::State,
        text_edit(
            TextEditProps::default()
                .with_placeholder("State label")
                .with_default_value(state)
                .allow_empty(),
        ),
        ChildOf(host),
    ));
    world.spawn((
        button(ButtonProps::new("Play state").with_size(ButtonSize::MD)),
        ButtonOperatorCall::new(UpstreamPreviewOp::ID).with_param("action", "state"),
        ChildOf(host),
    ));
}

#[operator(
    id = "animation.upstream.preview",
    label = "Preview Upstream Animation",
    description = "Spawn an animated scene for an upstream graph, or send a state transition event.",
    allows_undo = false,
    params(action(String), scene(String), state(String))
)]
pub(crate) fn upstream_preview(
    params: In<OperatorParameters>,
    mut commands: Commands,
) -> OperatorResult {
    let action = params.as_str("action").unwrap_or("start").to_owned();
    let scene = params.as_str("scene").map(str::to_owned);
    let state = params.as_str("state").map(str::to_owned);
    commands.queue(move |world: &mut World| {
        let state = state.or_else(|| {
            (action == "state").then(|| world.resource::<Workspace>().preview_state.clone())
        });
        if let Some(state) = state {
            let state = state.trim();
            if state.is_empty() {
                status_bar::notify_error(world, "Enter an animation state label.");
                return;
            }
            let player = preview_player(world);
            if let Some(mut player) = player.and_then(|e| world.get_mut::<AnimationGraphPlayer>(e))
            {
                player.send_event(AnimationEvent::TransitionToStateLabel(state.to_owned()));
            } else {
                status_bar::notify_error(world, "Start the animated scene preview first.");
            }
            return;
        }
        if action == "stop" {
            world.resource_mut::<Workspace>().preview_scene = None;
            despawn_preview(world);
            return;
        }
        let workspace = world.resource::<Workspace>();
        let scene = scene.unwrap_or_else(|| workspace.scene_path.trim().to_owned());
        let scene = if scene.is_empty() {
            workspace.path.clone().unwrap_or_default()
        } else {
            scene
        };
        if UpstreamAssetKind::from_path(Path::new(&scene)) != Some(UpstreamAssetKind::Scene) {
            status_bar::notify_error(world, "Choose an upstream animated scene asset.");
            return;
        }
        let handle = world.resource::<AssetServer>().load(&scene);
        despawn_preview(world);
        let mut workspace = world.resource_mut::<Workspace>();
        workspace.scene_path = scene;
        workspace.preview_scene = Some(handle);
        workspace.preview_dirty = true;
    });
    OperatorResult::Finished
}

fn despawn_preview(world: &mut World) {
    if let Some(old) = world.resource_mut::<Workspace>().preview.take()
        && let Ok(entity) = world.get_entity_mut(old)
    {
        entity.despawn();
    }
}

fn preview_player(world: &World) -> Option<Entity> {
    world
        .get::<AnimatedSceneInstance>(world.resource::<Workspace>().preview?)
        .map(AnimatedSceneInstance::player_entity)
}

fn preview_graph(world: &mut World, scene: &AnimatedScene) -> Option<Handle<AnimationGraph>> {
    let workspace = world.resource::<Workspace>();
    let graph = match workspace.draft.as_ref()? {
        Draft::Graph(graph) => graph.clone(),
        Draft::Fsm(fsm) => {
            let mut graph = world
                .resource::<Assets<AnimationGraph>>()
                .get(&scene.animation_graph)?
                .clone();
            let path = Path::new(workspace.path.as_deref()?);
            if !graph.nodes.values().any(|node| {
                node.try_inner_downcast_ref::<FsmNode>()
                    .and_then(|node| node.fsm.path())
                    .is_some_and(|handle| handle.path() == path)
            }) {
                return None;
            }
            let path = path.to_owned();
            let fsm = fsm.clone();
            let handle = world.resource_mut::<Assets<StateMachine>>().add(fsm);
            for node in graph.nodes.values_mut() {
                if node
                    .try_inner_downcast_ref::<FsmNode>()
                    .and_then(|node| node.fsm.path())
                    .is_some_and(|current| current.path() == path)
                {
                    node.inner = DynNodeLike::new(FsmNode::new(handle.clone()));
                }
            }
            graph
        }
        Draft::Other(_) => return None,
    };
    graph.validate().ok()?;
    Some(world.resource_mut::<Assets<AnimationGraph>>().add(graph))
}

fn update_preview(world: &mut World) {
    use bevy_animation_bsn::upstream::engine::core::ragdoll::definition::Ragdoll;

    let workspace = world.resource::<Workspace>();
    let Some(base) = workspace
        .preview_scene
        .clone()
        .filter(|_| workspace.preview_dirty)
    else {
        return;
    };
    let server = world.resource::<AssetServer>();
    if !server.is_loaded_with_dependencies(base.id()) {
        if server.load_state(base.id()).is_failed()
            || server
                .get_load_states(base.id())
                .is_some_and(|(_, _, state)| {
                    matches!(state, RecursiveDependencyLoadState::Failed(_))
                })
        {
            world.resource_mut::<Workspace>().preview_scene = None;
            status_bar::notify_error(
                world,
                "The animated scene or one of its assets could not load.",
            );
        }
        return;
    }
    let Some(mut scene) = world
        .resource::<Assets<AnimatedScene>>()
        .get(&base)
        .cloned()
    else {
        return;
    };
    let ragdoll = match (&workspace.draft, workspace.path.as_deref()) {
        (Some(Draft::Other(document)), Some(path))
            if UpstreamAssetKind::from_path(Path::new(path))
                == Some(UpstreamAssetKind::Ragdoll) =>
        {
            match ron::from_str::<Ragdoll>(document.source()) {
                Ok(ragdoll) => Some(ragdoll),
                Err(error) => {
                    world.resource_mut::<Workspace>().preview_dirty = false;
                    status_bar::notify_error(world, error.to_string());
                    return;
                }
            }
        }
        _ => None,
    };
    let rebuild_ragdoll = ragdoll.is_some();
    if let Some(ragdoll) = ragdoll {
        despawn_preview(world);
        scene.ragdoll = Some(world.resource_mut::<Assets<Ragdoll>>().add(ragdoll));
        scene.processed_scene = None;
    } else if workspace.preview.is_some() {
        let Some(player) = preview_player(world) else {
            return;
        };
        if let Some(graph) = preview_graph(world, &scene)
            && let Some(mut playback) = world.get_mut::<AnimationGraphPlayer>(player)
        {
            playback.start(graph);
        }
        world.resource_mut::<Workspace>().preview_dirty = false;
        return;
    }
    let graph = preview_graph(world, &scene);
    let base = if rebuild_ragdoll {
        world.resource_mut::<Assets<AnimatedScene>>().add(scene)
    } else {
        base
    };
    let entity = world
        .spawn((
            EditorEntity,
            Name::new("Upstream animation preview"),
            AnimatedSceneHandle {
                handle: base,
                override_source: graph.map(AnimationSource::Graph),
            },
        ))
        .id();
    let mut workspace = world.resource_mut::<Workspace>();
    workspace.preview = Some(entity);
    workspace.preview_dirty = false;
}

pub(super) fn sync(world: &mut World) {
    poll_load(world);
    if world.resource::<Workspace>().redraw {
        crate::upstream_canvas::redraw(world);
        world.resource_mut::<Workspace>().redraw = false;
    }
    update_preview(world);
    toolbar(world);
    crate::upstream_canvas::sync_properties(world);
}

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<Workspace>()
        .add_plugins((
            crate::upstream_canvas::plugin,
            PhysicsPlugins::new(FixedPostUpdate),
            UpstreamAnimationPlugin::default(),
        ))
        .add_observer(preview_input_changed)
        .add_systems(Update, update_ports_on_load.before(sync))
        .add_systems(OnExit(jackdaw_editor_core::AppState::Editor), close);
    app.world_mut()
        .get_resource_or_init::<AssetKinds>()
        .register(AssetKind::compiled(
            ASSET_KIND,
            "Upstream Animation",
            UpstreamAnimationDocument::type_path(),
        ));
}
