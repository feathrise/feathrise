//! 外部正文可以借用唯一资产视口，指定一个 GLTF 图元作为唯一显示目标。

use bevy::prelude::*;

use super::{AssetPreviewNavigation, types::*};

pub(crate) use feathrise_editor_core::EmbeddedPreviewHost;

/// 正文可给公共视口提供开场视角与画布高度，后续操作仍由同一个视口控制器管理。
#[derive(Component)]
pub(crate) struct EmbeddedPreviewView {
    pub(crate) initial: feathrise_editor_core::viewport::ViewportView,
    pub(crate) height: f32,
    pub(crate) scene_lighting: bool,
}

/// 普通资产浏览暂时借走视口时，正文原位保留操作提示。
#[derive(Component)]
pub(crate) struct EmbeddedPreviewIdle;

/// 模型画布的部件数、三角数与加载诊断随当前组合更新。
#[derive(Component, Clone, Default)]
pub(crate) struct EmbeddedModelCaption;

pub(crate) fn primitive_preview_reference(reference: &str) -> Option<(&str, AssetPreviewPrimitiveId)> {
    let (path, label) = reference.split_once('#')?;
    if preview_file_kind(path) != AssetPreviewFileKind::Model {
        return None;
    }
    let (mesh, primitive) = crate::ui::gltf_browser::primitive_label_indices(label)?;
    Some((path, AssetPreviewPrimitiveId { mesh: mesh.parse().ok()?, primitive: primitive.parse().ok()? }))
}

/// 图元、目录与失败状态均由资产预览持有，正文只指定期望的图元身份。
pub(super) fn advance_embedded_target(
    mut commands: Commands,
    server: Res<AssetServer>,
    mut state: ResMut<AssetPreviewState>,
    mut navigation: ResMut<AssetPreviewNavigation>,
    mut scene_roots: Query<&mut Visibility, With<AssetPreviewModelRoot>>,
) {
    let Some(id) = state.embedded_primitive else { return; };
    let Some(model) = state.model.as_ref() else { return; };
    if model.selected_primitive.is_some()
        || matches!(state.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Failed, .. })
    {
        return; // 同代成功或明确失败只采用一次；资源热更后原目录会重新推进。
    }
    let result = match model.catalog.phase {
        AssetPreviewCatalogPhase::Ready => super::interaction::show_primitive(
            id, &mut commands, &server, &mut state, &mut navigation, &mut scene_roots,
        ),
        AssetPreviewCatalogPhase::Failed => Err(model.catalog.status.clone()),
        _ => return,
    };
    if let Err(error) = result {
        if let AssetPreviewContent::Model { phase, .. } = &mut state.content {
            *phase = AssetPreviewPhase::Failed;
        }
        state.status = error;
    }
}
