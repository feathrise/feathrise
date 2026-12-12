//! 外部 GLB 源节点使用场景原手柄。预览只持有当前实体，松手提交源局部姿势。

use super::{
    input::{MoveInputContext, pick_placement_handle},
    math::{MoveCamera, handle_point, handle_translation_mode},
    resources::PlacementMoveState,
    types::{MoveAxis, MoveHandle},
};
use crate::{
    SelectedPlacementViewportState,
    authoring::EditorAuthoringSession,
    resources::{SceneEditorState, SceneEditorViewportState},
    ui::{
        asset_preview::{AnimationEditorState, AssetPreviewState, DocumentState,
            gltf_tree::{FocusTarget, TreeItemBinding, TreeView}, morph_author, structure_edits},
        gltf_browser::EditorGltfBrowserState,
        sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
        scene_context_menu::{SceneObjectKey, SceneObjectTarget},
        scene_source_glb::{SourceGlbRequest, SourceNodeInspector},
    },
    viewport::modes::ViewportMode,
};
use crate::ui::asset_preview::surface_projection::NodeSurfaceGroup;
use crate::viewport::placement_selection::primitive_source_node;
use bevy::{asset::AssetEvent, ecs::{change_detection::DetectChanges, message::Messages, system::SystemParam},
    prelude::*, world_serialization::WorldAsset};
use feathrise_editor_animation_model::{data::{AnimationDocument, GlbStructure}, gizmo::{rotation_delta, snapped_rotation_delta},
    media::AssetPreviewContent, types::EmbeddedNodeIndex};
use feathrise_scene_core::mesh_asset_versions::WorldAssetVersions;
use feathrise_editor_core::EditorSnapSettings;
use std::sync::Arc;

pub(super) struct SourceNodeDisplay {
    source: NodeSource,
    identity: NodeIdentity,
    pub(super) origin: Vec3,
    pub(super) basis: Mat3,
}

impl SourceNodeDisplay {
    pub(super) fn current(&self, browser: &EditorGltfBrowserState, revision: u64) -> bool {
        let NodeSource::Scene { target, .. } = &self.source else { return false; };
        target.revision == revision && browser.selection.as_ref().is_some_and(|selection| {
            matches!(&target.key, SceneObjectKey::Placement { id, .. } if &selection.placement_id == id)
                && selection.node_index == Some(self.identity.index)
        })
    }

    pub(super) fn current_asset(&self, tree: &TreeView, animation: &AnimationEditorState,
        preview: &AssetPreviewState, editor: &SceneEditorState) -> bool {
        let NodeSource::Asset { binding, document, root } = &self.source else { return false; };
        tree.menu_active(editor) && tree.file_binding_matches(binding)
            && tree.state().and_then(|state| state.focus_target(&binding.asset_root, &binding.path, binding.generation, binding.tab))
                == Some(FocusTarget::Node(self.identity.index))
            && animation.document_snapshot().is_some_and(|current| Arc::ptr_eq(&current, document))
            && preview.modeling_base_document(document).is_some_and(|displayed| displayed.root == *root)
    }
}

#[derive(Clone)]
enum NodeSource {
    Scene { target: SceneObjectTarget, hash: String },
    Asset { binding: TreeItemBinding, document: Arc<AnimationDocument>, root: Entity },
}

impl NodeSource {
    fn file_path(&self, session: Option<&EditorAuthoringSession>) -> Option<std::path::PathBuf> {
        match self {
            Self::Scene { target, .. } => {
                let draft = session?.draft.as_ref()?;
                let source = crate::ui::scene_source_glb::resolve_source_target(target, draft, false).ok()?;
                Some(feathrise_editor_core::workspace_asset_root().join(source.path))
            }
            Self::Asset { binding, .. } => Some(binding.asset_root.join(&binding.path)),
        }
    }

    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Scene { target, hash }, Self::Scene { target: next, hash: next_hash }) => target == next && hash == next_hash,
            (Self::Asset { binding, document, root }, Self::Asset { binding: next, document: next_document, root: next_root }) =>
                binding == next && Arc::ptr_eq(document, next_document) && root == next_root,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct NodeIdentity {
    entity: Entity,
    parent: Entity,
    index: usize,
    world_from_parent: Mat4,
}

