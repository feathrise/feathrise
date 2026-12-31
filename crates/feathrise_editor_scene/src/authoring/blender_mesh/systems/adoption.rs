//! 采用 Blender 的最后完整文件。摆放走原作者事务，原地文件走定向场景加载和普通资产热加载。

use super::{LaunchTarget, TargetKind, targets::same_source};
use crate::{
    authoring::{
        EditorAuthoringSession,
        blender_mesh::scene_drafts, load::MainSceneGlb, mesh_edit::{EditWorld, MeshEditState},
        placement_batch::PlacementBatchState,
    },
    resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState},
    ui::{file_manager::{FileWriteReservations, receipt_relative_path}, gltf_browser::EditorGltfBrowserState, scene_objects::SceneObjectState},
    viewport::placement_move::PlacementMoveState,
};
use bevy::{
    asset::{LoadState, RecursiveDependencyLoadState},
    ecs::{message::MessageCursor, system::{SystemParam, SystemState}},
    gltf::Gltf, prelude::*, world_serialization::WorldAsset,
};
use feathrise_scene_content::ScenePlacementRecord;

pub(super) fn mesh_loaded(world: &World, handle: &Handle<WorldAsset>) -> Result<bool, String> {
    load_state(world.resource::<AssetServer>(), handle.id())
}

pub(super) fn load_state<A: Asset>(server: &AssetServer, id: AssetId<A>) -> Result<bool, String> {
    match server.get_load_states(id) {
        Some((LoadState::Failed(error), _, _)) | Some((_, _, RecursiveDependencyLoadState::Failed(error))) => Err(error.to_string()),
        Some((LoadState::Loaded, _, RecursiveDependencyLoadState::Loaded)) => Ok(true),
        _ => Ok(false),
    }
}

/// 确认创建副本前与实际换源时共用同一作者门，避免已知无法回填时仍发布文件。
pub(super) fn placement_author<'w, 's>(
    world: &'w mut World, state: &'s mut SystemState<Author<'static, 'static>>, target: &LaunchTarget, closing: bool,
) -> Result<Option<Author<'w, 's>>, String> {
    let TargetKind::Placement(placement) = &target.kind else { return Err("摆放回填来源无效".into()); };
    let (draft, _) = placement.scene.current(world)?;
    if draft.placement_glb_hash.is_some()
        && world.get_resource::<FileWriteReservations>().is_some_and(|writes|
            writes.blocks_blender(&target.root.join(draft.placements_path())))
    {
        return Err("原场景的主 GLB 正在 Blender 中编辑，无法同时修改其摆放".into());
    }
    let author = state.get_mut(world).map_err(|error| error.to_string())?;
    Ok((!author.busy(closing)).then_some(author))
}

pub(super) fn adopt_mesh(
    world: &mut World, state: &mut SystemState<Author<'static, 'static>>, target: &mut LaunchTarget, path: &str, closing: bool,
) -> Result<bool, String> {
    let Some(mut author) = placement_author(world, state, target, closing)? else { return Ok(false); };
    let TargetKind::Placement(placement) = &mut target.kind else { return Err("摆放回填来源无效".into()); };
    let index = author.browser.placement_record_index(&placement.action.placement_id, author.session.placement_structure_revision)
        .ok_or("找不到原场景对象")?;
    let before = author.session.draft.as_ref().and_then(|draft| draft.placements.placements.get(index))
        .filter(|record| record.id == placement.action.placement_id && same_source(&placement.basis, record))
        .ok_or("原对象的模型已在 Feathrise 中更改")?;
    if before.asset_path == path { return Ok(true); }
    let before = before.clone();
    // 单件交接只换外链路径。完整场景目标上的动画控制器、碰撞和实例位姿属于最新摆放。
    let after = ScenePlacementRecord { asset_path: path.to_owned(), ..before.clone() };
    author.world.commit_record(index, &before, &after, &mut author.session, &mut author.editor)?;
    placement.basis = after;
    state.apply(world);
    Ok(true)
}

#[derive(SystemParam)]
pub(in crate::authoring::blender_mesh) struct Author<'w, 's> {
    session: ResMut<'w, EditorAuthoringSession>,
    editor: ResMut<'w, SceneEditorState>,
    browser: Res<'w, EditorGltfBrowserState>,
    mesh_edit: Res<'w, MeshEditState>,
    batch: Res<'w, PlacementBatchState>,
    objects: Option<Res<'w, SceneObjectState>>,
    moving: Res<'w, PlacementMoveState>,
    numeric_mouse: Res<'w, SceneEditorNumericScrubMouseGuard>,
    pointer: crate::ui::input_ownership::PointerCapture<'w, 's>,
    numeric_input: Option<Res<'w, feathrise_editor_ui::ActiveNumericInput>>,
    world: EditWorld<'w, 's>,
}

