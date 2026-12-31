//! 自有工程动画作者历史与磁盘资产热更验收；原控件、保存和AssetServer各自保持唯一实现。

mod io;
mod resources;
mod systems;
mod types;

#[cfg(feature = "validation")]
pub(in crate::standalone) use systems::{expanded_model_ready, reveal_asset};
use bevy::prelude::*;

fn timeline_fixture_enabled() -> bool {
    matches!(std::env::var("FEATHRISE_TIMELINE_TREE_VALIDATION").as_deref(), Ok("1" | "pose-weights"))
}

fn composition_reopen() -> bool {
    cfg!(feature = "validation") && std::env::var("FEATHRISE_GLB_COMPOSITION_VALIDATION").as_deref() == Ok("reopen")
}

#[cfg(feature = "validation")]
fn pose_weights_only() -> bool {
    std::env::var("FEATHRISE_TIMELINE_TREE_VALIDATION").as_deref() == Ok("pose-weights")
}

pub(super) fn install(app: &mut App) {
    if std::env::var("NEW_EDITOR_NATIVE_SMOKE_AUTHOR_TOOLS").as_deref() == Ok("1")
        && std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR").is_some()
        && std::env::var("NEW_EDITOR_NATIVE_SMOKE_SAVE").as_deref() == Ok("1")
    {
        app.init_resource::<resources::Fixture>();
    }
}

pub(super) fn begin(world: &mut World) -> Result<(), String> {
    systems::begin(world)
}

pub(super) fn advance(world: &mut World) -> Option<Result<serde_json::Value, String>> {
    systems::advance(world)
}
