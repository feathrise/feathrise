//! 从文件窗口的真实消息进入确认层，核对空闲帧、失败重试和取消中的作者状态。

use super::*;
use crate::ui::{
    asset_preview::{AnimationEditorState, DocumentState},
    file_manager::{ExtraAction, ExtraRequest, FileManagerContextRequest},
};
use bevy::{ecs::system::RunSystemOnce, tasks::{IoTaskPool, TaskPool}};
use std::{path::PathBuf, time::{Duration, Instant}};

fn file_prompt(from_tree: bool) -> (World, PathBuf, PathBuf) {
    // 只建立内存作者文档。放弃测试特意让其磁盘来源缺失，真实启动任务应把失败带回原确认层。
    let root = std::env::temp_dir().join(format!("feathrise-handoff-missing-{}", std::process::id()));
    let (mut world, path, other) = model_drafts::tests::world_with_model_drafts(root.clone());
    world.insert_resource(SceneEditorState { open: true, ..default() });
    world.init_resource::<Handoffs>();
    world.init_resource::<Messages<ExtraRequest>>();
    if from_tree {
        use crate::ui::{asset_preview::gltf_tree::TreeItemBinding, scene_context_menu::{SceneContextMenuState, SceneMenuAction}};
        let binding = TreeItemBinding {
            path: "Model.glb".into(), asset_root: root, tab: 9, revision: 11, generation: 3,
        };
        world.init_resource::<SceneContextMenuState>();
        world.resource_mut::<SceneContextMenuState>().asset_ready = Some((binding, SceneMenuAction::EditInBlender));
    } else {
        world.write_message(ExtraRequest { action: ExtraAction::Blender, target: FileManagerContextRequest {
            position: Vec2::ZERO, directory: root.clone(), open_directory: root,
            sources: vec![path.clone()].into(), is_directory: Some(false),
        } });
    }
    world.run_system_once(systems::collect_file_requests).unwrap();
    advance(&mut world);
    advance(&mut world);
    assert_eq!(world.resource::<SceneEditorState>().blender_prompt.as_ref().unwrap().label, "Model.glb");
    (world, path, other)
}

fn choose(world: &mut World, choice: BlenderChoice) {
    world.resource_mut::<SceneEditorState>().blender_prompt.as_mut().unwrap().choice = Some(choice);
    advance(world);
}

#[test]
fn standalone_glb_tree_uses_the_same_draft_prompt_as_file_manager() {
    let (mut world, path, _) = file_prompt(true);
    choose(&mut world, BlenderChoice::Cancel);
    assert!(world.resource::<Handoffs>().active.is_none());
    assert!(model_drafts::inspect(&world, &path).unwrap().is_some());
}

#[test]
fn file_prompt_retries_save_and_cancels_before_new_io() {
    let (mut world, path, other) = file_prompt(false);
    world.clear_trackers();
    advance(&mut world);
    assert!(!world.is_resource_changed::<SceneEditorState>(), "等待选择不能标脏整个编辑器");

    let pose = model_drafts::inspect(&world, &path).unwrap();
    choose(&mut world, BlenderChoice::Save);
    let prompt = world.resource::<SceneEditorState>().blender_prompt.as_ref().unwrap();
    assert!(!prompt.waiting && prompt.detail.contains("未插键姿势"));
    assert!(model_drafts::inspect(&world, &path).unwrap() == pose);

    {
        let mut state = world.resource_mut::<AnimationEditorState>();
        let session = state.sessions.get_mut(&path).unwrap();
        session.pose = None;
        session.saved_cursor = None;
    }
    let version = model_drafts::inspect(&world, &path).unwrap();
    choose(&mut world, BlenderChoice::Save); // 重试先冻结当前草稿，再沿真实作者保存入口排队。
    advance(&mut world);
    assert!(matches!(world.resource::<Handoffs>().active.as_ref().map(|p| &p.stage), Some(Stage::Model { .. })));
    let status = world.resource::<SceneEditorState>().status.clone();
    choose(&mut world, BlenderChoice::Cancel);
    let editor = world.resource::<SceneEditorState>();
    assert!(editor.blender_prompt.is_none() && world.resource::<Handoffs>().active.is_none());
    assert_eq!(editor.status, status, "正常取消不能发布保存故障");
    assert!(world.resource::<AnimationEditorState>().work.is_none());
    assert!(model_drafts::inspect(&world, &path).unwrap() == version);
    assert!(model_drafts::inspect(&world, &other).unwrap().is_some());
}

#[test]
fn failed_blender_start_keeps_model_and_releases_its_lease() {
    let (mut world, path, _) = file_prompt(false);
    assert!(!path.exists());
    IoTaskPool::get_or_init(TaskPool::new);
    world.insert_resource(feathrise_editor_blender::BLENDER_IO);
    world.init_resource::<systems::BlenderMeshSession>();
    world.init_resource::<feathrise_editor_core::EditorSettings>();
    let before = model_drafts::inspect(&world, &path).unwrap();
    choose(&mut world, BlenderChoice::Discard);
    assert!(world.resource::<DocumentState>().file_writes.blocks_blender(&path));
    let deadline = Instant::now() + Duration::from_secs(10);
    while world.resource::<SceneEditorState>().blender_prompt.as_ref().unwrap().waiting
        || world.resource::<systems::BlenderMeshSession>().has_open_session() {
        world.run_system_once(systems::update).unwrap();
        advance(&mut world);
        assert!(Instant::now() < deadline, "缺少 Blender 启动失败回执");
        std::thread::yield_now();
    }
    assert!(model_drafts::inspect(&world, &path).unwrap() == before);
    assert!(!world.resource::<DocumentState>().file_writes.blocks_blender(&path));
    let prompt = world.resource::<SceneEditorState>().blender_prompt.as_ref().unwrap();
    assert_eq!(prompt.label, "Model.glb");
    assert!(!prompt.detail.is_empty());
    choose(&mut world, BlenderChoice::Cancel);
    assert!(world.resource::<SceneEditorState>().blender_prompt.is_none());
}