/// 对象手柄和网格元素编辑共同冻结已选实例及其源节点，避免各自猜测父链。
pub(crate) struct SourceNodeSnapshot<'a> {
    pub(crate) target: &'a SceneObjectTarget,
    pub(crate) source_pose: Transform,
    pub(crate) source_hash: &'a str,
    pub(crate) root: Entity,
    pub(crate) entity: Entity,
    pub(crate) parent: Entity,
    pub(crate) node_index: usize,
    pub(crate) world_from_parent: Mat4,
    pub(crate) visual_pose: Transform,
    pub(crate) world_from_node: Mat4,
}

#[derive(SystemParam)]
pub(crate) struct SourceNodeLookup<'w, 's> {
    inspector: Option<Res<'w, SourceNodeInspector>>,
    selected: Option<Res<'w, SelectedPlacementViewportState>>,
    parents: Query<'w, 's, &'static ChildOf>,
    groups: Query<'w, 's, (&'static NodeSurfaceGroup, Option<&'static ChildOf>)>,
    globals: Query<'w, 's, &'static GlobalTransform>,
    nodes: Query<'w, 's, (&'static EmbeddedNodeIndex, &'static Transform)>,
}

impl SourceNodeLookup<'_, '_> {
    pub(crate) fn current(
        &self, browser: &EditorGltfBrowserState, editor: &SceneEditorState,
        session: &EditorAuthoringSession, viewport: &SceneEditorViewportState,
    ) -> Option<SourceNodeSnapshot<'_>> {
        current_node(self.inspector.as_deref()?, self.selected.as_deref()?, &self.parents, &self.groups, &self.globals,
            &self.nodes, browser, editor, session, viewport)
    }
}

#[allow(clippy::too_many_arguments)]
fn current_node<'a>(
    inspector: &'a SourceNodeInspector, selected: &SelectedPlacementViewportState,
    parents: &Query<&ChildOf>, groups: &Query<(&NodeSurfaceGroup, Option<&ChildOf>)>, globals: &Query<&GlobalTransform>,
    nodes: &Query<(&EmbeddedNodeIndex, &Transform)>, browser: &EditorGltfBrowserState,
    editor: &SceneEditorState, session: &EditorAuthoringSession, viewport: &SceneEditorViewportState,
) -> Option<SourceNodeSnapshot<'a>> {
    let (target, source_pose, source_hash) = inspector.selected_pose(browser, editor, session)?;
    if viewport.framed_scene_id.as_ref() != Some(&target.scene_id) { return None; }
    let SceneObjectKey::Placement { index, mesh: Some(mesh), .. } = &target.key else { return None; };
    let draft = session.draft.as_ref()?;
    let path = &draft.placements.placements.get(*index)?.asset_path;
    let node_index = mesh.node_index?;
    if draft.source_glb_edits.version(path).is_some_and(|version| version.geometry_waits_for_save(node_index)) {
        return None; // 保存采用前，不能用归零后的姿态编辑旧几何。
    }
    let primitive = selected.exact_primitive(&target.scene_id, mesh)?;
    let root = selected.exact_root(&target.scene_id, mesh)?;
    let entity = selected.exact_node(&target.scene_id, mesh)?;
    if primitive_source_node(parents.get(primitive).ok()?.parent(), groups)? != entity { return None; }
    let parent = parents.get(entity).ok()?.parent();
    let world_from_parent = globals.get(parent).ok()?.to_matrix();
    let (marker, visual_pose) = nodes.get(entity).ok()?;
    if node_index != marker.0 || !world_from_parent.inverse().is_finite() { return None; }
    Some(SourceNodeSnapshot { target, source_pose, source_hash, root, entity, parent, node_index,
        world_from_parent, visual_pose: *visual_pose, world_from_node: world_from_parent * visual_pose.to_matrix() })
}

