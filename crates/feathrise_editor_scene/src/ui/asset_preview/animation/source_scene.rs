//! 将场景树冻结的 GLB 和源节点交给当前窗口的模型工作台。

use super::super::{
    AssetPreviewNavigation, AssetPreviewState, AssetPreviewWorkspace, DocumentState, workspace,
};
use crate::{
    authoring::{DraftSaveTask, EditorAuthoringSession, GlobalEnvironmentSaveTask},
    resources::{SceneEditorLayoutState, SceneEditorState},
    ui::{
        gltf_browser::TreeReveal,
        scene_context_menu::{SceneContextMenuState, SceneMenuAction, SceneObjectKey, SceneObjectTarget},
        sidebars::SceneEditorSidebarState,
        vegetation_preset_editor::VegetationPresetEditorState,
    },
};
use bevy::prelude::*;
use std::borrow::Cow;
use feathrise_editor_animation_model::{
    media::AssetPreviewModelTarget,
    request::{DirectoryAnimationAction, SourceAnimationNode, checked_clip_path},
    resources::AnimationEditorState,
};

pub(super) fn open(
    menu: Res<SceneContextMenuState>,
    mut tree_opens: MessageReader<crate::ui::scene_motion::OpenSceneAnimation>,
    session: Res<EditorAuthoringSession>,
    saves: (Option<Res<DraftSaveTask>>, Option<Res<GlobalEnvironmentSaveTask>>),
    transition: crate::ui::scene_documents::SceneDocumentTransition,
    documents: Res<DocumentState>,
    preview: Res<AssetPreviewState>,
    navigation: Res<AssetPreviewNavigation>,
    mut editor: ResMut<SceneEditorState>,
    mut media: ResMut<AssetPreviewWorkspace>,
    mut workspaces: ResMut<VegetationPresetEditorState>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    mut animation: ResMut<AnimationEditorState>,
    mut layout: Option<ResMut<SceneEditorLayoutState>>,
    mut reveal: ResMut<TreeReveal>,
    material: (
        Option<Res<crate::ui::scene_source_glb::SourceNodeInspector>>,
        Option<Res<crate::ui::gltf_browser::EditorGltfBrowserState>>,
        Query<&feathrise_editor_ui::EditorButtonClick, (
            With<feathrise_editor_animation_model::assembly::MaterialSlotsButton>,
            Changed<feathrise_editor_ui::EditorButtonClick>,
        )>,
        Option<Res<crate::resources::SceneEditorNumericScrubMouseGuard>>,
    ),
) {
    let slots = (sidebar.right == crate::ui::sidebars::EditorRightSidebarTab::Scene
        && !material.3.as_ref().is_some_and(|guard| guard.blocked())
        && material.2.iter().any(|click| click.is_clicked()))
        .then(|| material.0.as_deref()?.editable_target(material.1.as_deref()?, &editor, &session))
        .flatten().filter(|target| target.allows(SceneMenuAction::EditSourceGlb));
    let clicked = tree_opens.read().map(|event| &event.0).find(|target| {
        matches!(target.key, SceneObjectKey::MainFileAnimation(_))
            || target.allows(SceneMenuAction::EditSourceGlbAnimation)
    });
    let request = menu.ready.as_ref().filter(|request| {
        request.action.is_source_glb_open()
            && request.target.allows(request.action)
    });
    if editor.close_requested || documents.asset_root().as_os_str().is_empty() {
        return;
    }
    let mut focus = None;
    let (path, action) = if let Some((file, _)) = menu.asset_ready.as_ref()
        .filter(|(_, action)| *action == SceneMenuAction::NewSourceGlbAnimation)
    {
        if !file.matches(documents.asset_root(), &media, workspaces.active_tab, &preview) { return; }
        // 独立文件根和场景里的引用根都交给同一动画草稿事务。
        (Cow::Borrowed(file.path.as_str()), Some(DirectoryAnimationAction::Create { node: None }))
    } else {
        let Some((target, menu_action)) = slots.map(|target| (target, Some(SceneMenuAction::EditSourceGlb)))
            .or_else(|| clicked.map(|target| (target, None)))
            .or_else(|| request.map(|request| (&request.target, Some(request.action)))) else { return; };
        // 场景草稿和源文件的独立保存不得并发：先完成场景事务，再切换到模型工作台。
        if editor.save_requested || session.saving
            || saves.0.as_ref().is_some_and(|save| save.task.is_some())
            || saves.1.as_ref().is_some_and(|save| save.task.is_some())
        {
            editor.status = "场景正在保存，请等待完成后再编辑源 GLB".into();
            return;
        }
        // 后台修改可能尚未入栈和标脏；先等它完成，再要求保存完整场景。
        if session.source_glb_busy || session.model_vegetation_busy || session.vegetation_cross_busy
            || session.preset_delete_pending() || transition.busy()
        {
            editor.status = "场景操作正在完成，请等待后保存场景，再编辑源 GLB".into();
            return;
        }
        if !target.current(&editor, &session) { return; }
        if editor.dirty {
            editor.status = "请先保存场景，再编辑源 GLB".into();
            return;
        }
        if menu_action == Some(SceneMenuAction::EditSourceGlb) {
            let Some(path) = target.source_animation_path(&session) else { return; };
            focus = source_mesh_node(&target.key);
            (Cow::Borrowed(path), None)
        } else {
            let Some((path, action)) = scene_animation_target(target, menu_action, &session) else { return; };
            (path, Some(action))
        }
    };
    if session.draft.as_ref().is_some_and(|draft| draft.source_glb_edits.version(&path).is_some()) {
        editor.status = "请先保存源 GLB 的结构改动，再打开源文件".into();
        return;
    }
    let source = match checked_clip_path(documents.asset_root(), &path) {
        Ok(path) => path,
        Err(reason) => {
            editor.status = reason;
            return;
        }
    };
    if documents.file_writes.blocks(&source) {
        editor.status = "源 GLB 正在执行文件操作".into();
        return;
    }
    if action.as_ref().is_some_and(|action| !action.is_preview())
        && let Some(reason) = documents.file_writes.write_blocker(&source)
    {
        editor.status = reason.into();
        return;
    }
    if let Err(error) = workspace::expand(&mut media, &mut workspaces, &path, &preview, &navigation)
    {
        editor.status = error;
        return;
    }
    // 在原窗口激活源模型标签并保留返回的场景。动画采样需要完整节点树，即便上次查看的是单 primitive。
    let tab = media.expanded.as_mut().expect("已激活源模型标签");
    tab.target = AssetPreviewModelTarget::Scene0;
    reveal.cancel_source();
    if let Some(action) = action {
        animation.queue_directory_animation(documents.asset_root().to_owned(), source, tab.id, action);
        editor.status = "正在打开共享源 GLB 动画".into();
    } else {
        animation.cancel_directory_pick(); // 普通建模选择取代尚未完成的旧动画打开意图。
        editor.status = if animation.close_animation_timeline_for_source(&source) {
            if let Some(node) = focus {
                reveal.open_source(documents.asset_root(), &path, tab.id, node, slots.is_some());
            }
            "已打开源 GLB 编辑".into()
        } else {
            // 未提交姿势仍需保留时间轴供用户处理，不能为了建模入口丢弃草稿。
            "已打开源 GLB，请先插入或还原临时姿势，再关闭时间轴".into()
        };
    }
    editor.selected_asset = Some(path.into_owned());
    sidebar.reveal_asset_properties();
    if let Some(layout) = layout.as_mut() {
        layout.inspector_visible = true;
    }
}

