//! 先保留当前作者选择，待同一模型的相机、显示实体和文档就绪后再启动网格编辑。

use crate::ui::scene_context_menu::SceneObjectAccess;
use super::*;
use crate::ui::scene_context_menu::{SceneObjectKey, SceneObjectTarget};
use feathrise_scene_content::{SceneBoundaryPath, ScenePlacementAssetTarget, ScenePlacementRecord};

pub(super) struct Selection<'a> {
    pub frame: &'a SessionFrame,
    pub selected: Option<(usize, &'a ScenePlacementRecord)>,
    pub wall: Option<(usize, &'a SceneBoundaryPath)>,
    pub available: bool,
    pub mode: ViewportMode,
    pub writes: Option<&'a FileWriteReservations>,
    pub main_scene_locked: bool,
}

pub(super) struct SceneChoice {
    key: SceneObjectKey,
    publication: Option<crate::ui::scene_source_glb::SourcePublication>,
    source_tool: Option<SceneObjectTarget>,
}

/// 只有进入和等待期间读取树选区。早于相机和视口的选择只能等待，不能据此直接认领显示实体。
pub(super) fn scene_choice(context: &MoveInputContext, editor: &SceneEditorState,
    session: &EditorAuthoringSession, scene: &SourceNodeLookup, selected: Option<&crate::SelectedPlacementViewportState>)
    -> Option<Result<SceneChoice, String>>
{
    let browser = &context.browser;
    let draft = session.draft.as_ref()?;
    if editor.selected_scene_id.as_ref() != Some(&draft.scene_id) { return None; }
    let key = if let Some((index, path)) = crate::authoring::boundary::confirmed_path(editor, session, &context.candidates) {
        if !path.visible || path.surface.is_none() && path.points.len() < 2 { return None; }
        SceneObjectKey::Boundary { index, id: path.id.clone() }
    } else if let Some(target) = crate::ui::scene_source_glb::selected_source_object(browser, editor, session) {
        let mesh = browser.transform_source_node()?;
        if mesh.is_source_folder() { return None; }
        let node = mesh.node_index?;
        let path = target.source_animation_path(session)?;
        if target.hidden || target.locked { return Some(Err("选中网格已隐藏或锁定".into())); }
        let publication = crate::ui::scene_source_glb::source_publication(&target, browser, session);
        let index = browser.file_index(path);
        if let Some(Err(error)) = index { return Some(Err(error.into())); }
        if let Some(error) = scene.read_failure(&target, publication) { return Some(Err(error.into())); }
        if draft.source_glb_edits.version(path).is_some_and(|version| version.geometry_waits_for_save(node)) {
            return Some(Err("请先保存已修改的几何，再进入网格编辑".into()));
        }
        // 蒙皮和形态网格复用源文档工作台，等待期间也必须按发起操作的实例和节点重新核对。
        let dynamic = index.and_then(Result::ok).is_some_and(|data| data.needs_source_model(node));
        if !dynamic && let Some(error) = selected.and_then(|selected|
            selected.mesh_entry_error(&draft.scene_id, &mesh.placement_id, Some(mesh))) {
            return Some(Err(error.into()));
        }
        return Some(Ok(SceneChoice { key: target.key.clone(), publication, source_tool: dynamic.then_some(target) }));
    } else {
        let (index, record) = crate::viewport::placement_move::selected_placement(
            editor, session, browser, &context.candidates)?;
        if !(is_builtin_mesh(&record.asset_target)
            || record.asset_path == draft.placements_path() && matches!(record.asset_target,
                ScenePlacementAssetTarget::Primitive { .. } | ScenePlacementAssetTarget::Mesh { .. })) { return None; }
        if let Some(error) = selected.and_then(|selected| selected.mesh_entry_error(&draft.scene_id, &record.id, None)) {
            return Some(Err(error.into()));
        }
        SceneObjectKey::Placement { index, id: record.id.clone(), mesh: None }
    };
    Some(Ok(SceneChoice { key, publication: None, source_tool: None }))
}

impl SessionFrame {
    fn freeze_entry(&self, session: &EditorAuthoringSession) -> Option<EntrySource> {
        if let Some(file) = &self.file { return Some(EntrySource::File(file.clone())); }
        if let Some(entry) = self.native.as_ref().and_then(session::NativeFrame::scene_entry) {
            return Some(EntrySource::Scene(entry));
        }
        let draft = session.draft.as_ref()?;
        let choice = self.scene_choice.as_ref()?;
        Some(EntrySource::Choice {
            scene: draft.scene_id.clone(), revision: session.revision, structure: session.placement_structure_revision,
            key: choice.key.clone(), root: self.builtin.map(|instance| instance.root),
            publication: choice.publication, edits: draft.source_glb_edits.clone(),
        })
    }

    fn matches_entry(&self, entry: &mut EntrySource, editor: &SceneEditorState, session: &EditorAuthoringSession) -> bool {
        let key = self.scene_choice.as_ref().map(|choice| &choice.key);
        match entry {
            EntrySource::File(last) => self.file.as_ref().is_some_and(|now| last.keep_current(now)),
            EntrySource::Choice { scene, revision, structure, key: expected, root, publication, edits } => {
                // 相机和模型可以按任意顺序就绪，已经见过的实例不能在等待中换成另一个。
                if let Some(instance) = self.builtin && *root.get_or_insert(instance.root) != instance.root {
                    return false;
                }
                // 目录可能晚于树选区就绪。一旦认领真实来源版本，后续热更新不能替原请求进入。
                let next = self.scene_choice.as_ref().and_then(|choice| choice.publication);
                if publication.is_none() { *publication = next; }
                *publication == next && key == Some(&*expected) && *revision == session.revision && *structure == session.placement_structure_revision
                    && session.draft.as_ref().is_some_and(|draft| &draft.scene_id == scene
                        && draft.source_glb_edits.verify_current(edits).is_ok())
                    && self.native.as_ref().is_none_or(|frame| matches!(&frame.origin,
                        NativeOrigin::Scene { object, .. } if &object.key == expected))
            }
            EntrySource::Scene(entry) => key == Some(&entry.object.key) && entry.object.current(editor, session)
                && session.draft.as_ref().is_some_and(|draft| draft.source_glb_edits.verify_current(&entry.edits).is_ok())
                && self.native.as_ref().is_none_or(|frame| frame.matches_scene_entry_source(entry)),
        }
    }
}

impl MeshEditState {
    pub(super) fn open_entry(&mut self, input: Selection, owner: &mut NativeContext,
        session: &EditorAuthoringSession, editor: &mut SceneEditorState, world: &mut EditWorld) {
        let frame = input.frame;
        let mut pending = self.pending_entry.take();
        if let Some(error) = &frame.entry_error {
            editor.status = format!("无法进入网格编辑：{error}");
            return;
        }
        if let Some((entry, mode)) = &mut pending
            && (*mode != input.mode || !frame.matches_entry(entry, editor, session)) {
            editor.status = "目标已变化，已取消进入网格编辑".into();
            return;
        }
        let native = frame.native.as_ref();
        let dynamic = frame.scene_choice.as_ref().and_then(|choice| choice.source_tool.as_ref());
        let needs_native = frame.asset_host || dynamic.is_none()
            && (input.selected.is_none() && input.wall.is_none() || matches!(pending, Some((EntrySource::Scene(_), _))));
        if needs_native && let Some(Projection::Failed(reason)) = native.map(|frame| &frame.projection) {
            editor.status = format!("无法进入网格编辑：{reason}");
            return;
        }
        if !input.available || input.selected.is_some() && frame.builtin.is_none()
            || needs_native && native.is_none_or(|frame| !frame.ready() || pending.is_some() && frame.busy) {
            // 等待时发现真实根或恢复静置姿态后，立即锁定本次实例。暂缺画面时不可退回宽松身份。
            if pending.is_none() || native.is_some() {
                pending = frame.freeze_entry(session).map(|entry| (entry, input.mode));
            }
            self.pending_entry = pending;
            editor.status = if self.entering() { WAIT_ENTRY } else { "请先选择支持点边面编辑的对象" }.into();
            return;
        }
        let target = if needs_native {
            let frame = native.expect("进入请求已核对目标和画面");
            if let Some(reason) = native_write_blocker(input.writes, &frame.origin) {
                editor.status = reason.into();
                return;
            }
            if frame.busy || matches!(&frame.origin, NativeOrigin::Asset { document, .. } if document.read_only) {
                editor.status = "GLB 正在处理其他操作或为只读状态，暂不能编辑网格".into();
                return;
            }
            if input.frame.asset_host && let Some(animation) = owner.animation.as_deref_mut() {
                animation.stop_rig_preview();
                animation.playing = false;
            }
            frame.target(None)
        } else if let Some(target) = dynamic {
            if target.hidden || target.locked || !target.current(editor, session) {
                editor.status = "GLB 目标已变化、隐藏或锁定".into();
            } else if let Some(messages) = owner.source_mesh.as_mut() {
                messages.write(crate::ui::asset_preview::animation::OpenSourceMesh(target.clone()));
            }
            return;
        } else {
            let (index, record, binding) = if let Some((index, path)) = input.wall {
                let record = crate::authoring::boundary::mesh_record(path, path.surface.clone());
                (index, record, SceneBinding::Boundary(Arc::new(path.clone())))
            } else {
                let (index, record) = input.selected.expect("已核对场景选择");
                if input.main_scene_locked {
                    editor.status = BLENDER_FILE_BLOCKER.into();
                    return;
                }
                if record.terrain_patch.is_some() || record.building_preset_id.is_some() {
                    editor.status = "该对象使用独立的作者工具".into();
                    return;
                }
                (index, record.clone(), SceneBinding::Builtin(frame.builtin))
            };
            scene_target(session, index, record, binding)
        };
        self.begin(target, owner, session, editor, world);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{authoring::mesh_edit::tests as mesh, viewport::placement_move::interaction_tests as fixture};

    #[test]
    fn builtin_entry_waits_for_the_camera_and_rechecks_the_author_revision() {
        for change in [false, true] {
            let (mut app, _, node) = mesh::app();
            let camera = app.world().resource::<SceneEditorViewportState>().camera;
            app.world_mut().resource_mut::<SceneEditorViewportState>().camera = Entity::PLACEHOLDER;
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Tab);
            fixture::step(&mut app, node, Vec2::ZERO);
            assert!(app.world().resource::<MeshEditState>().entering());
            if change { app.world_mut().resource_mut::<EditorAuthoringSession>().revision += 1; }
            app.world_mut().resource_mut::<SceneEditorViewportState>().camera = camera;
            mesh::step_until_ready(&mut app, node, Vec2::ZERO);
            let state = app.world().resource::<MeshEditState>();
            assert!(!state.entering());
            assert_eq!(state.active(), !change);
            assert_eq!(state.input_ready(), !change);
        }
    }

    #[test]
    fn builtin_entry_waits_for_the_real_instance_and_escape_cancels_it() {
        for cancel in [false, true] {
            let (mut app, root, node) = mesh::app();
            let instance = app.world_mut().entity_mut(root).take::<feathrise_scene::ScenePlacementInstance>().unwrap();
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Tab);
            fixture::step(&mut app, node, Vec2::ZERO);
            let state = app.world().resource::<MeshEditState>();
            assert!(state.entering() && !state.active() && state.jobs.waiting().is_none());
            if cancel {
                app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
                fixture::step(&mut app, node, Vec2::ZERO);
                assert!(!app.world().resource::<MeshEditState>().entering());
            }
            app.world_mut().entity_mut(root).insert(instance);
            mesh::step_until_ready(&mut app, node, Vec2::ZERO);
            let state = app.world().resource::<MeshEditState>();
            assert!(!state.entering());
            assert_eq!(state.placement_surface_root(), (!cancel).then_some(root));
            assert_eq!(state.active(), !cancel);
        }
    }

    #[test]
    fn a_pending_scene_choice_adopts_only_the_first_ready_source_revision() {
        use crate::ui::scene_source_glb::SourcePublication;
        let (app, _, _) = mesh::app();
        let editor = app.world().resource::<SceneEditorState>();
        let session = app.world().resource::<EditorAuthoringSession>();
        let mut frame = SessionFrame {
            scene_choice: Some(SceneChoice {
                key: SceneObjectKey::Placement { index: 0, id: mesh::current(&app).id.clone(), mesh: None },
                publication: None, source_tool: None,
            }),
            ..default()
        };
        let mut entry = frame.freeze_entry(session).unwrap();
        assert!(frame.matches_entry(&mut entry, editor, session));
        frame.scene_choice.as_mut().unwrap().publication = Some(SourcePublication::Scene(Default::default(), 1));
        assert!(frame.matches_entry(&mut entry, editor, session));
        assert!(frame.matches_entry(&mut entry, editor, session));
        frame.scene_choice.as_mut().unwrap().publication = Some(SourcePublication::Scene(Default::default(), 2));
        assert!(!frame.matches_entry(&mut entry, editor, session));
    }
}
