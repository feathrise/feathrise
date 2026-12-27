//! 场景核对当前草稿、悬停和活动根。摆放插件在本系统内完成 World 票据与精确图元查找。
use bevy::prelude::*;
use feathrise_editor_scene_model::placement::selection::{
    LookupSources, LookupTarget, PlacementLookup,
};

use super::super::{
    PlacementMeshResolution, SelectedPlacementViewportState, selected_placement_mesh_info,
};
use crate::authoring::EditorAuthoringSession; // 当前草稿和未保存精确摆放预览根。
use crate::resources::SceneEditorState; // 关闭F12时撤销解析与定位请求。
use crate::types::EditorTool; // 只在选择模式应用候选悬停。
use crate::ui::gltf_browser::EditorGltfBrowserState; // 读取右栏公开稳定网格选择。
use crate::ui::placement_instances::{PlacementInstanceIndex, PlacementRoots, for_each_active_root};
use crate::viewport::content_selection::LayerCandidateState; // 高亮解析消费统一候选的只读身份。 // 正式根按场景和稳定ID O(1)定位小集合。

/// 优先采用当前作者会话的未保存精确预览；否则只接受唯一活动正式根。
pub(crate) fn resolve_active_root(
    scene_id: &feathrise_scene_content::SceneId,
    placement_id: &str,
    session: &EditorAuthoringSession,
    root_index: &PlacementInstanceIndex,
    roots: &PlacementRoots,
) -> Result<Option<(Entity, bool)>, String> {
    if let Some(entity) = session.placement_previews.get(placement_id).copied()
        && roots.is_active(entity, scene_id, placement_id)
    {
        return Ok(Some((entity, true))); // 未保存作者预览与当前草稿一一对应，优先于旧正式版本。
    }

    let mut found = None; // 同图同ID正常情况下只存在一个活动正式根。
    let mut ambiguous = false; // 多个活动根时绝不猜测高亮哪一个空间实例。
    for_each_active_root(root_index, scene_id, placement_id, roots, |entity| {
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
    roots: PlacementRoots,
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
    // 作者预览也必须已在正式索引登记，避免借用上一代 World 的扫描游标。
    let Some(root_revision) = root_index.root_revision(root) else {
        state.reset_if_changed(Some(info.identity), PlacementMeshResolution::WaitingForRoot);
        return;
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
            root_revision,
            author_preview,
            scene_instance,
        },
        sources,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::placement_instances::observe_placement_world_ready;
    use crate::viewport::placement_move::interaction_tests::{app, record, register_formal_root};
    use bevy::{
        asset::AssetApp,
        ecs::system::RunSystemOnce,
        transform::components::TransformTreeChanged,
        world_serialization::{
            WorldAsset, WorldAssetRoot, WorldInstance, WorldInstanceReady, WorldInstanceSpawner,
            WorldSerializationPlugin,
        },
    };
    use feathrise_editor_animation_model::surface::NodeSurfaceCandidate;

    fn resolve(app: &mut App) -> &SelectedPlacementViewportState {
        app.world_mut().run_system_once(resolve_selected_placement_mesh).unwrap();
        app.world().resource::<SelectedPlacementViewportState>()
    }

    #[test]
    fn same_id_reload_restarts_partial_lookup_and_retries_missing_or_failed_selection() {
        let (mut app, root, _) = app();
        register_formal_root(&mut app, root, &record());
        app.add_plugins(WorldSerializationPlugin)
            .init_asset::<Mesh>()
            .register_type::<Mesh3d>()
            .register_type::<Transform>()
            .register_type::<GlobalTransform>()
            .register_type::<TransformTreeChanged>()
            .init_resource::<SelectedPlacementViewportState>()
            .insert_resource(feathrise_editor_placement::LOOKUP)
            .add_observer(observe_placement_world_ready);
        app.world_mut().resource_mut::<SceneEditorState>().tool = EditorTool::Inspect;
        app.finish();
        app.cleanup();
        let asset = app.world_mut().resource_mut::<Assets<WorldAsset>>().add(WorldAsset::new(World::new()));
        app.world_mut().entity_mut(root).insert(WorldAssetRoot(asset.clone()));
        for _ in 0..6 { app.update(); }
        let id = **app.world().get::<WorldInstance>(root).unwrap();
        assert_eq!(resolve(&mut app).resolution, PlacementMeshResolution::Missing);

        // 用真实 WorldAsset 修改触发同 ID 就绪。空层级、异常父链和未扫完的前缀均不能沿用。
        let reload = |app: &mut App, content| {
            let before = app.world().resource::<PlacementInstanceIndex>().root_revision(root).unwrap();
            app.world_mut().resource_mut::<Assets<WorldAsset>>().get_mut(&asset).unwrap().world = content;
            for _ in 0..10 { app.update(); }
            assert_eq!(**app.world().get::<WorldInstance>(root).unwrap(), id);
            assert_ne!(app.world().resource::<PlacementInstanceIndex>().root_revision(root), Some(before));
        };
        let geometry = || {
            let mut world = World::new();
            world.spawn(Mesh3d::default());
            world
        };
        reload(&mut app, geometry());
        assert_eq!(resolve(&mut app).resolution, PlacementMeshResolution::Ready);
        let broken = app.world_mut().spawn((NodeSurfaceCandidate { node: Entity::PLACEHOLDER }, ChildOf(root))).id();
        reload(&mut app, World::new());
        assert!(matches!(resolve(&mut app).resolution, PlacementMeshResolution::Failed(_)));
        app.world_mut().despawn(broken);
        let mut large = World::new();
        for _ in 0..feathrise_editor_scene_model::placement::selection::LOOKUP_OPERATIONS_PER_FRAME * 2 {
            large.spawn_empty();
        }
        reload(&mut app, large);
        let prefix = |app: &mut App| resolve(app).lookup.as_ref().unwrap().frames[0].next_child;
        let first = prefix(&mut app);
        assert!(first > 0);
        // 另一票据的迟到就绪不得打断当前游标。
        let stale = WorldInstanceSpawner::default().spawn(Handle::default());
        app.world_mut().trigger(WorldInstanceReady { entity: root, instance_id: stale });
        assert!(prefix(&mut app) > first);
        reload(&mut app, geometry());
        let state = resolve(&mut app);
        assert_eq!(state.resolution, PlacementMeshResolution::Ready);
        assert_eq!(state.source_entities.len(), 1);
        let mesh = state.source_entities[0];
        assert!(app.world().get::<Mesh3d>(mesh).is_some());
    }
}
