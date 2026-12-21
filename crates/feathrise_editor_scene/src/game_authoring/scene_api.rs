//! 现有游戏作者适配实际使用的场景会话与UI出口；保留唯一状态和算法，不复制普通编辑器实现。

#[cfg(feature = "validation")]
pub mod validation;

pub mod resources {
    #[cfg(any(test, feature = "runtime_test_support", feature = "validation"))]
    pub use crate::resources::EditorAssetCatalog;
    pub use crate::resources::{
        SceneCursorHit, SceneEditorState, SceneEditorViewportState,
    };
}
#[cfg(any(test, feature = "runtime_test_support"))]
pub mod components {
    pub use crate::components::SceneLoadingRecoveryButton;
}
pub mod authoring {
    pub use crate::authoring::brush_path_dab_count;
    #[cfg(any(test, feature = "runtime_test_support"))]
    pub mod test_support {
        pub use crate::authoring::test_support::*;
    }
    pub use crate::authoring::domain_documents::{DomainHistoryPreview, ReentryHistory};
    #[cfg(any(test, feature = "runtime_test_support"))]
    pub use crate::authoring::EditorCommand;
    pub use crate::authoring::{
        EditorAuthoringSession, EditorSceneDraft,
    };
    pub use crate::authoring::{TerrainLiveAdoption, TerrainLiveReceipt, TerrainLiveSet};
    #[cfg(any(test, feature = "runtime_test_support"))]
    pub use crate::authoring::terrain_live_test_support;
}
pub mod asset_catalog {
    pub use crate::asset_catalog::SelectedProjectAsset;
    #[cfg(any(test, feature = "runtime_test_support", feature = "validation"))]
    pub use crate::asset_catalog::request_asset_reveal;
}
#[cfg(feature = "validation")]
pub mod ui {
    pub mod scene_context_menu {
        pub use crate::ui::scene_context_menu::{SceneMenuAction, queue_domain_action_for_validation};
    }
}
pub mod viewport {
    pub use crate::viewport::{LayerCandidateState, SceneEditorBrushGizmos};
    pub mod modes {
        pub use crate::viewport::modes::ViewportModeState;
    }
    pub mod vegetation_ground {
        #[cfg(any(test, feature = "runtime_test_support"))]
        pub use crate::viewport::vegetation_ground::test_support;
        pub use crate::viewport::vegetation_ground::VegetationGroundCursor;
    }
    pub mod snapping {
        pub use crate::viewport::snapping::{EditorGridGizmos, EditorGridOutlineGizmos};
    }
}
