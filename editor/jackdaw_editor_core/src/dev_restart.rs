//! Development launcher handoff. The host never opens a DLL named by a request.
//! The launcher changes its active version only after a successful process exit.
use bevy::prelude::*;
use jackdaw_api_internal::pie::PlayState;
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::{
    project::ProjectRoot,
    scene_io::save_worker::saves_in_flight,
    scenes::{Scenes, confirm_dialog::PendingQuit, operators::active_tab_modified},
};

#[derive(Resource, Clone)]
struct DevRestart(PathBuf);

fn directory() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("JACKDAW_DEV_RESTART_DIR")?);
    (dir.is_absolute() && dir.join("session.json").is_file()).then_some(dir)
}

pub(crate) fn install(app: &mut App) {
    if let Some(dir) = directory() {
        app.insert_resource(DevRestart(dir)).add_systems(
            Last,
            poll_launcher
                .run_if(in_state(crate::AppState::Editor))
                .run_if(bevy::time::common_conditions::on_real_timer(
                    Duration::from_millis(250),
                )),
        );
    }
}

fn publish(dir: &Path, name: &str, value: serde_json::Value) -> std::io::Result<()> {
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, value.to_string())?;
    std::fs::rename(tmp, dir.join(name))
}

fn read(dir: &Path, name: &str) -> Option<serde_json::Value> {
    let data = std::fs::read(dir.join(name)).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&data).ok()?;
    (value["session"].as_str()? == dir.file_name()?.to_str()?).then_some(value)
}

fn bundle_active(world: &mut World, id: &str, version: &str) -> bool {
    world
        .get_resource::<jackdaw_loader::LoadedBundles>()
        .and_then(|b| b.0.get(id))
        .is_some_and(|v| v == version)
        && world
            .query::<&jackdaw_api_internal::lifecycle::Extension>()
            .iter(world)
            .any(|ext| ext.id == id)
}

fn poll_launcher(world: &mut World) {
    let dir = world.resource::<DevRestart>().0.clone();
    if !dir.join("ready.json").exists() {
        let Some(session) = read(&dir, "session.json") else {
            return;
        };
        let status = match session["extension_id"].as_str() {
            None => "ready",
            Some(id) if !jackdaw_api_internal::extensions_config::is_extension_enabled(id) => {
                "disabled"
            }
            Some(id)
                if session["version"]
                    .as_str()
                    .is_some_and(|v| bundle_active(world, id, v)) =>
            {
                "loaded"
            }
            Some(_) => "failed",
        };
        if let Err(error) = publish(
            &dir,
            "ready.json",
            json!({"session":session["session"],"status":status}),
        ) {
            warn!("Could not report editor startup: {error}");
            return;
        }
    }
    if read(&dir, "ready.json").is_some_and(|reply| reply["status"] == "failed") {
        if safe_to_exit(world) {
            warn!("Requested development bundle did not activate. Returning to launcher.");
            world.write_message(AppExit::from_code(1));
        }
        return;
    }
    check_request(world);
}

pub(crate) fn handoff(project: &Path) -> bool {
    let Some(dir) = directory() else { return false };
    read(&dir, "session.json").is_some() && acknowledge(&dir, project, None)
}

fn acknowledge(dir: &Path, project: &Path, id: Option<&str>) -> bool {
    let (Some(project), Some(session)) =
        (project.to_str(), dir.file_name().and_then(|s| s.to_str()))
    else {
        return false;
    };
    let result = json!({"session":session,"project":project,"request_id":id});
    match publish(dir, "accepted.json", result) {
        Ok(()) => true,
        Err(error) => {
            warn!("Could not acknowledge editor restart: {error}");
            false
        }
    }
}

fn safe_to_exit(world: &mut World) -> bool {
    !saves_in_flight(world)
        && !active_tab_modified(world)
        && world.get_resource::<Scenes>().is_some_and(|scenes| {
            !scenes
                .tabs
                .iter()
                .enumerate()
                .any(|(i, t)| i != scenes.active && t.dirty)
        })
        && !world
            .get_resource::<PendingQuit>()
            .is_some_and(|q| q.active)
        && world
            .get_resource::<State<PlayState>>()
            .is_none_or(|play| play.get() == &PlayState::Stopped)
        && world
            .run_system_cached(crate::no_dialog_open)
            .unwrap_or(false)
}