pub(super) struct SourceNodeDrag {
    source: NodeSource,
    identity: NodeIdentity,
    camera: MoveCamera,
    mode: ViewportMode,
    pub(super) handle: MoveHandle,
    ui_size: Vec2,
    world_origin: Vec3,
    basis: Mat3,
    start_cursor: Vec2,
    start_point: Vec3,
    snapping: EditorSnapSettings,
    source_before: Transform,
    visual_before: Transform,
    applied: Transform,
    source_after: Transform,
    valid: bool,
}

impl SourceNodeDrag {
    fn scale_basis(&self, pose: Transform) -> Mat3 {
        node_scale_basis(self.identity.world_from_parent, pose)
    }

    fn poses(&self, cursor: Vec2, control: bool) -> Result<(Transform, Transform), String> {
        let moved = ((cursor - self.start_cursor) * self.camera.size * self.camera.inverse_scale).length_squared() > 4.0;
        if !moved { return Ok((self.visual_before, self.source_before)); }
        let mut visual = self.visual_before;
        let mut source = self.source_before;
        match self.handle {
            handle if handle.mode() == ViewportMode::Move => {
                let delta = self.local_delta(self.position(cursor, control).ok_or("无法计算当前位置")?);
                visual.translation += delta;
                source.translation += delta;
            }
            MoveHandle::AnimationRotation(constraint) => {
                let (axis, angle) = rotation_delta(*self.camera, self.start_cursor, cursor, self.world_origin, constraint)?;
                let step = if self.snapping.active(control) { self.snapping.rotation_degrees.to_radians() } else { 0.0 };
                let angle = snapped_rotation_delta(angle, 0.0, step);
                if angle == 0.0 { return Ok((visual, source)); }
                let parent = self.identity.world_from_parent;
                let rotate = |pose: Transform| {
                    let origin = parent.transform_point3(pose.translation);
                    let delta = Mat4::from_translation(origin) * Mat4::from_quat(Quat::from_axis_angle(axis, angle))
                        * Mat4::from_translation(-origin);
                    let mut result = GlbStructure::decompose_node_matrix(parent.inverse() * delta * parent * pose.to_matrix())?;
                    result.translation = pose.translation;
                    Ok::<_, String>(result)
                };
                // 非均匀父级可能让世界旋转产生剪切；严格分解失败时不覆盖源数据。
                visual = rotate(visual)?;
                source = rotate(source)?;
            }
            handle if handle.mode() == ViewportMode::Scale => {
                let step = if self.snapping.active(control) { self.snapping.scale_factor } else { 0.0 };
                let factor = super::scale::scale_drag_factor(self.camera, self.world_origin, self.basis,
                    self.start_cursor, cursor, handle, step, (f32::MIN_POSITIVE, f32::MAX))
                    .ok_or("无法计算缩放倍率")?;
                for axis in MoveAxis::ALL {
                    if handle.scales_axis(axis) {
                        visual.scale[axis.index()] *= factor;
                        source.scale[axis.index()] *= factor;
                    }
                }
            }
            _ => return Err("当前手柄不支持节点变换".into()),
        }
        if !visual.to_matrix().is_finite() || !source.to_matrix().is_finite() {
            return Err("节点变换超出有限浮点范围".into());
        }
        Ok((visual, source))
    }

    pub(super) fn entity(&self) -> Entity {
        self.identity.entity
    }
}

fn node_scale_basis(parent: Mat4, pose: Transform) -> Mat3 {
    let axis = |direction| parent.transform_vector3(pose.rotation * direction).normalize_or_zero();
    Mat3::from_cols(axis(Vec3::X), axis(Vec3::Y), axis(Vec3::Z))
}

