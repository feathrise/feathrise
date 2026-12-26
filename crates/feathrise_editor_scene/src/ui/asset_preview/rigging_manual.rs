//! 手工关节命令接入当前资产树的文件身份和场景结构编辑权限。
use super::super::{AnimationEditorState, DocumentState, gltf_tree::TreeView, structure_edits};
use crate::{authoring::EditorAuthoringSession, resources::SceneEditorState};
use bevy::prelude::*;
use feathrise_editor_animation_model::data::BoneCollectionEdit;
use feathrise_editor_glb_model::rigging::{RiggingOperations, resources::RiggingState};
use feathrise_editor_scene_model::rigging::ManualSubmit;

pub(super) fn submit(
    mut requests: MessageReader<ManualSubmit>,
    mut target: ParamSet<(TreeView, ResMut<AnimationEditorState>)>,
    mut state: ResMut<RiggingState>,
    mut editor: ResMut<SceneEditorState>,
    session: Option<Res<EditorAuthoringSession>>,
    documents: Res<DocumentState>,
    operations: Res<RiggingOperations>,
) {
    let Some(request) = requests.read().last() else { return; };
    let (source, edit, pending, collection) = match request {
        ManualSubmit::Status(reason) => { editor.status.clone_from(reason); return; }
        ManualSubmit::Edit { source, edit, pending } => (source, edit.clone(), *pending, None),
        ManualSubmit::Collection { source, edit } => (source, None, None, Some(edit.clone())),
    };
    let Some(tool) = state.manual.as_mut() else { return; };
    if !std::ptr::eq(tool.source.as_ptr(), std::sync::Arc::as_ptr(source)) { return; }
    let tree = target.p0();
    let Some(binding) = tree.menu_active(&editor).then(|| tree.freeze_file()).flatten()
        .filter(|key| key.tab == tool.tab && key.path == tool.path) else {
        editor.status = "请等待当前模型目录完成刷新".into();
        return;
    };
    let Some(session) = session else { editor.status = "缺少工程文档".into(); return; };
    let bind = operations.bind_manual;
    let index = collection.as_ref().map(|edit| match edit {
        BoneCollectionEdit::Create { .. } => source.bone_collections().len(),
        _ => tool.collection,
    });
    // 集合和静置骨架都随当前 GLB 草稿保存。空操作不刷新预览，也不占用撤销历史。
    match structure_edits::queue_from_if_changed(&mut target.p1(), &binding, &session, &documents, source, move |structure| {
        if let Some(edit) = collection { return structure.edit_bone_collection(edit); }
        if let Some(edit) = edit { structure.edit_joint(edit)?; } else { bind(structure)?; }
        Ok(true)
    }) {
        Ok(()) => {
            tool.pending = pending;
            tool.pending_collection = index;
        }
        Err(error) => editor.status = error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState};
    use feathrise_editor_glb_model::rigging::manual::Tool;
    use std::sync::Arc;
    use feathrise_editor_animation_model::{data::AnimationDocument, media::AssetPreviewState};
    #[test]
    fn quick_joint_drag_uses_the_press_and_lost_input_restores_the_original_pose() {
        use bevy::{ecs::system::RunSystemOnce, ui::RelativeCursorPosition};
        use feathrise_editor_core::PresetWorkspaceState;
        use crate::{authoring::test_support::{asset_pointer_canvas, quick_drag},
            ui::{asset_preview::AssetPreviewWorkspace}};
        use feathrise_editor_core::PresetWorkspaceTab;

        let path = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"),
            "/../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_animated_rig.glb"));
        let doc = Arc::new(AnimationDocument::load(path).unwrap());
        for interrupted in [false, true] {
            let mut tool = Tool { path: "fixture.glb".into(), tab: 1, ..default() };
            tool.select(0, &doc);
            let before = tool.point(0).unwrap();
            let mut app = App::new();
            app.init_resource::<SceneEditorState>().init_resource::<SceneEditorSidebarState>()
                .init_resource::<PresetWorkspaceState>().init_resource::<DocumentState>()
                .init_resource::<AssetPreviewWorkspace>()
                .insert_resource(AssetPreviewState { selected_tab: Some(1), selected_path: Some(tool.path.clone()), ..default() })
                .init_resource::<RiggingState>()
                .insert_resource(feathrise_editor_scene_model::rigging::RigHost { can_input: true, ..default() });
            app.world_mut().resource_mut::<RiggingState>().manual = Some(tool);
            app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::AssetPreview;
            app.world_mut().resource_mut::<SceneEditorSidebarState>().right = EditorRightSidebarTab::Rigging;
            let canvas = asset_pointer_canvas(&mut app, before);
            let end = Vec2::X * 0.08;
            let input = feathrise_editor_rigging::test_support::landmark_input;
            let point = |app: &App| app.world().resource::<RiggingState>().manual.as_ref().unwrap().point(0).unwrap();
            if interrupted {
                app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
                app.world_mut().run_system_once(input).unwrap();
                app.world_mut().get_mut::<RelativeCursorPosition>(canvas).unwrap().normalized = Some(end);
                app.world_mut().run_system_once(input).unwrap();
                assert!(point(&app).x > before.x);
                *app.world_mut().resource_mut::<ButtonInput<MouseButton>>() = default();
            } else {
                quick_drag(&mut app, Vec2::ZERO, end);
            }
            app.world_mut().run_system_once(input).unwrap();
            let state = app.world().resource::<RiggingState>();
            assert!(state.drag.is_none());
            assert_eq!(state.manual.as_ref().unwrap().dragged, !interrupted);
            if interrupted { assert!(point(&app).abs_diff_eq(before, 1e-6)); }
            else { assert!(point(&app).x > before.x); }
        }
    }

    use bevy::ecs::system::{IntoSystem, System};
    #[test]
    fn manual_skeleton_controls_share_workspace_resources() {
        let mut world = World::new();
        IntoSystem::into_system(submit).initialize(&mut world);
    }
}
