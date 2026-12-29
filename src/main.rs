#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use bevy::{
    pbr::BuildIndirectParametersBindGroups,
    prelude::*,
    render::{Render, RenderApp, RenderSystems},
};

fn main() -> AppExit {
    jackdaw::launch::run(install_render_cleanup)
}

fn install_render_cleanup(app: &mut App) {
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        render.add_systems(
            Render,
            clear_indirect_bind_groups.in_set(RenderSystems::Cleanup),
        );
    }
}

// Bevy 3bd7fa0 rebuilds the indirect job offsets every frame, but skips
// replacing the bind groups when prepare_preprocess_bind_groups has no
// indirect work. During scene changes the next frame's offsets can then
// address the previous, smaller buffer. Limit the groups to their own frame.
fn clear_indirect_bind_groups(mut commands: Commands) {
    commands.remove_resource::<BuildIndirectParametersBindGroups>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Resource, Default)]
    struct Frames(Vec<bool>);

    #[test]
    fn indirect_groups_are_visible_only_in_the_frame_that_prepared_them() {
        let mut app = App::new();
        let mut render = bevy::app::SubApp::new();
        render.add_schedule(Render::base_schedule());
        render.init_resource::<Frames>();
        render.add_systems(
            Render,
            (|groups: Option<Res<BuildIndirectParametersBindGroups>>,
              mut frames: ResMut<Frames>| {
                frames.0.push(groups.is_some());
            })
            .in_set(RenderSystems::Render),
        );
        app.insert_sub_app(RenderApp, render);
        install_render_cleanup(&mut app);

        let world = app.sub_app_mut(RenderApp).world_mut();
        for prepare in [true, false, true] {
            if prepare {
                world.insert_resource(BuildIndirectParametersBindGroups::new());
            }
            world.run_schedule(Render);
        }
        assert_eq!(world.resource::<Frames>().0, [true, false, true]);
    }
}