/// 建模和动作入口都冻结源文件的节点身份，不能把摆放序号或网格资源号当作节点号。
fn source_mesh_node(key: &SceneObjectKey) -> Option<SourceAnimationNode> {
    let (index, path, mesh_index) = match key {
        SceneObjectKey::Placement { mesh: Some(mesh), .. } => (mesh.node_index, &mesh.node_path, mesh.mesh_index),
        SceneObjectKey::SourceGlbData { file, .. } => {
            if file.source_joint().is_some() { return file.joint_animation_target(); }
            let mesh = file.source_mesh()?;
            (mesh.node_index, &mesh.node_path, mesh.mesh_index)
        }
        _ => return None,
    };
    Some(SourceAnimationNode { index: index?, path: path.clone(), mesh_index })
}

fn scene_animation_target<'a>(
    target: &'a SceneObjectTarget, menu_action: Option<SceneMenuAction>, session: &'a EditorAuthoringSession,
) -> Option<(Cow<'a, str>, DirectoryAnimationAction)> {
    if let SceneObjectKey::MainFileAnimation(source) = target.key {
        let draft = session.draft.as_ref()?;
        // 普通片段从源 GLB 的时间轴浏览。主场景的可写片段沿用其作者保存事务。
        return Some((Cow::Owned(draft.placements_path()), DirectoryAnimationAction::Preview(source)));
    }
    let path = target.source_animation_path(session)?;
    let node = source_mesh_node(&target.key);
    let clip = match &target.key {
        SceneObjectKey::SourceGlbAnimation { clip, .. } => Some((*clip, target.name.clone())),
        SceneObjectKey::Placement { .. } | SceneObjectKey::SourceGlbData { .. } => None,
        _ => return None,
    };
    // 双击片段或点「打开时间轴」只预览，明确的编辑菜单和节点编辑按钮才请求写入。
    let action = match (menu_action, clip) {
        (Some(SceneMenuAction::NewSourceGlbAnimation), _) => DirectoryAnimationAction::Create { node },
        (None, Some((source, name))) => DirectoryAnimationAction::OpenTimeline(source, name),
        (_, clip) => DirectoryAnimationAction::Edit { clip, node },
    };
    Some((Cow::Borrowed(path), action))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::scene_context_menu::SceneObjectRequest;

    fn scene_app(action: SceneMenuAction) -> (App, SceneObjectTarget) {
        let mut draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
        let record = crate::viewport::placement_move::interaction_tests::record();
        let target = SceneObjectTarget {
            scene_id: draft.scene_id.clone(), revision: 0,
            key: SceneObjectKey::Placement { index: 0, id: record.id.clone(), mesh: None },
            name: String::new(), hidden: false, locked: false, copyable: true,
        };
        draft.placements.placements.push(record);
        let session = EditorAuthoringSession { draft: Some(draft), ..default() };
        let mut app = App::new();
        app.insert_resource(SceneEditorState { open: true, selected_scene_id: Some(target.scene_id.clone()), ..default() })
            .insert_resource(session)
            .init_resource::<SceneContextMenuState>()
            .init_resource::<TreeReveal>()
            .init_resource::<DraftSaveTask>()
            .init_resource::<GlobalEnvironmentSaveTask>()
            .init_resource::<DocumentState>()
            .init_resource::<AssetPreviewState>()
            .init_resource::<AssetPreviewNavigation>()
            .init_resource::<AssetPreviewWorkspace>()
            .init_resource::<VegetationPresetEditorState>()
            .init_resource::<SceneEditorSidebarState>()
            .init_resource::<AnimationEditorState>()
            .add_message::<crate::ui::scene_motion::OpenSceneAnimation>()
            .add_systems(Update, open);
        app.world_mut().resource_mut::<SceneContextMenuState>().ready = Some(SceneObjectRequest {
            target: target.clone(), action, name: String::new(),
        });
        (app, target)
    }

    #[test]
    fn unnamed_mesh_opens_by_source_node_without_becoming_an_author_binding() {
        let (_, mut target) = scene_app(SceneMenuAction::EditSourceGlb);
        assert!(source_mesh_node(&target.key).is_none());
        let SceneObjectKey::Placement { mesh, id, .. } = &mut target.key else { unreachable!() };
        *mesh = Some(crate::ui::gltf_browser::EditorGltfMeshSelection {
            placement_id: id.clone(), node_path: vec!["FixtureSurface".into()], mesh_name: String::new(),
            mesh_index: Some(0), node_index: Some(5), valid: false,
            orphaned_water_binding: false, empty_source_folder: false,
        });
        let node = source_mesh_node(&target.key).unwrap();
        assert_eq!(node.index, 5);
        assert_eq!(node.mesh_index, Some(0));
        assert_eq!(node.path, ["FixtureSurface"]);
        assert!(target.allows(SceneMenuAction::EditSourceGlb));
        assert!(!target.allows(SceneMenuAction::EditSourceGlbAnimation));
        assert!(!target.allows(SceneMenuAction::NewSourceGlbAnimation));
        let SceneObjectKey::Placement { mesh: Some(mesh), .. } = &mut target.key else { unreachable!() };
        mesh.orphaned_water_binding = true;
        assert!(!target.allows(SceneMenuAction::EditSourceGlb));
    }

    #[test]
    fn source_model_open_waits_for_scene_save_and_does_not_enter_animation() {
        let (mut app, target) = scene_app(SceneMenuAction::EditSourceGlb);
        assert!(target.allows(SceneMenuAction::EditSourceGlb));
        app.world_mut().resource_mut::<SceneEditorState>().dirty = true;
        app.update();
        assert!(app.world().resource::<AssetPreviewWorkspace>().expanded.is_none());
        assert!(app.world().resource::<SceneEditorState>().status.contains("请先保存场景"));

        app.world_mut().resource_mut::<SceneEditorState>().save_requested = true;
        app.update();
        assert!(app.world().resource::<SceneEditorState>().status.contains("正在保存"));
        app.world_mut().resource_mut::<SceneEditorState>().save_requested = false;
        app.world_mut().resource_mut::<EditorAuthoringSession>().saving = true;
        app.update();
        assert!(app.world().resource::<AssetPreviewWorkspace>().expanded.is_none());
        assert!(app.world().resource::<SceneEditorState>().status.contains("正在保存"));
        app.world_mut().resource_mut::<EditorAuthoringSession>().saving = false;

        let pool = bevy::tasks::TaskPoolBuilder::new().num_threads(1).build();
        app.world_mut().resource_mut::<DraftSaveTask>().task = Some(pool.spawn(std::future::pending()));
        app.update();
        assert!(app.world().resource::<AssetPreviewWorkspace>().expanded.is_none());
        assert!(app.world().resource::<SceneEditorState>().status.contains("正在保存"));
        app.world_mut().resource_mut::<DraftSaveTask>().task = None;
        app.world_mut().resource_mut::<GlobalEnvironmentSaveTask>().task = Some(pool.spawn(std::future::pending()));
        app.update();
        assert!(app.world().resource::<AssetPreviewWorkspace>().expanded.is_none());
        assert!(app.world().resource::<SceneEditorState>().status.contains("正在保存"));
        app.world_mut().resource_mut::<GlobalEnvironmentSaveTask>().task = None;
        app.world_mut().resource_mut::<SceneEditorState>().dirty = false;
        for operation in ["source", "vegetation", "cross"] {
            {
                let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
                session.source_glb_busy = operation == "source";
                session.model_vegetation_busy = operation == "vegetation";
                session.vegetation_cross_busy = operation == "cross";
            }
            app.update();
            assert!(app.world().resource::<AssetPreviewWorkspace>().expanded.is_none());
            assert!(app.world().resource::<SceneEditorState>().status.contains("场景操作正在完成"));
        }
        app.world_mut().resource_mut::<EditorAuthoringSession>().vegetation_cross_busy = false;
        // 其他作者操作也可能尚未标脏；与场景切换共用完整的未完成事务门。
        app.init_resource::<crate::authoring::SurfaceBrushStroke>();
        app.world_mut().resource_mut::<crate::authoring::SurfaceBrushStroke>().active = true;
        app.update();
        assert!(app.world().resource::<AssetPreviewWorkspace>().expanded.is_none());
        assert!(app.world().resource::<SceneEditorState>().status.contains("场景操作正在完成"));
        app.world_mut().resource_mut::<crate::authoring::SurfaceBrushStroke>().active = false;
        let root = app.world().resource::<DocumentState>().asset_root().to_owned();
        app.world_mut().resource_mut::<AnimationEditorState>().queue_directory_animation(
            root.clone(), root.join("gltf/test.glb"), 99, DirectoryAnimationAction::Create { node: None });
        app.update();
        assert_eq!(app.world().resource::<AssetPreviewWorkspace>().expanded.as_ref().map(|tab| tab.path.as_str()), Some("gltf/test.glb"));
        let animation = app.world().resource::<AnimationEditorState>();
        assert!(animation.directory_pick.is_none());
        assert!(!animation.visible);
    }

    #[test]
    fn source_model_open_closes_only_the_target_timeline_and_preserves_its_draft() {
        use feathrise_editor_animation_model::{data::tests::test_document, resources::Session};
        use std::sync::Arc;

        for target_is_current in [false, true] {
            let (mut app, _) = scene_app(SceneMenuAction::EditSourceGlb);
            let root = app.world().resource::<DocumentState>().asset_root().to_owned();
            let source = root.join("gltf/test.glb");
            let other = root.join("gltf/other.glb");
            let document = {
                let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
                let mut target = Session::new(test_document());
                target.timeline_open = true;
                target.saved_cursor = None;
                let document = target.document.clone();
                let mut unrelated = Session::new(test_document());
                unrelated.timeline_open = true;
                animation.sessions.insert(source.clone(), target);
                animation.sessions.insert(other.clone(), unrelated);
                animation.active = Some(if target_is_current { source.clone() } else { other.clone() });
                animation.visible = true;
                assert!(animation.select_current_clip() && animation.enter_animation_edit());
                document
            };

            app.update();
            let animation = app.world().resource::<AnimationEditorState>();
            let target = &animation.sessions[&source];
            assert!(!target.timeline_open && target.dirty());
            assert!(Arc::ptr_eq(&document, &target.document));
            assert!(animation.sessions[&other].timeline_open);
            assert_eq!(animation.editing_animation(), !target_is_current);
            assert_eq!(app.world().resource::<AssetPreviewWorkspace>().expanded.as_ref().map(|tab| tab.path.as_str()),
                Some("gltf/test.glb"));
        }
    }

    #[test]
    fn source_model_open_keeps_the_timeline_for_an_uncommitted_pose() {
        use feathrise_editor_animation_model::{data::tests::test_document, resources::Session, types::PoseProperty};

        let (mut app, _) = scene_app(SceneMenuAction::EditSourceGlb);
        let root = app.world().resource::<DocumentState>().asset_root().to_owned();
        let source = root.join("gltf/test.glb");
        let pose = {
            let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
            let mut target = Session::new(test_document());
            target.timeline_open = true;
            assert!(target.set_pose(0, Transform::from_xyz(2.0, 0.0, 0.0), PoseProperty::Translation));
            let pose = target.pose.clone();
            animation.sessions.insert(source.clone(), target);
            pose
        };

        app.update();
        let animation = app.world().resource::<AnimationEditorState>();
        let target = &animation.sessions[&source];
        assert!(target.timeline_open && target.pose == pose);
        assert!(app.world().resource::<SceneEditorState>().status.contains("临时姿势"));
        assert_eq!(app.world().resource::<AssetPreviewWorkspace>().expanded.as_ref().map(|tab| tab.path.as_str()),
            Some("gltf/test.glb"));
    }

    #[test]
    fn animation_entry_still_queues_animation_and_main_scene_keeps_its_transaction() {
        let (mut app, mut target) = scene_app(SceneMenuAction::EditSourceGlbAnimation);
        app.update();
        assert!(matches!(app.world().resource::<AnimationEditorState>().directory_pick.as_ref().map(|pick| &pick.action),
            Some(DirectoryAnimationAction::Edit { .. })));

        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        draft.placement_glb_hash = Some("fixture".into());
        let path = draft.placements_path();
        draft.placements.placements[0].asset_path = path;
        assert!(target.source_animation_path(&session).is_none());
        target.key = SceneObjectKey::MainSceneGlb;
        assert!(!target.allows(SceneMenuAction::EditSourceGlb));
    }

    #[test]
    fn standalone_glb_creation_does_not_depend_on_scene_dirty_state() {
        use crate::ui::asset_preview::gltf_tree::TreeItemBinding;
        use feathrise_editor_animation_model::media::AssetPreviewModelSession;

        let (mut app, _) = scene_app(SceneMenuAction::EditSourceGlb);
        app.update();
        let root = app.world().resource::<DocumentState>().asset_root().to_owned();
        let tab = app.world().resource::<AssetPreviewWorkspace>().expanded.as_ref().unwrap().id;
        {
            let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
            preview.selected_tab = Some(tab);
            preview.selected_path = Some("gltf/test.glb".into());
            preview.model = Some(AssetPreviewModelSession::new(7, default()));
        }
        {
            let mut menu = app.world_mut().resource_mut::<SceneContextMenuState>();
            menu.ready = None;
            menu.asset_ready = Some((TreeItemBinding {
                asset_root: root, path: "gltf/test.glb".into(), tab, revision: 1, generation: 7,
            }, SceneMenuAction::NewSourceGlbAnimation));
        }
        app.world_mut().resource_mut::<SceneEditorState>().dirty = true;
        app.world_mut().resource_mut::<EditorAuthoringSession>().saving = true;
        app.update();
        assert!(matches!(app.world().resource::<AnimationEditorState>().directory_pick.as_ref().map(|pick| &pick.action),
            Some(DirectoryAnimationAction::Create { node: None })));
    }
}