#[derive(SystemParam)]
pub(crate) struct SourceNodeWorld<'w, 's> {
    files: Option<Res<'w, crate::ui::file_manager::FileWriteReservations>>,
    inspector: Option<Res<'w, SourceNodeInspector>>,
    selected: Option<Res<'w, SelectedPlacementViewportState>>,
    parents: Query<'w, 's, &'static ChildOf>,
    groups: Query<'w, 's, (&'static NodeSurfaceGroup, Option<&'static ChildOf>)>,
    globals: Query<'w, 's, &'static GlobalTransform>,
    nodes: Query<'w, 's, (&'static EmbeddedNodeIndex, &'static mut Transform)>,
    requests: Option<ResMut<'w, Messages<SourceGlbRequest>>>,
    tree: ParamSet<'w, 's, (TreeView<'w>, Option<ResMut<'w, AnimationEditorState>>)>,
    preview: Option<Res<'w, AssetPreviewState>>,
    documents: Option<Res<'w, DocumentState>>,
    morph: Option<Res<'w, morph_author::Tool>>,
    sidebar: Option<Res<'w, SceneEditorSidebarState>>,
    projection: Option<Res<'w, crate::ui::asset_preview::draft_projection::DraftProjection>>,
    world_assets: Option<Res<'w, Assets<WorldAsset>>>,
    world_versions: Option<Res<'w, WorldAssetVersions>>,
    world_events: Option<Res<'w, Messages<AssetEvent<WorldAsset>>>>,
}

struct NodeSnapshot {
    source: NodeSource,
    identity: NodeIdentity,
    source_pose: Transform,
    visual_pose: Transform,
}

#[derive(Clone, Copy)]
pub(super) struct NodeView {
    pub(super) camera: MoveCamera,
    pub(super) size: Vec2,
    pub(super) cursor: Option<Vec2>,
    pub(super) hovered: bool,
    pub(super) accepts: bool,
}

impl SourceNodeWorld<'_, '_> {
    fn scene_node(
        &self,
        browser: &EditorGltfBrowserState,
        editor: &SceneEditorState,
        session: &EditorAuthoringSession,
        viewport: &SceneEditorViewportState,
    ) -> Option<NodeSnapshot> {
        let snapshot = current_node(self.inspector.as_deref()?, self.selected.as_deref()?, &self.parents, &self.groups,
            &self.globals, &self.nodes.as_readonly(), browser, editor, session, viewport)?;
        Some(NodeSnapshot {
            source: NodeSource::Scene { target: snapshot.target.clone(), hash: snapshot.source_hash.to_owned() },
            identity: NodeIdentity { entity: snapshot.entity, parent: snapshot.parent,
                index: snapshot.node_index, world_from_parent: snapshot.world_from_parent },
            source_pose: snapshot.source_pose, visual_pose: snapshot.visual_pose,
        })
    }

    /// 文件仅适配节点、版本和可见实体；手柄及拖动仍走同一节点状态机。
    fn asset_node(&mut self, editor: &SceneEditorState) -> Option<NodeSnapshot> {
        if self.morph.as_deref().is_some_and(|tool| tool.active())
            || self.sidebar.as_ref().is_some_and(|sidebar| matches!(sidebar.right, EditorRightSidebarTab::Weights | EditorRightSidebarTab::Rigging))
        { return None; }
        let (binding, index) = {
            let tree = self.tree.p0();
            if !tree.menu_active(editor) { return None; }
            let binding = tree.freeze_file()?;
            let FocusTarget::Node(index) = tree.state()?.focus_target(
                &binding.asset_root, &binding.path, binding.generation, binding.tab)? else { return None; };
            (binding, index)
        };
        let preview = self.preview.as_deref()?;
        let (model, root) = preview.modeling_base()?;
        let entity = model.scene_nodes.get(&index)?.entity;
        let animation = self.tree.p1();
        let animation = animation.as_deref()?;
        if animation.busy() || animation.editing_animation() || animation.owns_mouse()
            || animation.source() != Some(binding.asset_root.join(&binding.path).as_path())
        { return None; }
        let document = animation.document_snapshot()?;
        preview.modeling_base_document(&document)?;
        let source = document.nodes.get(index)?;
        let source_pose = Transform { translation: Vec3::from_array(source.translation),
            rotation: Quat::from_array(source.rotation), scale: Vec3::from_array(source.scale) };
        let parent = self.parents.get(entity).ok()?.parent();
        let world_from_parent = self.globals.get(parent).ok()?.to_matrix();
        let (marker, visual_pose) = self.nodes.get(entity).ok()?;
        if marker.0 != index || !world_from_parent.inverse().is_finite() { return None; }
        Some(NodeSnapshot {
            source: NodeSource::Asset { binding, document, root },
            identity: NodeIdentity { entity, parent, index, world_from_parent },
            source_pose, visual_pose: *visual_pose,
        })
    }

