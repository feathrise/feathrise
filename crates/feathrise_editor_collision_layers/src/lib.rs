//! 工程全局碰撞工作页；物理位只存在于 SDK 的目录和运行时适配中。
mod components;
mod controls;
mod matrix;
mod persistence;
mod references;
mod resources;
mod response;
mod selector;
mod types;
mod view;

use bevy::{
    prelude::*,
    tasks::{IoTaskPool, Task, futures::check_ready},
    text::EditableText,
};
use components::{Action, Field};
use controls::{input, poll};
use feathrise_editor_assets::files::workspace_asset_root;
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_core::{
    AssetPreviewFocus, PresetWorkspaceState, PresetWorkspaceTab, WorkspaceDomainState,
};
use feathrise_editor_preset_workspace::collision::{
    CloseCollisionSettings, CollisionStage, CollisionWork, OpenCollisionSettings, ReferenceScope,
    Scan,
};
use feathrise_editor_ui::{EditorButtonClick, InteractionButton, colors};
use feathrise_scene_content::{CollisionCatalog, CollisionLayerId, CollisionResponse};
use persistence::{Outcome, ReferenceResults};
use resources::Panel;
use types::*;
use view::{button, styled_button, visible};

#[cfg(feature = "test-support")]
pub mod testing {
    pub use super::persistence::{Outcome, scan_disk};
}

const TAB: PresetWorkspaceTab = PresetWorkspaceTab::Domain("feathrise.collision-layers", 0);

pub struct CollisionLayersPlugin;

impl Plugin for CollisionLayersPlugin {
    fn build(&self, app: &mut App) {
        selector::install(app);
        matrix::install(app);
        view::install(app);
        app.init_resource::<CollisionCatalog>()
            .init_resource::<CollisionWork>()
            .init_resource::<Panel>()
            .add_systems(
                Update,
                input
                    .in_set(CollisionStage::Input)
                    .in_set(SceneEditorSystemSet::Input),
            )
            .add_systems(
                Update,
                poll.after(CollisionStage::Sources)
                    .in_set(SceneEditorSystemSet::Tasks),
            );
    }
}
