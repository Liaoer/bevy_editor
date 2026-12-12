//! Extension-side adapters for operations missing from the upstream facade.
//! Only this crate needs knowledge of Jackdaw's command and document storage.

pub mod document;
use bevy::prelude::*;
use jackdaw_commands::CommandHistory;
use jackdaw_extension::selection::Selection;

/// Group synchronous operators that already record their own undo commands.
/// Adding a scene snapshot would replay their changes twice. The body must
/// not switch histories, call undo/redo, or write unrecorded scene changes.
pub fn command_transaction<T>(
    world: &mut World,
    label: &str,
    action: impl FnOnce(&mut World) -> Result<T, String>,
) -> Result<T, String> {
    let selection = world
        .get_resource::<Selection>()
        .ok_or("Missing editor selection")?
        .entities
        .clone();
    let (span, redo) = {
        let mut history = world
            .get_resource_mut::<CommandHistory>()
            .ok_or("Missing editor history")?;
        (
            history.begin_span(),
            std::mem::take(&mut history.redo_stack),
        )
    };
    match action(world) {
        Ok(value) => {
            let mut history = world.resource_mut::<CommandHistory>();
            if !history.end_span(span, label) {
                history.redo_stack = redo;
            }
            Ok(value)
        }
        Err(reason) => {
            let edits = world.resource_mut::<CommandHistory>().take_span(span);
            for mut edit in edits.into_iter().rev() {
                edit.undo(world);
            }
            world.resource_mut::<CommandHistory>().redo_stack = redo;
            world.resource_scope(|world, mut current: Mut<Selection>| {
                current.select_multiple(&mut world.commands(), &selection);
            });
            world.flush();
            Err(reason)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jackdaw_commands::EditorCommand;
    use jackdaw_extension::selection::Selected;

    #[derive(Default, Resource)]
    struct Count(i32);
    struct Add;
    impl EditorCommand for Add {
        fn execute(&mut self, world: &mut World) {
            world.resource_mut::<Count>().0 += 1;
        }
        fn undo(&mut self, world: &mut World) {
            world.resource_mut::<Count>().0 -= 1;
        }
        fn description(&self) -> &str {
            "add"
        }
    }
    fn add(world: &mut World) {
        world.resource_scope(|w, mut h: Mut<CommandHistory>| h.execute(Box::new(Add), w));
    }
    #[test]
    fn one_undo_for_two_commands_and_redo_survives_cancel_and_noop() {
        let mut w = World::new();
        w.init_resource::<Count>();
        w.init_resource::<Selection>();
        assert!(command_transaction(&mut w, "missing", |_| Ok(())).is_err());
        w.init_resource::<CommandHistory>();
        command_transaction(&mut w, "group", |w| {
            add(w);
            add(w);
            Ok(())
        })
        .unwrap();
        assert_eq!(w.resource::<Count>().0, 2);
        w.resource_scope(|w, mut h: Mut<CommandHistory>| h.undo(w));
        assert_eq!(w.resource::<Count>().0, 0);
        let selected = w.spawn(Selected).id();
        w.resource_mut::<Selection>().entities.push(selected);
        let failure = command_transaction::<()>(&mut w, "cancel", |w| {
            add(w);
            w.resource_mut::<Selection>().entities.clear();
            w.entity_mut(selected).remove::<Selected>();
            Err("refused".into())
        });
        assert_eq!(failure.unwrap_err(), "refused");
        assert_eq!(w.resource::<Count>().0, 0);
        assert_eq!(w.resource::<Selection>().primary(), Some(selected));
        assert!(w.get::<Selected>(selected).is_some());
        command_transaction(&mut w, "noop", |_| Ok(())).unwrap();
        w.resource_scope(|w, mut h: Mut<CommandHistory>| h.redo(w));
        assert_eq!(w.resource::<Count>().0, 2);
    }
}