    fn restore(&mut self, drag: &SourceNodeDrag) {
        if self
            .parents
            .get(drag.identity.entity)
            .is_ok_and(|parent| parent.parent() == drag.identity.parent)
            && let Ok((marker, mut pose)) = self.nodes.get_mut(drag.identity.entity)
            && marker.0 == drag.identity.index
            && *pose == drag.applied
        {
            *pose = drag.visual_before; // 热更、重父级或其他写侧已经接管时不恢复旧姿势。
        }
    }

    fn pending(&mut self, state: &mut PlacementMoveState, asset_host: bool, editor: &SceneEditorState) -> bool {
        let Some(drag) = state.source_pending.take() else { return false; };
        let NodeSource::Asset { binding, document, root } = &drag.source else { return false; };
        let owner = asset_host && self.tree.p0().owns_mesh_node(editor, binding, drag.identity.index)
            && self.preview.as_ref().is_some_and(|preview| preview.modeling_base().is_some_and(|(_, current)| current == *root));
        let status = {
            let animation = self.tree.p1();
            animation.as_deref().filter(|animation|
                animation.source() == Some(binding.asset_root.join(&binding.path).as_path()))
                .map(|animation| (animation.document_snapshot(), animation.busy()))
        };
        let Some((current, busy)) = status else { self.restore(&drag); return false; };
        if !owner || current.is_none() { self.restore(&drag); return false; }
        let current = current.unwrap();
        if Arc::ptr_eq(&current, document) {
            if !busy { self.restore(&drag); return false; } // 失败或无变化只恢复仍被本笔持有的姿态。
        } else if self.preview.as_ref().is_some_and(|preview| preview.modeling_base_document(&current).is_some()) {
            return false; // 完整新根已显示，由它接管本笔预览。
        } else if self.preview.as_deref().zip(self.projection.as_deref())
            .zip(self.world_assets.as_ref().zip(self.world_versions.as_deref()).zip(self.world_events.as_deref()))
            .is_some_and(|((preview, projection), ((assets, versions), events))| {
                matches!(&preview.content, AssetPreviewContent::Model { handle, .. }
                    if projection.failed_document(&current, &binding.path, binding.tab, *root,
                        binding.generation, handle, versions, events, assets.last_changed()))
            }) {
            self.restore(&drag);
            return false;
        }
        state.source_pending = Some(drag);
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn update(
        &mut self, state: &mut PlacementMoveState, editor: &mut SceneEditorState,
        session: &EditorAuthoringSession, context: &MoveInputContext,
        mouse: &ButtonInput<MouseButton>, keyboard: &mut ButtonInput<KeyCode>,
        available: bool, blocked: bool, asset_host: bool,
        viewport: Option<&SceneEditorViewportState>, view: Option<NodeView>,
    ) {
        if self.pending(state, asset_host, editor) {
            state.source_display = None;
            return;
        }
        let mode = context.mode.mode;
        let ready = available && context.local_gizmos() && mode.transforms_placement()
            && (asset_host || !session.source_glb_busy);
        let current = if ready {
            if asset_host { self.asset_node(editor) }
            else { viewport.and_then(|viewport| self.scene_node(&context.browser, editor, session, viewport)) }
        } else { None };
        let current = current.filter(|node| !self.files.as_ref().is_some_and(|files| files.blender_paths().next().is_some()
            && node.source.file_path(Some(session)).is_some_and(|path| files.blocks_blender(&path))));
        if let Some(mut drag) = state.source_drag.take() {
            // 清理快捷键前先冻结 Ctrl 电平；否则临时吸附在被捕获的手势里永远失效。
            let control = keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
            let escaped = keyboard.just_pressed(KeyCode::Escape)
                || mouse.any_pressed([MouseButton::Right, MouseButton::Middle]);
            keyboard.clear();
            let current = current.filter(|current| current.source.same(&drag.source)
                && current.identity == drag.identity && current.visual_pose == drag.applied);
            let cursor = view.filter(|view| view.camera == drag.camera && view.size == drag.ui_size)
                .and_then(|view| view.cursor);
            if escaped || mode != drag.mode || current.is_none() || cursor.is_none() {
                self.restore(&drag);
                state.source_display = None;
                editor.status = "已取消源 GLB 节点变换".into();
                return;
            }
            match drag.poses(cursor.unwrap(), control) {
                Ok((visual, source)) => {
                    drag.valid = true;
                    drag.applied = visual;
                    drag.source_after = source;
                    if let Ok((_, mut pose)) = self.nodes.get_mut(drag.identity.entity) { *pose = visual; }
                }
                Err(error) => {
                    drag.valid = false;
                    editor.status = format!("暂不能变换：{error}；松手将取消");
                }
            }
            state.hover = Some(drag.handle);
            if let Some(display) = state.source_display.as_mut() {
                display.origin = drag.identity.world_from_parent.transform_point3(drag.applied.translation);
                display.basis = drag.scale_basis(drag.applied);
            }
            if mouse.pressed(MouseButton::Left) {
                state.source_drag = Some(drag);
                return;
            }
            if !mouse.just_released(MouseButton::Left) || !drag.valid || drag.source_after == drag.source_before {
                self.restore(&drag);
                state.source_display = None;
                editor.status = "节点姿态未变化或操作已取消".into();
                return;
            }
            match &drag.source {
                NodeSource::Scene { target, hash } => {
                    self.restore(&drag);
                    if let Some(requests) = self.requests.as_mut() {
                        requests.write(SourceGlbRequest::NodeEdit { target: target.clone(), expected_hash: hash.clone(),
                            pose: Some(drag.source_after), properties: None });
                        editor.status = "正在准备源 GLB 节点的局部姿势".into();
                    }
                }
                NodeSource::Asset { binding, document, .. } => {
                    let index = drag.identity.index;
                    let before = drag.source_before;
                    let after = drag.source_after;
                    let result = self.documents.as_deref().ok_or_else(|| "工程文档尚未就绪".to_owned())
                        .and_then(|documents| {
                            let mut animation = self.tree.p1();
                            let animation = animation.as_deref_mut().ok_or_else(|| "GLB 文档尚未就绪".to_owned())?;
                            structure_edits::queue_from_if_changed(animation, binding, session, documents, document, None, move |structure| {
                                // matrix 节点可能含剪切；后台从真正的源数据复核后才能写入 TRS。
                                let source = structure.node_transform(index)?;
                                let same = source.to_matrix().to_cols_array().into_iter()
                                    .zip(before.to_matrix().to_cols_array())
                                    .all(|(a, b)| (a - b).abs() <= 1.0e-5 * a.abs().max(1.0));
                                if !same { return Err("GLB 节点的源姿态已变化".into()); }
                                if after == before { return Ok(false); }
                                structure.set_node_transform(index, after)?;
                                Ok(true)
                            })
                        });
                    match result {
                        Ok(()) => {
                            // 预览保持到同一文档的新完整模型接管，避免松手后闪回旧姿态。
                            state.source_pending = Some(drag);
                            editor.status = "正在提交 GLB 节点变换".into();
                        }
                        Err(error) => { self.restore(&drag); editor.status = format!("变换未应用：{error}"); }
                    }
                }
            }
            state.source_display = None;
            return;
        }
        let Some((current, view)) = current.zip(view) else {
            state.source_display = None;
            return;
        };
        let origin = current.identity.world_from_parent.transform_point3(current.visual_pose.translation);
        let basis = node_scale_basis(current.identity.world_from_parent, current.visual_pose);
        state.source_display = Some(SourceNodeDisplay { source: current.source.clone(), identity: current.identity, origin, basis });
        if blocked || state.owns_mouse || context.pointer_over_ui() || !view.hovered || !view.accepts { return; }
        let Some(cursor) = view.cursor else { return; };
        let Some(handle) = pick_placement_handle(mode, view.camera, origin, basis, cursor, false, false, true) else { return; };
        state.hover = Some(handle);
        if !mouse.just_pressed(MouseButton::Left) || mouse.any_pressed([MouseButton::Right, MouseButton::Middle]) { return; }
        let Some(start_point) = view.camera.ray(cursor).and_then(|ray| handle_point(ray, origin, handle)) else { return; };
        // 标签、文档、实体、完整父矩阵和相机共同定义手势所有权。
        state.capture_mouse();
        state.source_drag = Some(SourceNodeDrag {
            source: current.source, identity: current.identity, camera: view.camera, mode, handle,
            ui_size: view.size, world_origin: origin, basis, start_cursor: cursor, start_point,
            snapping: context.snap_settings(), source_before: current.source_pose, visual_before: current.visual_pose,
            applied: current.visual_pose, source_after: current.source_pose, valid: true,
        });
        keyboard.clear();
    }
}

impl PlacementMoveState {
    /// 手柄预览与等待采用的变换按它真正写回的文件保护，独立模型可同时编辑。
    pub(crate) fn changing_file(&self, session: Option<&EditorAuthoringSession>) -> Option<std::path::PathBuf> {
        if let Some(drag) = self.source_drag.as_ref().or(self.source_pending.as_ref()) {
            return drag.source.file_path(session);
        }
        if self.drag.is_none() && self.group.is_none() && self.group_task.is_none() && self.pending_building.is_none() { return None; }
        let draft = session?.draft.as_ref().filter(|draft| draft.placement_glb_hash.is_some())?;
        Some(feathrise_editor_core::workspace_asset_root().join(draft.placements_path()))
    }
}

impl SourceNodeDrag {
    fn local_delta(&self, position: Vec3) -> Vec3 {
        // 约束和吸附发生在世界坐标。逆父矩阵只换算位移，避免改变节点已有的局部旋转和缩放。
        self.identity
            .world_from_parent
            .inverse()
            .transform_vector3(position - self.world_origin)
    }

