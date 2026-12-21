//! 作者内容分类与常数时间的数量、行号映射，不扫描场景实体或完整角色集合。

use crate::authoring::EditorSceneDraft;
use super::inventory::LayerInventory;

pub(super) type CameraIdentity = (
    bevy::prelude::Vec3,
    f32,
    f32,
    f32,
    bevy::prelude::UVec2,
    bool,
);

pub(super) struct PendingFocus {
    pub target: crate::ui::scene_context_menu::SceneObjectTarget,
    pub camera: CameraIdentity,
    pub task: bevy::tasks::Task<Option<(bevy::prelude::Vec3, bevy::prelude::Vec3)>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::ui) enum LayerList {
    #[default]
    Water,
    Vegetation,
    Surface,
    Boundary,
    DomainLayers,
    DomainObjects,
}

pub(crate) use feathrise_editor_scene_model::tree::AuthorLayerCategory;

impl LayerList {
    pub(in crate::ui) const ALL: [Self; 6] = [
        Self::Water, Self::Vegetation, Self::Surface, Self::Boundary, Self::DomainLayers, Self::DomainObjects,
    ];

    pub(super) fn author_category(self) -> Option<AuthorLayerCategory> {
        match self {
            Self::Water => Some(AuthorLayerCategory::Water),
            Self::Vegetation => Some(AuthorLayerCategory::Vegetation),
            Self::Surface => Some(AuthorLayerCategory::Surface),
            Self::Boundary => Some(AuthorLayerCategory::Boundary),
            _ => None,
        }
    }

    pub(super) fn label(self, domain: Option<&crate::game_authoring::scene_interaction::SceneInteractionState>) -> &'static str {
        match self {
            Self::Water => AuthorLayerCategory::Water.label(),
            Self::Vegetation => AuthorLayerCategory::Vegetation.label(),
            Self::Surface => AuthorLayerCategory::Surface.label(),
            Self::Boundary => AuthorLayerCategory::Boundary.label(),
            Self::DomainLayers => domain.and_then(|state| state.snapshot.as_ref()).map_or("", |snapshot| snapshot.layer_label),
            Self::DomainObjects => domain.and_then(|state| state.snapshot.as_ref()).map_or("", |snapshot| snapshot.object_label),
        }
    }

    pub(in crate::ui) fn count(self, draft: &EditorSceneDraft, inventory: &LayerInventory, domain: Option<&crate::game_authoring::scene_interaction::SceneInteractionState>) -> usize {
        match self {
            Self::Water => inventory.count(AuthorLayerCategory::Water),
            Self::Vegetation => inventory.count(AuthorLayerCategory::Vegetation),
            Self::Surface => inventory.count(AuthorLayerCategory::Surface),
            Self::Boundary => draft.boundaries.as_ref().map_or(0, |doc| doc.paths.len()),
            Self::DomainLayers => domain.and_then(|state| state.snapshot_for(draft)).map_or(0, |snapshot| snapshot.layer_count),
            Self::DomainObjects => domain.and_then(|state| state.snapshot_for(draft)).map_or(0, |snapshot| snapshot.object_count),
        }
    }
}
