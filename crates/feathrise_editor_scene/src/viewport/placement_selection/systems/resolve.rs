//! 场景核对当前草稿、悬停和活动根。摆放插件在本系统内完成 World 票据与精确图元查找。
use bevy::prelude::*;
use feathrise_editor_scene_model::placement::selection::{
    LookupSources, LookupTarget, PlacementLookup,
};
use feathrise_scene::ScenePlacementInstance;

use super::super::{
    PlacementMeshResolution, SelectedPlacementViewportState, selected_placement_mesh_info,
};
use crate::authoring::EditorAuthoringSession; // 当前草稿和未保存精确摆放预览根。
use crate::resources::SceneEditorState; // 关闭F12时撤销解析与定位请求。
use crate::types::EditorTool; // 只在选择模式应用候选悬停。
use crate::ui::gltf_browser::EditorGltfBrowserState; // 读取右栏公开稳定网格选择。
use crate::ui::placement_instances::PlacementInstanceIndex;
use crate::viewport::content_selection::LayerCandidateState; // 高亮解析消费统一候选的只读身份。 // 正式根按场景和稳定ID O(1)定位小集合。

/// 优先采用当前作者会话的未保存精确预览；否则只接受唯一活动正式根。
pub(crate) fn resolve_active_root(
    scene_id: &feathrise_scene_content::SceneId,
    placement_id: &str,
    session: &EditorAuthoringSession,
    root_index: &PlacementInstanceIndex,
    roots: &Query<(Entity, &ScenePlacementInstance)>,
) -> Result<Option<(Entity, bool)>, String> {
    if let Some(entity) = session.placement_previews.get(placement_id).copied()
        && roots.get(entity).is_ok_and(|(_, instance)| {
            instance.scene_id() == scene_id && instance.id() == placement_id && instance.is_active()
        })
    {
        return Ok(Some((entity, true))); // 未保存作者预览与当前草稿一一对应，优先于旧正式版本。
    }

    let mut found = None; // 同图同ID正常情况下只存在一个活动正式根。
    let mut ambiguous = false; // 多个活动根时绝不猜测高亮哪一个空间实例。
    root_index.for_each_active_root(scene_id, placement_id, roots, |entity| {
        if found.replace(entity).is_some() {
            ambiguous = true; // 索引小集合内第二个活动根即构成运行时身份歧义。
        }
    });
    if ambiguous {
        Err(format!("摆放{}同时存在多个活动实例根", placement_id)) // 失败关闭，不发布任何一棵树的部分高亮。
    } else {
        Ok(found.map(|entity| (entity, false))) // 无作者预览时允许当前完整正式根提供空间参照。
    }
}

/// 选择或World票据换代后按固定预算解析全部精确primitive，稳定帧只做有限缓存核验。
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_selected_placement_mesh(
    editor: Res<SceneEditorState>,
    browser: Res<EditorGltfBrowserState>,
    candidates: Res<LayerCandidateState>, // 只读悬停身份，不修改场景树正式选择。
    session: Res<EditorAuthoringSession>,
    root_index: Res<PlacementInstanceIndex>,
    lookup: Res<PlacementLookup>,
    sources: LookupSources,
    mut state: ResMut<SelectedPlacementViewportState>,
    pending: Query<(), With<crate::authoring::DirectMeshPreviewPending>>,
    roots: Query<(Entity, &ScenePlacementInstance)>,
) {
    state.previewing = editor.open
        && editor.tool == EditorTool::Inspect
        && candidates.hover.is_some()
        && !state.explicit_focus_pending(); // 只有显式取景优先于临时悬停。
    let Some(info) = selected_placement_mesh_info(
        &editor,
        &browser,
        &session,
        &candidates,
        state.explicit_focus_pending(),
    ) else {
        if !state.previewing {
            // 跨类别悬停只是隐藏旧覆盖，并未结束正式选择。
            state.clear_click_sequence(); // 关闭F12、换草稿或清空选择后双击必须重新开始。
        }
        state.reset_if_changed(None, PlacementMeshResolution::WaitingForRoot);
        return;
    };
    if !info.valid {
        state.reset_if_changed(Some(info.identity), PlacementMeshResolution::Invalid); // 无效选择只显示诊断，不伪造世界目标。
        return;
    }
    if state.resolved_identity.as_ref() != Some(&info.identity) {
        state.reset_resolution(
            Some(info.identity.clone()),
            PlacementMeshResolution::WaitingForRoot,
        ); // 新稳定身份完整撤销旧根、票据、primitive与范围信用。
    }

    let (root, author_preview) = match resolve_active_root(
        &info.identity.scene_id,
        &info.identity.placement_id,
        &session,
        &root_index,
        &roots,
    ) {
        Ok(Some(root)) => root,
        Ok(None) => {
            state.reset_if_changed(Some(info.identity), PlacementMeshResolution::WaitingForRoot); // 当前活动实例尚未生成，双击请求继续等待。
            return;
        }
        Err(detail) => {
            state.reset_if_changed(Some(info.identity), PlacementMeshResolution::Failed(detail)); // 重复活动根失败关闭，绝不任选空间实例。
            return;
        }
    };
    // 直接网格先建根、再异步加载草稿。子图元完整发布前不能把空层级缓存成缺失。
    if pending.contains(root) {
        state.reset_if_changed(
            Some(info.identity),
            PlacementMeshResolution::WaitingForWorld,
        );
        return;
    }
    let scene_instance = roots
        .get(root)
        .is_ok_and(|(_, instance)| instance.asset_target().is_scene0());
    (lookup.0)(
        &mut state,
        LookupTarget {
            identity: info.identity,
            root,
            author_preview,
            scene_instance,
        },
        sources,
    );
}