impl Author<'_, '_> {
    fn busy(&self, closing: bool) -> bool {
        // 关闭层占用公共鼠标门。只等待实际手势，避免已完成的出件与工程关闭互等。
        let input_busy = if closing {
            self.pointer.active() || self.mesh_edit.changing_document()
                || self.numeric_input.as_ref().is_some_and(|input| input.entity.is_some())
        } else {
            self.mesh_edit.active() || self.numeric_mouse.blocked()
        };
        self.editor.scene_transition_in_progress || self.editor.pending_scene_transition.is_some() || self.editor.save_requested
            || self.session.saving || self.session.vegetation_cross_busy
            || self.objects.as_ref().is_some_and(|objects| objects.busy()) || self.batch.busy() || self.moving.exit_pending() || input_busy
    }
}

pub(super) fn adopt_direct(
    world: &mut World, target: &LaunchTarget, file: &mut Option<MainSceneGlb>, history: &mut scene_drafts::HistoryPreparation,
) -> Option<Result<Option<Reload>, String>> {
    if let Err(error) = target.check_project(world) { return Some(Err(error)); }
    let Some(main) = &target.main else { return Some(Err("主场景来源无效".into())); };
    // 主场景采用会发出同一路径的 reload。提前订阅已打开的模型，完成后再归还写入权。
    let reload = world.resource::<AssetServer>().get_handle::<Gltf>(std::path::PathBuf::from(&main.relative))
        .map(|handle| Reload::observe(world, handle));
    scene_drafts::poll_main_file(world, &main.scene.id, &main.relative, file, history, |world| target.current(world))
        .map(|result| result.map(|()| reload))
}

pub(super) struct Reload {
    handle: Handle<Gltf>,
    events: MessageCursor<AssetEvent<Gltf>>,
    changed: bool,
}

impl Reload {
    fn observe(world: &World, handle: Handle<Gltf>) -> Self {
        Self { handle, events: world.resource::<Messages<AssetEvent<Gltf>>>().get_cursor_current(), changed: false }
    }

    pub(super) fn start(world: &World, target: &LaunchTarget) -> Result<Option<Self>, String> {
        target.current(world)?;
        // 文件窗口和工程根可能使用不同的 Windows 路径前缀，沿用文件回执的同源比较。
        let Some(relative) = receipt_relative_path(target.root(), target.path()) else { return Ok(None); };
        let server = world.resource::<AssetServer>();
        // 原文件路径可能含有井号，PathBuf 不会把它当成 glTF 子资产标签。
        let relative = std::path::PathBuf::from(relative);
        let existing = server.get_handle::<Gltf>(relative.clone());
        let handle = if let Some(handle) = existing {
            server.reload(relative);
            handle
        } else {
            server.load(relative)
        };
        Ok(Some(Self::observe(world, handle)))
    }

    pub(super) fn poll(&mut self, world: &World) -> Result<bool, String> {
        let events = world.resource::<Messages<AssetEvent<Gltf>>>();
        self.changed |= self.events.read(events).any(|event| match event {
            AssetEvent::Added { id } | AssetEvent::Modified { id } | AssetEvent::LoadedWithDependencies { id } => *id == self.handle.id(),
            _ => false,
        });
        load_state(world.resource::<AssetServer>(), self.handle.id()).map(|loaded| self.changed && loaded)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use bevy::asset::AssetPlugin;
    use std::path::Path;

    #[test]
    fn file_window_refresh_accepts_the_windows_asset_root_with_a_long_path_prefix() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Gltf>()
            .insert_resource(SceneEditorState { open: true, ..default() });
        let target = LaunchTarget {
            project: None,
            root: r"\\?\C:\fixture\Assets".into(),
            path: r"C:\fixture\assets\Models\Tree #1.glb".into(),
            version: default(),
            kind: TargetKind::File,
            main: None,
        };

        let reload = Reload::start(app.world(), &target).unwrap().unwrap();
        let path = reload.handle.path().unwrap();
        assert_eq!(path.path(), Path::new("Models/Tree #1.glb"));
        assert!(path.label().is_none());
    }
}