    fn position(&self, cursor: Vec2, control: bool) -> Option<Vec3> {
        let moved = ((cursor - self.start_cursor) * self.camera.size * self.camera.inverse_scale)
            .length_squared()
            > 4.0;
        if !moved {
            return Some(self.world_origin);
        }
        let point = handle_point(self.camera.ray(cursor)?, self.world_origin, self.handle)?;
        let snap = self
            .snapping
            .translation_snap(control, self.world_origin.to_array());
        handle_translation_mode(
            self.world_origin,
            point - self.start_point,
            self.handle,
            if snap.active() { snap.step() } else { 0.0 },
            snap.mode,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::types::MoveAxis;
    use super::*;
    use crate::ui::gltf_browser::EditorGltfMeshSelection;

    fn drag(entity: Entity, parent: Entity, world_from_parent: Mat4) -> SourceNodeDrag {
        let local = Transform::from_xyz(1.0, 2.0, 3.0);
        let origin = world_from_parent.transform_point3(local.translation);
        let camera = MoveCamera::from_projection(
            &Projection::Perspective(default()),
            &GlobalTransform::from(
                Transform::from_translation(origin + Vec3::new(8.0, 6.0, 12.0))
                    .looking_at(origin, Vec3::Y),
            ),
            Vec2::new(1000.0, 650.0),
            1.0,
        )
        .unwrap();
        let start = camera.project(origin + Vec3::X * 0.75).unwrap();
        let handle = MoveHandle::Axis(MoveAxis::X);
        SourceNodeDrag {
            source: NodeSource::Scene { hash: "fixture".into(), target: SceneObjectTarget {
                key: SceneObjectKey::Placement {
                    index: 0,
                    id: "test".into(),
                    mesh: Some(EditorGltfMeshSelection {
                        placement_id: "test".into(),
                        node_path: vec!["节点".into()],
                        mesh_name: "子网格".into(),
                        mesh_index: Some(0),
                        node_index: Some(7),
                        valid: true,
                        orphaned_water_binding: false, empty_source_folder: false,
                    }),
                },
                name: "子网格".into(),
                scene_id: feathrise_scene_content::SceneId("TEST".into()),
                revision: 1,
                hidden: false,
                locked: false,
                copyable: true,
            } },
            identity: NodeIdentity {
                entity,
                parent,
                index: 7,
                world_from_parent,
            },
            camera,
            mode: ViewportMode::Move,
            ui_size: Vec2::new(1000.0, 650.0),
            world_origin: origin,
            basis: node_scale_basis(world_from_parent, local),
            start_cursor: start,
            handle,
            start_point: handle_point(camera.ray(start).unwrap(), origin, handle).unwrap(),
            snapping: EditorSnapSettings {
                enabled: false,
                ..default()
            },
            source_before: local,
            visual_before: local,
            applied: local,
            source_after: local,
            valid: true,
        }
    }

    #[test]
    fn world_axis_drag_reaches_world_target_under_rotated_and_nonuniform_parent() {
        let parent_pose = Mat4::from_scale_rotation_translation(
            Vec3::new(0.5, 3.0, 2.0),
            Quat::from_rotation_y(0.73),
            Vec3::new(14.0, 4.0, -7.0),
        );
        let drag = drag(Entity::PLACEHOLDER, Entity::PLACEHOLDER, parent_pose);
        let expected = drag.world_origin + Vec3::X * 2.5;
        let cursor = drag.camera.project(expected + Vec3::X * 0.75).unwrap();
        let moved = drag.position(cursor, false).unwrap();
        let local = drag.source_before.translation + drag.local_delta(moved);
        assert!(
            parent_pose
                .transform_point3(local)
                .abs_diff_eq(expected, 0.0001)
        );
        assert_eq!(
            drag.local_delta(drag.position(drag.start_cursor, false).unwrap()),
            Vec3::ZERO
        );
    }

    #[test]
    fn cancel_restores_only_the_transform_still_owned_by_the_drag() {
        let mut world = World::new();
        let parent = world.spawn_empty().id();
        let node = world
            .spawn((EmbeddedNodeIndex(7), ChildOf(parent), Transform::default()))
            .id();
        let mut drag = drag(node, parent, Mat4::IDENTITY);
        drag.applied.translation += Vec3::X;
        world.entity_mut(node).insert(drag.applied);
        let mut params = bevy::ecs::system::SystemState::<SourceNodeWorld>::new(&mut world);
        params.get_mut(&mut world).unwrap().restore(&drag);
        assert_eq!(world.get::<Transform>(node), Some(&drag.visual_before));
        let changed = Transform::from_xyz(7.0, 3.0, 2.0);
        world.entity_mut(node).insert(changed);
        params.get_mut(&mut world).unwrap().restore(&drag);
        assert_eq!(world.get::<Transform>(node), Some(&changed));
    }
}
