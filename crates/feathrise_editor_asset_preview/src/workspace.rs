//! 标签恢复必须等唯一资产会话归还，并再次核对完整路径与代次。
use bevy::prelude::*;
use feathrise_editor_animation_model::media::*;
use feathrise_editor_scene_model::preview::{file_preview_path, subassets::*};

/// 重新借回唯一视图时最多核对64项目录；完整加载后才恢复倍率、轨道和两种平移。
pub fn restore_navigation(
    mut commands: Commands,
    server: Res<AssetServer>,
    mut media: ResMut<AssetPreviewWorkspace>,
    mut state: ResMut<AssetPreviewState>,
    mut navigation: ResMut<AssetPreviewNavigation>,
    mut roots: Query<&mut Visibility, With<AssetPreviewModelRoot>>,
) {
    if !media.central_active || !media.restore_view {
        return;
    }
    let Some(entry) = media.expanded.as_mut() else {
        return;
    };
    // 场景原位编辑也可能加载同一文件，等唯一画布交还给本标签后再消费快照。
    if file_preview_path(&state) != Some(entry.path.as_str())
        || state.selected_tab.is_some_and(|id| id != entry.id)
    {
        return;
    }
    if matches!(
        state.content,
        AssetPreviewContent::Audio {
            phase: AssetPreviewPhase::Ready | AssetPreviewPhase::Failed,
        }
    ) {
        media.restore_view = false; // 音频不需要恢复相机；完整准备或明确失败都交给专用播放器回显。
        return;
    }
    // 小预览可能只在看单个图元；恢复整模相机前也要归还同一个观察目标。
    if entry.target == AssetPreviewModelTarget::Scene0
        && state.model.as_ref().is_some_and(|model| model.target != entry.target)
    {
        if let Err(error) = show_scene0(&mut commands, &mut state, &mut navigation, &mut roots) {
            state.status = error;
        }
        return;
    }
    if let AssetPreviewModelTarget::Primitive(id) = entry.target
        && let Some(model) = state.model.as_mut()
        && model.target != entry.target
    {
        if model.catalog.phase == AssetPreviewCatalogPhase::Ready {
            if let Err(error) = show_primitive(
                id, &mut commands, &server, &mut state, &mut navigation, &mut roots,
            ) {
                state.status = error;
                entry.target = AssetPreviewModelTarget::Scene0;
                entry.framed = false;
            }
        } else if model.catalog.phase == AssetPreviewCatalogPhase::Failed {
            entry.target = AssetPreviewModelTarget::Scene0;
            entry.framed = false;
        }
        return;
    }
    if matches!(
        state.content,
        AssetPreviewContent::Image {
            phase: AssetPreviewPhase::Ready,
            ..
        } | AssetPreviewContent::Model {
            phase: AssetPreviewPhase::Ready,
            ..
        }
    ) {
        entry.restore(&mut navigation);
        media.restore_view = false;
    }
}
