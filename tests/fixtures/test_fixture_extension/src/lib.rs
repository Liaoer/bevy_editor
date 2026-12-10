//! Minimal cdylib fixture for `tests/dylib_loading.rs`.
//!
//! Registers one operator. No windows, no input contexts. The
//! integration tests exercise the loader's own job (open, ABI check,
//! catalog entry, handle retention); cross-boundary component
//! dispatch needs the `dylib` feature plus `jackdaw_sdk` for type
//! coherence and lives in a separate harness.

use std::sync::atomic::{AtomicUsize, Ordering};

use bevy::prelude::*;
use jackdaw_extension::prelude::*;

pub struct TestFixtureExtension;

static DROP_COUNT: AtomicUsize = AtomicUsize::new(0);

impl Drop for TestFixtureExtension {
    fn drop(&mut self) {
        DROP_COUNT.fetch_add(1, Ordering::Relaxed);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn jackdaw_test_drop_count() -> usize {
    DROP_COUNT.load(Ordering::Relaxed)
}

impl JackdawExtension for TestFixtureExtension {
    fn id(&self) -> String {
        "test_fixture".to_string()
    }

    fn register(&self, ctx: &mut ExtensionRegistrar<'_>) {
        ctx.register_operator::<SpawnMarkerOp>();
    }
}

#[operator(id = "test_fixture.spawn_marker", label = "Spawn Marker")]
fn spawn_marker(_: In<OperatorParameters>, mut commands: Commands) -> OperatorResult {
    commands.spawn(Name::new("test_fixture_marker"));
    OperatorResult::Finished
}

#[unsafe(no_mangle)]
pub fn jackdaw_extension_ctor() -> Box<dyn JackdawExtension> {
    Box::new(TestFixtureExtension)
}
