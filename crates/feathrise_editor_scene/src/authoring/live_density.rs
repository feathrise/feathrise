//! 按活动场景选择唯一植被预览来源。单笔跨地形预览优先，关闭 F12 后仍完成已接受的发布。
use super::{resources::EditorAuthoringSession, vegetation_compile};
use crate::{resources::SceneEditorState, types::EditorTool};
use bevy::prelude::*;
pub(crate) use feathrise_editor_scene_model::vegetation::preview::LiveBladeDensityState;
use feathrise_editor_scene_model::vegetation::preview::{DensityView, PreviewFrame};
use feathrise_editor_scene_queries::vegetation::VegetationPublisher;
use feathrise_scene_content::SceneId;

pub(crate) fn sync_live_blade_density(
    asset_server: Res<AssetServer>,
    mut images: ResMut<Assets<Image>>,
    editor: Res<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    mut live: ResMut<LiveBladeDensityState>,
    publisher: Option<Res<VegetationPublisher>>,
    active: Res<feathrise_scene_content::ActiveDynamicScene>, // 当前玩法场景身份隔离会话图片。
    mut dynamic: ResMut<feathrise_scene::DynamicBladeDraft>,  // 正式四级窗口读取完整内存快照。
    volume: Option<Res<super::volume_sculpt::VolumeAuthoringState>>,
    cross: Option<Res<super::vegetation_paint_scope::VegetationPaintState>>,
) {
    if cross.as_ref().is_some_and(|state| state.busy()) {
        return;
    }
    let Some(publisher) = publisher else { return };
    let frame = preview_frame(
        &session,
        &editor,
        active.scene_id.as_ref(),
        volume.as_deref(),
    );
    (publisher.sync)(&mut live, frame, &asset_server, &mut images, &mut dynamic);
}

fn preview_frame<'a>(
    session: &'a EditorAuthoringSession,
    editor: &SceneEditorState,
    active: Option<&SceneId>,
    volume: Option<&super::volume_sculpt::VolumeAuthoringState>,
) -> PreviewFrame<'a> {
    let Some(draft) = session.draft.as_ref() else {
        return PreviewFrame::Offline;
    };
    let dynamic = draft.terrain_manifest().is_data_driven();
    if dynamic && active != Some(&draft.scene_id) {
        return PreviewFrame::Offline;
    }
    let Some(definition) = draft.vegetation.as_ref() else {
        return if dynamic {
            PreviewFrame::Waiting
        } else {
            PreviewFrame::Offline
        };
    };
    let view = DensityView {
        definition,
        densities: &draft.vegetation_densities,
        revision: session.vegetation_compiled_revision,
    };
    if !dynamic {
        return if editor.open
            && editor.tool == EditorTool::Vegetation
            && view.revision == session.vegetation_revision
        {
            PreviewFrame::Fixed(view)
        } else {
            PreviewFrame::Offline
        };
    }
    // 刷印期间仍可显示已编译的最新完整输出，换画布与结构变化必须等对应身份就绪。
    let Some(source) = vegetation_compile::capture(session).filter(|source| {
        source.structure_revision == session.vegetation_compiled_structure_revision
            && (view.revision > 0 || session.vegetation_revision == 0)
    }) else {
        return PreviewFrame::Waiting;
    };
    let planar = draft.terrain_manifest().terrain.kind
        != feathrise_scene_content::SceneTerrainKind::Voxel
        && volume.is_none_or(|volume| {
            volume.planar_density_refresh_available(
                Some(&draft.scene_id),
                session.placement_structure_revision,
            )
        });
    PreviewFrame::Dynamic {
        source,
        view,
        planar,
    }
}

#[cfg(test)]
#[path = "live_density_dynamic/tests.rs"]
mod tests;
