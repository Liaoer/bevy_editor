//! Import graphs as the same BSN definition the runtime reads.
use std::{
    io::Write,
    path::{Path, PathBuf},
};

use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, block_on, poll_once},
};
use jackdaw_api::prelude::*;
use jackdaw_editor_core::{
    native_dialog::{self, DialogPurpose},
    project::ProjectRoot,
    status_bar,
};

use crate::graph_doc::{
    AnimationGraphDoc, graph_file_path, graph_file_text, graph_path_for_name, install_graph,
    read_definition,
};

#[derive(Resource)]
struct PickGraph {
    project: PathBuf,
    upstream: bool,
    task: Task<Option<PathBuf>>,
}

pub(super) fn plugin(app: &mut App) {
    app.add_systems(Update, poll_import);
}

/// Import a supported animation graph into the project's animation folder.
#[operator(
    id = "animation.graph.import",
    writes_disk = true,
    label = "Import Animation Graph",
    description = "Import a BSN graph or a supported upstream .animgraph.ron graph, then open it.",
    allows_undo = false,
    params(
        path(String, doc = "Optional source file. Leave empty to choose a graph."),
        upstream(bool, doc = "Keep the upstream runtime document when importing.")
    )
)]
pub(crate) fn animation_graph_import(
    params: In<OperatorParameters>,
    mut commands: Commands,
) -> OperatorResult {
    let source = params
        .as_str("path")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    let upstream = params.as_bool("upstream").unwrap_or(false);
    commands.queue(move |world: &mut World| {
        if let Some(source) = source {
            finish_import(world, &source, upstream);
            return;
        }
        let Some(project) = world
            .get_resource::<ProjectRoot>()
            .map(|project| project.root.clone())
        else {
            return;
        };
        if world.contains_resource::<PickGraph>() {
            return;
        }
        let dialog = native_dialog::file_dialog(world, DialogPurpose::AnimationGraph)
            .set_title("Import animation graph")
            .add_filter("Animation graphs", &["bsn", "bsb", "ron"]);
        let task = AsyncComputeTaskPool::get().spawn(async move {
            dialog
                .pick_file()
                .await
                .map(|file| file.path().to_path_buf())
        });
        world.insert_resource(PickGraph {
            project,
            upstream,
            task,
        });
    });
    OperatorResult::Finished
}

fn poll_import(world: &mut World) {
    let Some(mut pick) = world.get_resource_mut::<PickGraph>() else {
        return;
    };
    let Some(result) = block_on(poll_once(&mut pick.task)) else {
        return;
    };
    let pick = world
        .remove_resource::<PickGraph>()
        .expect("polled graph picker");
    if let Some(path) = result
        && world
            .get_resource::<ProjectRoot>()
            .is_some_and(|project| project.root == pick.project)
    {
        native_dialog::remember_pick(world, DialogPurpose::AnimationGraph, &path);
        finish_import(world, &path, pick.upstream);
    }
}

fn finish_import(world: &mut World, source: &Path, upstream: bool) {
    let result = if upstream || crate::upstream_editor::is_bsn(source) {
        crate::upstream_editor::import(world, source)
    } else if crate::upstream_editor::leave(world) {
        import(world, source)
    } else {
        return;
    };
    match result {
        Ok(path) => {
            jackdaw_editor_core::open_window_in_default_area_if_absent(
                world,
                crate::graph_window::GRAPH_WINDOW_ID,
            );
            status_bar::notify_info(world, format!("Imported {path}"));
        }
        Err(error) => status_bar::notify_error(world, error),
    }
}

fn import(world: &mut World, source: &Path) -> Result<String, String> {
    if world.resource::<AnimationGraphDoc>().dirty {
        return Err("Save the open animation graph before importing another graph.".into());
    }
    let project = world
        .get_resource::<ProjectRoot>()
        .ok_or("Open a project to import a graph.")?;
    let source_name = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Invalid source filename.")?;
    let upstream_stem = source_name.strip_suffix(".animgraph.ron");
    if upstream_stem.is_none() && !jackdaw_bsn::is_document_path(source) {
        return Err(
            "Choose a BSN graph (.bsn or .bsb) or an upstream .animgraph.ron graph.".into(),
        );
    }
    let path =
        graph_path_for_name(upstream_stem.unwrap_or_else(|| jackdaw_bsn::asset_stem(source_name)));
    let destination = graph_file_path(project, &path).ok_or("Invalid animation destination.")?;
    let (def, text) = {
        let registry = world.resource::<AppTypeRegistry>().read();
        let def = if let Some(name) = upstream_stem {
            crate::upstream_graph::read(source, &project.assets_dir(), name)?
        } else {
            read_definition(source, &registry)
                .map_err(|error| format!("{}: {error}", source.display()))?
        };
        def.validate_pose_providers(world.resource())?;
        let text = graph_file_text(&def, &registry);
        let decoded = bevy_animation_bsn::parse_animation_graph(&text, &registry)
            .map_err(|error| error.to_string())?;
        if decoded != def {
            return Err("The imported graph could not be encoded in BSN without changes.".into());
        }
        (def, text)
    };
    let parent = destination.parent().ok_or("Missing animation directory.")?;
    std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    if jackdaw_bsn::binary_twin(&destination).exists() {
        return Err(format!("{path} already has a binary asset."));
    }
    let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(|err| err.to_string())?;
    staged
        .write_all(text.as_bytes())
        .map_err(|err| err.to_string())?;
    staged
        .persist_noclobber(&destination)
        .map_err(|err| format!("{path}: {}", err.error))?;
    jackdaw_editor_core::definition_assets::entry_for_file(world, Path::new(&path));
    install_graph(world, &path, def, false);
    Ok(path)
}