fn check_request(world: &mut World) {
    let dir = world.resource::<DevRestart>().0.clone();
    if dir.join("accepted.json").exists() {
        return;
    }
    let Some(request) = read(&dir, "request.json") else {
        return;
    };
    let Some(id) = request["request_id"].as_str().filter(|s| !s.is_empty()) else {
        return;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    if request["action"] != "restart" || request["expires"].as_u64().is_none_or(|end| end <= now) {
        return;
    }
    let Some(root) = world
        .get_resource::<ProjectRoot>()
        .map(|project| project.root.clone())
    else {
        return;
    };
    if !safe_to_exit(world) {
        let status = json!({"session":request["session"],"request_id":id,"status":"waiting_for_save_or_idle"});
        if read(&dir, "status.json").as_ref() != Some(&status) {
            let _ = publish(&dir, "status.json", status);
        }
        return;
    }
    // A cancelled or superseded request cannot be acknowledged.
    if std::fs::rename(dir.join("request.json"), dir.join("claimed.json")).is_err() {
        return;
    }
    if read(&dir, "claimed.json").as_ref() != Some(&request) {
        return;
    }
    if acknowledge(&dir, &root, Some(id)) {
        world.write_message(AppExit::Success);
    } else {
        let _ = std::fs::rename(dir.join("claimed.json"), dir.join("request.json"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{project::ProjectConfig, scenes::SceneTab};

    #[test]
    fn a_catalog_entry_alone_does_not_confirm_bundle_activation() {
        let mut world = World::new();
        let id = "example.tool";
        world.init_resource::<jackdaw_loader::LoadedBundles>();
        world
            .resource_mut::<jackdaw_loader::LoadedBundles>()
            .0
            .insert(id.into(), "2".into());
        assert!(!bundle_active(&mut world, id, "2"));
        world.spawn(jackdaw_api_internal::lifecycle::Extension { id: id.into() });
        assert!(!bundle_active(&mut world, id, "1"));
        assert!(bundle_active(&mut world, id, "2"));
    }

    #[test]
    fn restart_waits_for_inactive_and_active_unsaved_tabs() {
        let directory = tempfile::tempdir().unwrap();
        let dir = directory.path();
        let accepted = dir.join("accepted.json");
        let mut request =
            json!({"session":"other", "request_id":"one", "action":"restart","expires":u64::MAX});

        let mut world = World::new();
        world.init_resource::<Messages<AppExit>>();
        world.insert_resource(DevRestart(directory.path().to_owned()));
        world.insert_resource(ProjectRoot::new(
            directory.path().to_owned(),
            ProjectConfig::default(),
        ));
        let mut scenes = Scenes::default();
        scenes.push_tab(SceneTab::new_untitled(1));
        scenes.push_tab(SceneTab::new_untitled(2));
        world.insert_resource(scenes);
        publish(dir, "request.json", request.clone()).unwrap();
        check_request(&mut world);
        assert!(!accepted.exists());
        request["session"] = json!(dir.file_name().unwrap().to_str().unwrap());
        request["expires"] = json!(0);
        publish(dir, "request.json", request.clone()).unwrap();
        check_request(&mut world);
        assert!(!accepted.exists());
        request["expires"] = json!(u64::MAX);
        publish(dir, "request.json", request).unwrap();
        world.resource_mut::<Scenes>().tabs[1].dirty = true;
        check_request(&mut world);
        assert!(!accepted.exists());
        assert_eq!(read(dir, "status.json").unwrap()["request_id"], "one");
        {
            let mut scenes = world.resource_mut::<Scenes>();
            scenes.tabs[1].dirty = false;
            scenes.tabs[0].dirty = true;
        }
        check_request(&mut world);
        assert!(!accepted.exists());

        world.resource_mut::<Scenes>().tabs[0].dirty = false;
        let overlay = world.spawn(crate::BlocksCameraInput).id();
        check_request(&mut world);
        assert!(!accepted.exists());
        world.despawn(overlay);
        let withdrawn = std::fs::read(dir.join("request.json")).unwrap();
        std::fs::remove_file(dir.join("request.json")).unwrap();
        check_request(&mut world);
        assert!(!accepted.exists());
        std::fs::write(dir.join("request.json"), withdrawn).unwrap();
        check_request(&mut world);
        let reply = read(dir, "accepted.json").unwrap();
        assert_eq!(reply["project"], dir.to_str().unwrap());
        assert_eq!(reply["request_id"], "one");
        check_request(&mut world);
        assert_eq!(world.resource::<Messages<AppExit>>().len(), 1);
    }
}
