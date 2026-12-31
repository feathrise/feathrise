//! 单槽后台加载、编辑、保存及身份检查；后台计算结束前继续显示上一完整姿态。

use feathrise_editor_animation_model::{host::AnimationHost, media::{AssetPreviewWorkspace, AssetPreviewState}};
use feathrise_editor_animation_model::request::GlbTreeSelection;
use super::{context::AnimationContext, data::{AnimationDocument, GlbWrite}, resources::*};
use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, IoTaskPool, futures::check_ready},
};
use std::{path::Path, sync::Arc};

mod cleanup;

const TRANSFER_SAVE_CANCELLED: &str = "本次组合保存已取消或原工程已变化";

fn load_project_animation(root: &Path, source: &Path) -> Result<Session, String> {
    // 从场景树或文件栏显式打开的 GLB 必须仍位于工程资产根，重载时也不能跟到工程外。
    let root = root.canonicalize().map_err(|error| format!("无法打开工程资产根：{error}"))?;
    let source = source.canonicalize().map_err(|error| format!("无法打开动画文件：{error}"))?;
    if !source.starts_with(&root) {
        return Err("动画文件已离开当前工程资产目录".into());
    }
    AnimationDocument::load(&source).map(Session::new)
}

fn model_owner_matches(state: &AnimationEditorState, preview: &AssetPreviewState, media: &AssetPreviewWorkspace,
    host: &AnimationHost, source: &Path, owner: ModelEditOwner, hidden_weight: bool) -> bool {
    host.open && !host.closing && !host.switching_scene
        && (host.weights_own_viewport || hidden_weight && !host.geometry_owns_viewport)
        && media.model_tool_target(host.tab).is_some_and(|(tab, path)| tab == owner.tab
            && host.asset_root().join(path) == source)
        && preview.selected_path.as_ref().is_some_and(|path| host.asset_root().join(path) == source)
        && preview.scene_root() == Some(owner.root)
        && preview.model.as_ref().is_some_and(|model| model.generation == owner.generation
            && model.target == feathrise_editor_animation_model::media::AssetPreviewModelTarget::Scene0)
        && preview.external_preview.is_none() && state.active.as_deref() == Some(source)
}

/// 同一文档的已验证画面即使暂时不可交互，也可冻结其实际标签、节点和实例。
fn geometry_origin(preview: &AssetPreviewState, model_target: Option<(u64, &str)>,
    asset_root: &Path, source: &Path, document: &Arc<AnimationDocument>, target: Option<&Arc<AnimationDocument>>, node: usize)
    -> Option<(MeshGeometryTarget, Arc<AnimationDocument>)> {
    let (tab, path) = model_target?;
    if asset_root.join(path) != source || preview.selected_tab != Some(tab)
        || preview.selected_path.as_ref().is_none_or(|path| asset_root.join(path) != source) { return None; }
    let displayed = preview.displayed_document.as_ref()?;
    let model = preview.model.as_ref()?;
    let root = preview.scene_root()?;
    // 撤销/重做若恰好回到已显示历史快照，apply 仅克隆该快照并继承磁盘基线。
    let same_document = Arc::ptr_eq(&displayed.document, document)
        || target.is_some_and(|target| Arc::ptr_eq(&displayed.document, target));
    if !displayed.valid || !same_document || displayed.root != root
        || displayed.generation != model.generation || displayed.gltf != model.catalog.gltf
        || model.target != feathrise_editor_animation_model::media::AssetPreviewModelTarget::Scene0
        || !matches!(&preview.content, feathrise_editor_animation_model::media::AssetPreviewContent::Model { handle, .. }
            if handle == &displayed.scene) { return None; }
    Some((MeshGeometryTarget { tab, entity: model.scene_nodes.get(&node)?.entity,
        root, generation: model.generation }, displayed.document.clone()))
}

/// 作者历史只按原工程、标签、会话及精确游标认领，不从已失效的画面推测节点实体。
fn conflict_history_current(origin: &MeshGeometryWork, action: &PendingAction, session: &Session,
    media: &AssetPreviewWorkspace, host: &AnimationHost) -> bool {
    let MeshGeometryWorkTarget::ConflictedHistory { session: identity, project, tab, cursor, forward, target } = &origin.target
        else { return false; };
    // 停放的文件仍保留历史；场景原位工具没有文件标签，由同一次挂载认领。
    let owns = |id, path: &str| id == *tab && host.asset_root().join(path) == origin.source;
    if host.project_identity.as_ref() != Some(project) || !Arc::ptr_eq(identity, &session.identity)
        || !Arc::ptr_eq(&session.document, &origin.before) || session.cursor != *cursor
        || !session.mesh_visual_needs_proof()
        || !(media.model_tool_target(host.tab).is_some_and(|(id, path)| owns(id, path))
            || media.tabs().any(|item| owns(item.id, &item.path))) { return false; }
    let edit = if *forward && matches!(action, PendingAction::Redo) { session.history.get(*cursor) }
        else if !*forward && matches!(action, PendingAction::Undo) {
            cursor.checked_sub(1).and_then(|index| session.history.get(index))
        } else { None };
    match edit {
        Some(Edit::MeshGeometry { before, after, node }) if *node == origin.node =>
            Arc::ptr_eq(if *forward { after } else { before }, target),
        _ => false,
    }
}

pub(super) fn drive(
    context: AnimationContext,
    keyboard: Option<Res<ButtonInput<KeyCode>>>,
    preview: Res<AssetPreviewState>,
    media: Res<AssetPreviewWorkspace>,
    documents: Res<AnimationHost>,
    time: Res<Time<Real>>,
    runtime: Option<Res<super::preview::PreviewRuntime>>,
    binding: Option<Res<BindingState>>,
    panel: Option<Res<super::composition::CompositionPanel>>,
    mut tree: Option<ResMut<GlbTreeSelection>>,
    mut cleanup_references: Option<ResMut<CleanupReferences>>,
    mut state: ResMut<AnimationEditorState>,
) {
    let host = &context.host;
    // 源模型在场景原位编辑时，可能另有停放的文件。命令、后台回执和历史必须使用同一文档身份。
    let model_target = media.model_tool_target(host.tab);
    state.sync_animation_scope(host.tab, host.open && !host.closing && !host.switching_scene, host.weights_own_viewport);
    if state.rig_preview.as_ref().is_some_and(|request| {
        !context.host.open || context.host.closing
            || !request.request.matches(&preview, &media, context.host.tab, documents.asset_root())
    }) {
        state.stop_rig_preview(); // 切模型、项目、代次或单体视图后，旧动作不能接管新画布。
    }
    let desired = preview
        .selected_path
        .as_ref()
        .filter(|path| {
            std::path::Path::new(path).extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("glb") || ext.eq_ignore_ascii_case("gltf")
            }) && preview.external_preview.is_none()
        })
        .map(|path| documents.asset_root().join(path));
    if state.active != desired {
        state.composition_ticket = None;
        state.export_overwrite = None;
        state.active = desired;
        state.playing = false;
        state.drag = None;
        state.timeline_held = false;
        state.pending = None;
        state.pending_model = None;
        state.failed = None;
        state.status.clear();
        state.model_status.clear();
        state.changed();
        state.source_revision = state.source_revision.wrapping_add(1).max(1);
        if let Some(path) = state.active.clone()
            && let Some(session) = state.sessions.get_mut(&path)
        {
            if !session.dirty() {
                session.source_changed = true;
                session.external_change_confirmed = false;
            }
        }
    }
    let generation = state
        .active
        .clone()
        .zip(preview.model.as_ref().map(|model| model.generation));
    if state.model_generation != generation {
        state.composition_ticket = None;
        state.export_overwrite = None;
        if let Some((path, _)) = &generation {
            // 相同路径的热更新不能覆盖脏草稿；干净会话稍后沿唯一IO槽重新受检读取。
            if state
                .model_generation
                .as_ref()
                .is_some_and(|(old, _)| old == path)
                && let Some(session) = state.sessions.get_mut(path)
            {
                session.source_changed = true;
                session.external_change_confirmed = false;
            }
        }
        state.model_generation = generation;
    }
    // 形态工具暂时接管输入，保留原动作绑定，退回时沿用已加载的双容器。
    state.visible = state.source().is_some() && context.view_available(&preview, &media);
    let escape = context.cancel_requested(keyboard.as_deref());
    // 检查与修复仍按时间轴归属判断，根运动仅在同一动画目标中保留票据。
    if state.composition_ticket.is_some() && (!host.open || host.closing || host.switching_scene
        || host.weights_own_viewport
        || !media.active(host.tab) && state.rig_bake.as_ref().is_none_or(|b| b.requires_asset_tab
            && !(b.root_motion && media.animation_target(host.tab).is_some_and(|(tab, path)|
                preview.selected_tab == Some(tab) && state.active.as_ref().is_some_and(|p| *p == documents.asset_root().join(path)))))
        || state.rig_bake.is_none()
            && escape) {
        state.composition_ticket = None;
    }
    if !state.visible || host.geometry_owns_viewport {
        state.playing = false;
        state.drag = None;
        state.timeline_held = false;
    }

    let selection_changed = state.export_selection.is_some_and(|id| tree.as_ref().is_none_or(|s| s.revision != id));
    if state.export_guard.as_ref().is_some_and(|guard| escape || selection_changed
        || !guard.current(&state, host, &media, &preview) || !context.window_accepts_input())
    {
        state.export_guard = None;
        state.export_selection = None;
        state.export_overwrite = None;
    }
    if state.composition_output.as_ref().is_some_and(|p| selection_changed || host.reserves_file(p)
        || state.transfer_blocked.contains(p) || state.source_write_blocker(p).is_some()
        || state.sessions.source_drafts(p).next().is_some())
    {
        state.composition_ticket = None;
    }
    if let Some(proposal) = &state.ready_import && (escape || !context.window_accepts_input()
        || !proposal.transfer.current(&state, host, &media, &preview))
    {
        proposal.transfer.cancel.store(true, std::sync::atomic::Ordering::Release);
    }
    // 单文档命令还要核对原树选区。任一次失配都不可逆地撤销许可，迟到结果不能进入历史。
    if let Some(transfer) = &state.transfer_work
        && (escape || state.composition_ticket.is_none() || !context.window_accepts_input()
            || state.local_edit.is_some_and(|(_, revision)| tree.as_deref().is_none_or(|current|
                current.projecting || current.revision != revision || current.path.as_ref() != Some(&transfer.target.path)))
            || !transfer.current(&state, host, &media, &preview))
    {
        transfer.cancel.store(true, std::sync::atomic::Ordering::Release);
        state.composition_ticket = None;
    }
    if state.export_pending.is_some() {
        let owner = state.transfer_work.as_ref().is_some_and(|guard| guard.current(&state, host, &media, &preview));
        super::composition::start_export(&mut state, owner);
    }
    // 动作命令先经 pending，再交给唯一任务槽。切签若恰好发生在这两步间，不能向新目标发起旧命令。
    if state.transfer_work.is_some() && state.work.is_none() && (state.composition_ticket.is_none()
        || !matches!(&state.pending, Some(PendingAction::Command(super::editing::Command::ImportClips { .. }))))
    {
        if matches!(&state.pending, Some(PendingAction::Command(super::editing::Command::ImportClips { .. }))) {
            state.pending = None;
        }
        state.transfer_work = None;
    }
    // 等待场景核查时尚无 IO 任务。两阶段共用原保存许可，先核对再由 advance 取走 gate。
    if let Some((project, _)) = &state.transfer_save
        && (escape || host.project_identity.as_ref() != Some(project)
            || state.saving_source().is_none_or(|path| state.transfer_blocked.iter().any(|p| p == path)
                || state.sessions.get(path).zip(state.pending_saved_document.as_ref())
                    .is_none_or(|(session, saved)| !saved.matches(session))))
    {
        state.transfer_save = None;
    }
    super::rig::poll_bake(&mut state, escape);
    if state.cleanup_gate.is_some() && !cleanup::advance(&mut state, host, cleanup_references.as_deref_mut(), escape) { return; }
    // 不丢弃旧任务句柄：即使切换文件，旧工作真正结束前仍占唯一并发槽。
    let completed = state
        .work
        .as_mut()
        .and_then(|work| check_ready(&mut work.task));
    if let Some(completed) = completed {
        let work = state.work.take().unwrap();
        let history_rejected = state.cleanup_gate.take().and_then(|gate| gate.rejection);
        state.composition_output = None; // 后台真正归还工作槽后，所选另存的目标才能交给其他作者。
        let moved_during_read = std::mem::take(&mut state.moved_during_read);
        let geometry_work = state.mesh_geometry_work.take();
        let composition_current = state.composition_ticket.take().is_some();
        let transfer = state.transfer_work.take();
        let local = state.local_edit.take().map(|(origin, _)| origin);
        state.transfer_save = None;
        let bake = state.rig_bake.take();
        let cancelled_bake = bake.as_ref().filter(|b| b.cancel.load(std::sync::atomic::Ordering::Acquire));
        let (model_owner, expected, hidden_weight, pose, completed) = match completed {
            TaskResult::ModelEdit { owner, expected, origin, pose, result } =>
                (Some(owner), Some(expected), origin == StructureOrigin::Weights, pose, *result),
            other => (None, None, false, None, other),
        };
        // 动作可以引用另一个 GLB；权重只认领启动时的模型文件、标签、根实体及加载代次。
        // 权重只在完整笔画确认后入槽；侧栏变化不撤销它，根、文档和版本仍逐项核对。
        let model_current = model_owner.is_some_and(|owner|
            model_owner_matches(&state, &preview, &media, host, &work.path, owner, hidden_weight));
        let pose_current = pose.as_ref().is_none_or(|ticket| expected.as_ref()
            .is_some_and(|document| preview.displayed_model_document(document).is_some())
            && matches!(&preview.content, feathrise_editor_animation_model::media::AssetPreviewContent::Model { handle, .. } if handle == &ticket.scene)
            && runtime.as_deref().zip(binding.as_deref())
                .is_some_and(|(runtime, binding)| ticket.current(&state, runtime, binding)));
        let changes_view = !matches!(&completed, TaskResult::Released | TaskResult::RigLoad { .. } | TaskResult::Dependencies(_) | TaskResult::RenamePreview { .. });
        let geometry_node = match &completed {
            TaskResult::Edit { action, .. } => state.sessions.get(&work.path).and_then(|session| session.mesh_geometry_node(action)),
            _ => None,
        };
        let mesh_action = geometry_node.is_some() || matches!(&completed, TaskResult::Edit { .. })
            && geometry_work.as_ref().is_some_and(|origin| origin.source == work.path);
        let current_generation = state
            .model_generation
            .as_ref()
            .filter(|(path, _)| path == &work.path)
            .map(|(_, generation)| *generation);
        let stale_source = if mesh_action {
            geometry_work.as_ref().is_some_and(|origin| match &origin.target {
                MeshGeometryWorkTarget::Surface { target, .. } => current_generation
                    .is_some_and(|generation| generation != target.generation),
                MeshGeometryWorkTarget::ConflictedHistory { .. } => false,
            })
        } else { state.active.as_ref() == Some(&work.path) && current_generation != work.generation };
        // UV、材质及修改器采用整份结构，不能触发单节点几何投影。切换标签、关闭面板或
        // 请求关闭工程只改变显示归属，不撤销已确认操作。真实外部冲突仍拒绝表面结果。
        let surface_edit = matches!(&completed, TaskResult::Edit {
            action: PendingAction::Edit(Edit::Structure { .. }), .. });
        let confirmed_mesh = mesh_action && geometry_work.as_ref().is_some_and(|origin|
            origin.source == work.path && work.path.starts_with(documents.asset_root())
                && state.sessions.get(&work.path).is_some_and(|session|
                    (geometry_node == Some(origin.node) || surface_edit && !stale_source && !session.source_changed)
                        && Arc::ptr_eq(&session.document, &origin.before) && match &origin.target {
                        // 作者历史依赖原工程和会话，不借文件或画面仍处于原代来证明归属。
                        MeshGeometryWorkTarget::Surface { session: identity, project, cursor, .. } =>
                            documents.project_identity.as_ref() == Some(project)
                                && Arc::ptr_eq(&session.identity, identity) && session.cursor == *cursor,
                        MeshGeometryWorkTarget::ConflictedHistory { .. } => match &completed {
                            TaskResult::Edit { action, .. } => conflict_history_current(origin, action, session, &media, &documents),
                            _ => false,
                        },
                    }));
        let is_current = if mesh_action {
            confirmed_mesh && geometry_work.as_ref().is_some_and(|origin| match &origin.target {
                MeshGeometryWorkTarget::Surface { target, .. } =>
                    model_target.is_some_and(|(tab, path)| tab == target.tab && documents.asset_root().join(path) == work.path)
                        && preview.selected_path.as_ref().is_none_or(|path| documents.asset_root().join(path) == work.path)
                        && preview.selected_tab.is_none_or(|tab| tab == target.tab)
                        && preview.scene_root().is_none_or(|root| root == target.root)
                        && preview.model.as_ref().is_none_or(|model| model.generation == target.generation
                            && model.scene_nodes.get(&origin.node).is_none_or(|node| node.entity == target.entity)),
                MeshGeometryWorkTarget::ConflictedHistory { tab, .. } =>
                    model_target.is_some_and(|(id, path)| id == *tab && documents.asset_root().join(path) == work.path),
            })
        } else if model_owner.is_some() { model_current }
        else { state.author_path() == Some(work.path.as_path()) };
        // 同一路径第二次热更新可先于上一轮后台结果到达；保留新标记并沿唯一槽重验最新代。
        // 切到其他文件时仍按原 path 更新其停放会话，不能把正常后台完成误当成串源。
        let batch = matches!(&completed, TaskResult::Edit { action: PendingAction::Edit(Edit::AppendClips { .. }), .. });
        let material = matches!(&completed, TaskResult::Edit { action, .. } if state.sessions.get(&work.path).is_some_and(|s| s.material_action(action)));
        let structure = matches!(&completed, TaskResult::StructureRejected(_) | TaskResult::StructureUnchanged)
            || matches!(&completed, TaskResult::Edit { action, .. } if state.sessions.get(&work.path).is_some_and(|s| s.structure_action(action)));
        let replaced_document = expected.as_ref().is_some_and(|expected|
            state.sessions.get(&work.path).is_none_or(|session| !Arc::ptr_eq(&session.document, expected)))
            || matches!(&completed,
            TaskResult::Edit { action: PendingAction::Edit(Edit::Structure { before, .. } | Edit::MeshGeometry { before, .. }), .. }
                if state.sessions.get(&work.path).is_none_or(|session| !Arc::ptr_eq(&session.document, before)));
        let asset_edit = material || structure;
        // 预览确认比普通结构操作多一层授权。这里是唯一发布点，撤销重做仍按既有历史执行。
        let mut cleanup = false;
        let expired_cleanup = if let TaskResult::Edit {
            action: PendingAction::Edit(Edit::Structure { origin: StructureOrigin::Cleanup(_), after, .. }), ..
        } = &completed {
            cleanup = true;
            !composition_current || moved_during_read || state.busy()
                || panel.as_deref().zip(tree.as_deref()).is_none_or(|(panel, selection)|
                    !panel.approves_cleanup(&state, host, &preview, selection, &media, cleanup_references.as_deref(), after))
        } else { false };
        let reserved_read = (moved_during_read || documents.reserves_file(&work.path))
            && matches!(&completed, TaskResult::Load(_) | TaskResult::RigLoad { .. } | TaskResult::Unchanged | TaskResult::DirtySourceChanged);
        // 原子发布后的事实必须交回，即使取消与回读发生在同一帧。
        let mut completed = if matches!(&completed, TaskResult::Exported(_)) {
            Some(completed)
        } else if history_rejected.is_some() || expired_cleanup || reserved_read
                || (stale_source && matches!(&completed, TaskResult::Unchanged | TaskResult::DirtySourceChanged | TaskResult::Load(_)))
                || cancelled_bake.is_some() || ((batch || bake.is_some() || transfer.is_some())
                    && (!composition_current || !is_current || stale_source))
                || transfer.as_ref().is_some_and(|work| work.cancel.load(std::sync::atomic::Ordering::Acquire))
                || (model_owner.is_some() && !confirmed_mesh && (!model_current || !pose_current || stale_source || replaced_document))
                // 同文件材质撤销编辑的是已冻结的作者草稿。子资产在原路径换代不能吞掉用户刚确认的历史动作。
                || (asset_edit && !confirmed_mesh && if model_owner.is_some() { !model_current } else {
                    !is_current || !host.open || host.closing || host.switching_scene || host.weights_own_viewport
                        || model_target.is_none_or(|(_, path)| documents.asset_root().join(path) != work.path)
                })
                || (structure && (stale_source && !confirmed_mesh || replaced_document || mesh_action && !confirmed_mesh)) {
                if stale_source && let Some(session) = state.sessions.get_mut(&work.path) {
                    session.source_changed = true;
                    session.external_change_confirmed = false;
                }
                if !reserved_read { state.failed = None; }
                if is_current && !reserved_read {
                    state.status = if let Some(bake) = cancelled_bake { bake.cancel_notice }
                        else if let Some(reason) = history_rejected.as_deref() { reason }
                        else if expired_cleanup { "清理预览已过期，请重新检查未使用资源" }
                        else if local == Some(StructureOrigin::BatchRename) { "重命名已取消" }
                        else if local == Some(StructureOrigin::ClipCopies) { "已取消创建动画副本，草稿已保留" }
                        else if transfer.is_some() { "复制已取消或文档已变化，目标草稿保留" }
                        else if !pose_current { "动作帧已变化，权重草稿仍保留" }
                        else if replaced_document { "GLB 草稿已变化，本次编辑未采用" }
                        else if stale_source { "GLB 来源已更新，正在复验磁盘文件" }
                        else { "目标视图已切换，本次编辑已取消" }.to_owned();
                    if structure { state.structure_feedback = Some(state.status.clone()); }
                }
                debug_assert!(state.retired.is_none());
                state.retired = Some(Retired::Result(completed));
                None
            } else {
                Some(completed)
            };
        if let Some(guard) = transfer.as_ref().filter(|_| local.is_some()) {
            state.finish_local_document(guard, completed.as_mut());
        }
        if let Some(completed) = completed {
            // 已就绪的 Scene0 映射包含全部节点。只有在途、失败或外部映射需要按新通道复验。
            let needs_binding = binding.as_deref().is_some_and(|binding| {
                binding.identity.as_ref().is_some_and(|identity| identity.source == work.path
                    && (identity.embedded_generation.is_none() || binding.mapping.is_none() || binding.failed))
            });
            match completed {
                TaskResult::ModelEdit { .. } => unreachable!("模型任务已经拆开并验证画布身份"),
                TaskResult::Dependencies(result) => {
                    // 依赖针对内容树当前 GLB。外部动作预览时作者时间轴可能属于另一份文件。
                    if state.active.as_ref() == Some(&work.path) && !stale_source && !moved_during_read
                        && !documents.reserves_file(&work.path) {
                        state.ready_dependencies = Some(result);
                    } else {
                        state.retired = Some(Retired::Result(TaskResult::Dependencies(result)));
                    }
                }
                TaskResult::Quality(result) => super::quality::publish(&mut state, result),
                TaskResult::MixPreview { snapshot, duration, events, motion } => {
                    if motion.is_some() && needs_binding {
                        state.model_binding_revision = state.model_binding_revision.wrapping_add(1);
                    }
                    super::mix::publish(&mut state, snapshot, duration, events, motion);
                }
                TaskResult::Exported(result) => {
                    let owner = is_current && !stale_source && transfer.as_ref()
                        .is_some_and(|guard| guard.current(&state, host, &media, &preview));
                    let valid = owner && composition_current && transfer.as_ref()
                        .is_some_and(|guard| !guard.cancel.load(std::sync::atomic::Ordering::Acquire));
                    let written = matches!(&result, Ok(SelectionOutput::Written(_)));
                    if owner && !valid && !written { state.status = "所选另存已取消，原草稿保留".into(); }
                    let error = result.is_err() && transfer.is_none() && is_current && composition_current && !stale_source;
                    super::composition::finish_export(&mut state, &work.path, valid || owner && written || error, result);
                    state.export_guard = if state.export_overwrite.is_some() { transfer.clone() } else { None };
                }
                TaskResult::ImportPlanned(Ok(proposal)) => state.ready_import = Some(proposal),
                TaskResult::ImportPreview(Ok(preview)) => {
                    if let Some(request) = transfer.clone() {
                        super::mix::publish_clip_preview(&mut state, preview, request);
                    }
                }
                TaskResult::ImportPlanned(Err(error)) | TaskResult::ImportPreview(Err(error)) => state.status = error,
                TaskResult::Copied(result) => match result {
                    Ok(clipboard) => {
                        if let Some(old) = state.clipboard.replace(clipboard) {
                            state.retired = Some(Retired::Clipboard(old));
                        }
                        if is_current {
                            state.status = "已复制选中关键帧；移动播放头后粘贴".into();
                        }
                    }
                    Err(error) => {
                        if is_current {
                            if bake.as_ref().is_some_and(|ticket| ticket.root_motion) {
                                // 输出或磁盘核验失败后不再允许选用这份过期的试播。
                                super::mix::dismiss(&mut state);
                            }
                            state.status = error;
                        }
                    }
                },
                TaskResult::Released => {}
                TaskResult::RenamePreview { .. } => state.status.clear(),
                TaskResult::StructureRejected(error) => {
                    if is_current {
                        state.status = error.clone();
                        state.structure_feedback = Some(error);
                    }
                }
                TaskResult::StructureUnchanged => {
                    if is_current {
                        state.status = "本次操作没有改变 GLB".into();
                        state.structure_feedback = Some(state.status.clone());
                    }
                }
                TaskResult::RigLoad { ticket, result } => super::request::adopt(&mut state, ticket, result),
                TaskResult::Unchanged => {
                    if let Some(session) = state.sessions.get_mut(&work.path) {
                        session.source_changed = false;
                        session.external_change_confirmed = false;
                    }
                    if is_current {
                        state.status = "磁盘动作未变化，已保留原草稿与历史".to_owned();
                    }
                }
                TaskResult::DirtySourceChanged => {
                    if let Some(session) = state.sessions.get_mut(&work.path) {
                        session.source_changed = true;
                        session.external_change_confirmed = true;
                    }
                    if is_current {
                        state.status = "磁盘 GLB 已被其他工具修改，当前草稿与历史已保留".into();
                    } else if state.active.as_ref() == Some(&work.path) {
                        state.model_status = "模型 GLB 已被其他工具修改，当前草稿与历史已保留".into();
                    }
                }
                TaskResult::Load(result) => match result {
                    Ok(session) if state.sessions.get(&work.path)
                        .is_some_and(|current| current.dirty() || current.mesh_visual_needs_proof()) =>
                    {
                        let current = state.sessions.get_mut(&work.path).expect("已确认同路径草稿");
                        current.source_changed = true;
                        current.external_change_confirmed = true;
                        state.retired = Some(Retired::Session(session));
                        if is_current {
                            state.status = "读取期间原动画草稿已变化，当前草稿与历史已保留".into();
                        }
                    }
                    Ok(mut session) => {
                        // 同路径重载不改变用户收起或展开面板的选择。
                        session.timeline_open = state.sessions.get(&work.path).is_some_and(|previous| previous.timeline_open);
                        if let Some(previous) = state.sessions.insert(work.path, session) {
                            debug_assert!(state.retired.is_none());
                            state.retired = Some(Retired::Session(previous));
                        }
                        if is_current {
                            state.status = "已载入动画数据".to_owned();
                            state.source_revision = state.source_revision.wrapping_add(1).max(1);
                        }
                    }
                    Err(error) => {
                        if is_current || state.active.as_ref() == Some(&work.path) {
                            // 外部动作播放时模型不是 current，也必须记录重载失败，避免逐帧重试。
                            state.failed = Some(work.path);
                            state.status = error;
                        }
                    }
                },
                TaskResult::Edit {
                    document,
                    action,
                    key,
                    target,
                    selection,
                    feedback,
                } => match document {
                    Ok((document, metadata)) => {
                        // 只有采用时持有跨文件许可的导入才标在历史上，重做不再持有原任务。
                        let mut action = action;
                        if transfer.is_some() && let PendingAction::Edit(Edit::AppendClips { cross_file, .. }) = &mut action {
                            *cross_file = true;
                        }
                        let created_clip = matches!(&action, PendingAction::Edit(Edit::AppendClip(_)
                            | Edit::AppendClips { generated: true, .. }));
                        let mut clips_changed = false;
                        let mut channels_changed = false;
                        let document = Arc::new(document);
                        let fps = state.fps;
                        let tool = state.pose_tool;
                        let mut geometry_transition = None;
                        let retired = if let Some(session) = state.sessions.get_mut(&work.path) {
                            let mut revalidation = None;
                            if confirmed_mesh && (session.source_changed || stale_source) {
                                // 文件通知只撤销画面凭据；真实网格是否冲突仍需独立比较。
                                if stale_source { session.source_changed = true; session.external_change_confirmed = false; }
                                if !session.mesh_visual_conflict && session.mesh_visual_revalidation.is_none()
                                    && let Some(origin) = geometry_work.as_ref()
                                    && let MeshGeometryWorkTarget::Surface { displayed_before, target, project, cursor, .. } = &origin.target {
                                    let scene = preview.displayed_document.as_ref().filter(|displayed|
                                        displayed.root == target.root && displayed.generation == target.generation
                                            && Arc::ptr_eq(&displayed.document, displayed_before)).map(|displayed| displayed.scene.clone());
                                    revalidation = Some((displayed_before.clone(), project.clone(), *target,
                                        scene, !session.dirty(), origin.node, *cursor));
                                }
                            }
                            let previous = std::mem::replace(&mut session.document, document);
                            let previous_metadata = metadata.map(|next| std::mem::replace(&mut session.metadata, next));
                            let mut retired_history = Vec::new();
                            let applied_edit = match &action {
                                PendingAction::Edit(edit) => Some(edit),
                                PendingAction::Undo => session.cursor.checked_sub(1).and_then(|i| session.history.get(i)),
                                PendingAction::Redo => session.history.get(session.cursor),
                                _ => None,
                            };
                            // 资源库索引在清理、撤销和重做时都会变。清掉混选及按号选择的资源，
                            // 避免同名的下一项继承旧选择。单独选中的节点、骨架、动作和相机不换号。
                            if matches!(applied_edit, Some(Edit::Structure { origin: StructureOrigin::Cleanup(_), .. }))
                                && let Some(tree) = tree.as_deref_mut().filter(|t| t.path.as_ref() == Some(&work.path))
                                && tree.single_item().is_none_or(|item| matches!(item.kind,
                                    crate::data::ContentKind::Material | crate::data::ContentKind::Texture | crate::data::ContentKind::Image))
                            {
                                tree.select(work.path.clone(), None, false, false, false);
                            }
                            if is_current && !session.source_changed && !session.mesh_visual_needs_proof() && !stale_source
                                && let Some(Edit::MeshGeometry { node, .. }) = applied_edit {
                                let origin = geometry_work.as_ref().filter(|origin| origin.source == work.path
                                    && origin.node == *node && Arc::ptr_eq(&origin.before, &previous));
                                if let Some(MeshGeometryWorkTarget::Surface { displayed_before, target, .. }) = origin.map(|value| &value.target) {
                                    geometry_transition = Some(MeshGeometryTransition {
                                        source: work.path.clone(), before: displayed_before.clone(), after: session.document.clone(),
                                        node: *node, tab: Some(target.tab), entity: Some(target.entity),
                                        root: Some(target.root), generation: Some(target.generation),
                                    });
                                }
                            }
                            let transfer_edit = matches!(applied_edit, Some(Edit::Structure {
                                origin: StructureOrigin::ObjectImport | StructureOrigin::MaterialImport
                                    | StructureOrigin::BatchRename | StructureOrigin::ClipCopies, ..
                            } | Edit::AppendClips { cross_file:true, .. }));
                            let replaced_clips = matches!(applied_edit, Some(Edit::AppendClips { replacements, .. })
                                if !replacements.is_empty());
                            let clip_metadata = matches!(applied_edit, Some(Edit::RenameClip { .. } | Edit::Event { .. }));
                            let events_changed = matches!(applied_edit, Some(Edit::Event { .. }));
                            let joint_limit = matches!(applied_edit, Some(Edit::JointLimit { .. }));
                            let pose_bone = session.selected_node.filter(|_| session.clip == target.0
                                && matches!(applied_edit, Some(Edit::Channels { preserve_pose_bone: true, .. })));
                            let resized = match applied_edit {
                                Some(Edit::Channels { duration: Some(change), .. }) => Some(if matches!(action, PendingAction::Undo) {
                                    (change.after, change.before, change.rescale)
                                } else { (change.before, change.after, change.rescale) }),
                                _ => None,
                            };
                            // 切换插值只改变通道采样，保留同轨道的活动键与跨键选区，使切线可立即拖动。
                            let keep_keys = matches!(applied_edit, Some(Edit::Interpolation { .. }))
                                && session.clip == target.0 && session.channel == Some(target.1);
                            if let Some(Edit::Structure { origin: StructureOrigin::Cleanup(step), .. }) = applied_edit {
                                session.record_cleanup(*step);
                            }
                            if transfer_edit { session.record_transfer(&action); }
                            match action {
                                PendingAction::Edit(edit) => {
                                    if session
                                        .saved_cursor
                                        .is_some_and(|saved| saved > session.cursor)
                                    {
                                        session.saved_cursor = None;
                                    }
                                    retired_history = session.history.split_off(session.cursor);
                                    session.history.push(edit);
                                    session.cursor += 1;
                                }
                                PendingAction::Undo => session.cursor -= 1,
                                PendingAction::Redo => session.cursor += 1,
                                PendingAction::Save
                                | PendingAction::Reload
                                | PendingAction::Command(_) => unreachable!(),
                            }
                            if let Some((before, project, target, scene, source_was_clean, node, prior_cursor)) = revalidation {
                                session.mesh_visual_revalidation = Some(MeshGeometryRevalidation {
                                    before, after: session.document.clone(), project, target, scene,
                                    source_was_clean, node, cursor: session.cursor, prior_cursor, result_cursor: session.cursor,
                                });
                            } else if let Some(revalidation) = session.mesh_visual_revalidation.as_mut()
                                && (session.cursor == revalidation.prior_cursor || session.cursor == revalidation.result_cursor)
                                && geometry_node == Some(revalidation.node) {
                                // 往返该次编辑时文档 Arc 会重新生成；仍须重验实际来源。
                                revalidation.cursor = session.cursor;
                                revalidation.after = session.document.clone();
                            }
                            if !asset_edit { session.pose = None; }
                            if structure || resized.is_some() || bake.is_some() { session.foot_start = None; }
                            if structure { session.selected_node = session.selected_node.filter(|&node| node < session.document.nodes.len()); }
                            clips_changed = replaced_clips || previous.clips.len() != session.document.clips.len();
                            channels_changed = !clips_changed && !asset_edit
                                && session.document.clips.get(target.0).zip(previous.clips.get(target.0))
                                    .is_some_and(|(next, old)| next.channels.len() != old.channels.len());
                            // 旧树的折叠索引随旧文档在后台释放，不在采用帧清空大容器。
                            let previous_tree = (clips_changed || channels_changed || structure)
                                .then(|| session.reset_channel_tree());
                            // 追加或撤销其他片段时，原动作仍在原位，保留播放头和当前轨道。
                            let keep_clip = structure && previous.clips.get(session.clip).zip(session.document.clips.get(session.clip))
                                .is_some_and(|(old, new)| old.source_index == new.source_index);
                            if clips_changed && !keep_clip || (clip_metadata || resized.is_some()) && session.clip != target.0 {
                                // 删除后选列表中相邻的片段，撤销删除直接选中还原的身份。
                                session.select_clip(target.0);
                            } else if events_changed {
                                // 新建或撤销事件后露出事件行，不清空骨骼与关键帧选区。
                                session.page = 0;
                            } else if let Some((from, to, rescale)) = resized {
                                if rescale {
                                    super::timeline::rescale_view(session, from, to, fps);
                                } else {
                                    session.position = session.position.min(to);
                                    let mut view = super::timeline::viewport(session);
                                    view.resize_duration(from, to, fps);
                                    super::timeline::apply_viewport(session, view);
                                }
                            } else if let Some(node) = pose_bone {
                                if channels_changed {
                                    let channel = session.channel.filter(|&i| session.document.clips[session.clip].channels
                                        .get(i).is_some_and(|track| track.node == node));
                                    session.select_channel_row(node, channel);
                                    session.select_tool_channel(tool);
                                    session.locate_node(node);
                                } else {
                                    // 姿势插帧不改变后续手动插帧的通道集合。
                                    session.key = None;
                                    session.selected.0.clear();
                                }
                                session.position = session.position.min(session.metadata.durations[session.clip]);
                            } else if !clip_metadata && !asset_edit && !joint_limit {
                                let channels = &session.document.clips[target.0].channels;
                                let clip_changed = session.clip != target.0;
                                session.clip = target.0;
                                // 撤销最后一组新增轨道后，原锚定通道可能已随组删除。
                                let row = channels.len().checked_sub(1).map(|last| target.1.min(last));
                                if clip_changed || channels_changed { session.keying_tracks = Default::default(); }
                                // 整组选中键没有唯一的数值编辑目标，保留最后显式点选的通道。
                                if key.is_some() || !row.is_some_and(|row| session.keying_tracks.contains(row)) {
                                    session.keying_tracks.focus(&mut session.channel, row);
                                }
                                if !keep_keys {
                                    session.key = session.channel.filter(|&channel| channel == target.1).and(key);
                                    session.selected = selection.unwrap_or_default();
                                    session.position = session.key
                                        .and_then(|index| channels.get(target.1)?.keys.get(index))
                                        .map_or(session.position.min(session.metadata.durations[session.clip]), |key| key.time);
                                }
                                session.selected_node = session.channel.map(|channel| channels[channel].node)
                                    .or(session.selected_node);
                                if (clip_changed || channels_changed) && let Some(node) = session.selected_node {
                                    session.locate_node(node);
                                }
                            }
                            if structure { super::rig::after_structure(session, &previous); }
                            session.elapsed = f64::from(session.position);
                            Retired::Document {
                                document: previous,
                                metadata: previous_metadata,
                                history: retired_history,
                                tree: previous_tree,
                            }
                        } else {
                            Retired::Document {
                                document,
                                metadata,
                                history: Vec::new(),
                                tree: None,
                            }
                        };
                        debug_assert!(state.retired.is_none());
                        state.retired = Some(retired);
                        if let Some(transition) = geometry_transition {
                            debug_assert!(state.mesh_geometry_transition.is_none());
                            state.mesh_geometry_transition = Some(transition);
                        }
                        if is_current {
                            if clips_changed && !stale_source {
                                let selected = state.select_current_clip();
                                if created_clip && selected && let Some(session) = state.current_mut() {
                                    // 新建动作也是显式动画操作；展示时间轴，但仍须手动进入动画编辑。
                                    session.timeline_open = true;
                                }
                            }
                            if (clips_changed || channels_changed) && !stale_source && needs_binding {
                                state.model_binding_revision = state.model_binding_revision.wrapping_add(1);
                            }
                            state.status = if state.sessions.get(&work.path).is_some_and(|session| session.source_changed)
                                && mesh_action {
                                "作者历史已更新；源文件已变化，草稿与外部文件均已保留"
                            } else if state.sessions.get(&work.path).is_some_and(|session| session.mesh_visual_conflict)
                                && mesh_action {
                                "作者历史已更新；外部网格变化仍需处理，当前画面未覆盖"
                            } else if state.sessions.get(&work.path).is_some_and(|session| session.mesh_visual_revalidation.is_some())
                                && mesh_action {
                                "作者历史已更新；正在重新核对文件和网格来源"
                            } else if cleanup {
                                "未使用资源已从草稿清理，可撤销。保存后写入 GLB"
                            } else if local == Some(StructureOrigin::BatchRename) {
                                "已批量重命名，可撤销或保存"
                            } else if local == Some(StructureOrigin::ClipCopies) {
                                "已为所选动画创建副本，可撤销或保存"
                            } else if transfer.is_some() {
                                "已复制到目标 GLB，可撤销或保存"
                            } else if structure {
                                "GLB 结构草稿已更新，保存后刷新模型预览"
                            } else if material {
                                "材质槽草稿已更新"
                            } else if created_clip && !stale_source {
                                "新动画已创建，可进入动画编辑"
                            } else {
                                feedback.as_deref().unwrap_or("动画草稿已更新")
                            }.to_owned();
                            if structure { state.structure_feedback = Some(state.status.clone()); }
                        }
                    }
                    Err(error) => {
                        if is_current {
                            state.status = error;
                        }
                    }
                },
                TaskResult::Save { result, entered_save, write, origin } => {
                    let published = write.published();
                    let saved_before = state.pending_saved_document.take();
                    if published && let Some(origin) = origin.clone() {
                        state.glb_publication_sequence = state.glb_publication_sequence.wrapping_add(1).max(1);
                        state.glb_publication = Some(GlbPublication { sequence: state.glb_publication_sequence, origin });
                    }
                    // 新工程可能使用相同路径；旧工程保存不能替换新会话或伪造关闭回执。
                    if origin.as_ref().map(|origin| &origin.project) != host.project_identity.as_ref() {
                        state.save_files = None;
                        state.retired = Some(Retired::Result(TaskResult::Save { result, entered_save, write, origin: None }));
                        return;
                    }
                    // 项目关闭和停放标签也要拿到真实发布状态，不能把已替换后的回读失败当成未写入。
                    let result = result.map_err(|error| if write == GlbWrite::Published {
                        format!("已写入，重开验证失败，草稿保留：{error}")
                    } else { error });
                    match result {
                    Ok(document) => {
                        let request = state.save_request_id;
                        let current = state.sessions.get_mut(&work.path);
                        let Some((session, before)) = current.zip(saved_before)
                            .filter(|(session, before)| session.pose.is_none() && before.matches(session))
                        else {
                            let error = if published { "GLB 已写入，当前动画会话或草稿已变化" }
                                else { "GLB 旧版本已完成校验，当前动画会话或草稿已变化" };
                            if published && let Some(session) = state.sessions.get_mut(&work.path) {
                                session.source_changed = true;
                                session.external_change_confirmed = false;
                            }
                            state.finish_document_save(&work.path, write, Err(error.into()));
                            if is_current {
                                state.status = format!("{error}，新草稿仍保留");
                                state.changed();
                            }
                            state.retired = Some(Retired::Result(TaskResult::Save {
                                result: Ok(document), entered_save, write, origin: None,
                            }));
                            return;
                        };
                        let saved_asset = session.document.has_structure_draft() || session.document.has_material_draft();
                        let document = Arc::new(document);
                        let transition = (!stale_source).then(|| (before.document, Arc::downgrade(&document)));
                        let previous = std::mem::replace(&mut session.document, document);
                        session.saved_cursor = Some(before.cursor);
                        session.mark_transfers_saved();
                        session.source_changed = stale_source;
                        session.external_change_confirmed = false;
                        session.record_disk_save(request);
                        state.finish_document_save(&work.path, write, Ok(()));
                        // 写入、重读和外链均由保存事务验证，并且视图交接只能采用同一份原草稿。
                        state.saved_document_transition = transition;
                        debug_assert!(state.retired.is_none());
                        state.retired = Some(Retired::Document {
                            document: previous,
                            metadata: None,
                            history: Vec::new(),
                            tree: None,
                        });
                        if is_current {
                            state.status = if saved_asset { "文档草稿已保存到原 GLB" }
                                else { "动画已原子保存到原GLB；重新加载可复用修改后的动作" }.to_owned();
                        }
                    }
                    Err(error) => {
                        if entered_save && let Some(before) = saved_before && let Some(session) = state.sessions.get_mut(&work.path) {
                            session.note_failed_save(&before);
                        }
                        state.finish_document_save(&work.path, write, Err(error.clone()));
                        if is_current {
                            state.status = if published { error } else {
                                format!("保存失败，草稿保留：{error}")
                            };
                        }
                    }
                    }
                },
            }
        }
        if (is_current || confirmed_mesh) && changes_view {
            state.changed();
        }
    }
    // 先采用本帧的集合与历史，再核对报告和临时姿势，过期结果沿用释放槽。
    super::quality::poll(&mut state, escape);
    if !state.busy() && let Some(draft) = &state.mix
        && (state.trial_draft().is_none() || draft.motion.is_some() && draft.preview.is_none())
    {
        // 根运动没有可继续编辑的分层表单，取消或失败后归还原播放区和工作槽。
        super::mix::dismiss(&mut state);
    }
    super::request::advance_directory_pick(&mut state, &context, &media, documents.asset_root());
    if state.work.is_none() && state.retired.is_some() {
        // 释放占用原作者工作槽，不 detach GC；旧结果完整归还前不再启动下一份大文档工作。
        let retired = state.retired.take().expect("已确认单份待释放所有权");
        release_retired(&mut state, retired);
    } else if state.work.is_none() && state.mesh_geometry_transition.is_none() && state.ready_import.is_none() {
        if let Some(request) = state.pending_model.take() {
            let action = match request.action {
                ModelDocumentAction::Save => PendingAction::Save,
                ModelDocumentAction::Undo => PendingAction::Undo,
                ModelDocumentAction::Redo => PendingAction::Redo,
            };
            if model_owner_matches(&state, &preview, &media, host, &request.source, request.owner, false)
                && state.sessions.get(&request.source).is_some_and(|session|
                    Arc::ptr_eq(&session.document, &request.expected)
                        && (!session.source_changed || session.conflicted_mesh_history(&action)))
            {
                launch(&mut state, action, &preview, model_target, documents.asset_root(), documents.project_identity.as_ref(), Some((request.source, request.owner)));
            } else if host.open && !host.closing && !host.switching_scene && host.weights_own_viewport
                && state.active.as_deref().is_none_or(|source| source == request.source.as_path())
                && model_target.is_some_and(|(tab, path)| tab == request.owner.tab && documents.asset_root().join(path) == request.source)
                && preview.selected_path.as_ref().is_none_or(|path| documents.asset_root().join(path) == request.source)
                && preview.selected_tab.is_none_or(|tab| tab == request.owner.tab)
                && preview.scene_root().is_none_or(|root| root == request.owner.root)
                && preview.model.as_ref().is_none_or(|model| model.generation == request.owner.generation)
                && state.sessions.get(&request.source).is_some_and(|session|
                    (!session.source_changed || session.conflicted_mesh_history(&action))
                    && Arc::ptr_eq(&session.document, &request.expected) && session.mesh_geometry_node(&action).is_some()) {
                state.pending_model = Some(request);
                state.status = "正在等待网格历史的原节点与画面同步".into();
            } else {
                state.structure_feedback = Some("模型或草稿已变化，本次文档命令未执行".into());
            }
        } else if state.in_place_rig_preview() {
            // 工程动作选择仍使用原单槽。就绪后写操作和保存采用同一源会话。
            if state.rig_preview.as_ref().is_some_and(|request| !request.ready) {
                if state.rig_preview.as_ref().is_some_and(|request| !request.failed && !documents.reserves_file(&request.source)) {
                    super::request::launch(&mut state);
                }
            } else if let Some(action) = state.pending.take() {
                launch(&mut state, action, &preview, model_target, documents.asset_root(), documents.project_identity.as_ref(), None);
            } else if state.failed != state.active
                && let Some(path) = state.active.clone().filter(|path| !documents.reserves_file(path) && state.sessions.get(path)
                    .is_some_and(|session| session.source_changed && (!session.external_change_confirmed
                        || !session.dirty() && !session.mesh_visual_needs_proof())))
            {
                // 外部动作的 current 指向动作源；模型仍沿同一文件槽复验，不能饿死自己的保存回执。
                launch_reload(&mut state, path, documents.asset_root());
            }
        } else if let Some(path) = state.active.clone().filter(|path| {
            !state.sessions.contains_key(path) && state.failed.as_ref() != Some(path) && !documents.reserves_file(path)
        }) {
            state.status = "正在后台读取GLB动作与骨骼通道".to_owned();
            let source = path.clone();
            let root = documents.asset_root().to_owned();
            let generation = state
                .model_generation
                .as_ref()
                .filter(|(current, _)| current == &path)
                .map(|(_, generation)| *generation);
            state.work = Some(Work {
                path,
                generation,
                task: IoTaskPool::get().spawn(async move {
                    TaskResult::Load(load_project_animation(&root, &source))
                }),
            });
        } else if let Some(action) = state.pending.take() {
            launch(&mut state, action, &preview, model_target, documents.asset_root(), documents.project_identity.as_ref(), None);
        } else if state.failed != state.active
            && state.active.as_ref().is_none_or(|path| !documents.reserves_file(path))
            && state
                .current()
                .is_some_and(|session| session.source_changed && (!session.external_change_confirmed
                    || !session.dirty() && !session.mesh_visual_needs_proof()))
        {
            launch(&mut state, PendingAction::Reload, &preview, model_target, documents.asset_root(), documents.project_identity.as_ref(), None);
        }
    }
    // 普通加载/编辑优先。关工程时暂停缓存清理，避免其循环占用原保存槽。
    if !host.closing && !state.busy() && state.mesh_geometry_transition.is_none()
        && let Some(session) = state.take_closed_cached_session(&media, documents.asset_root())
    {
        release_retired(&mut state, Retired::Session(session));
    }
    // 真实角色的姿态容器就绪后再推进播放头，首帧和换片段不会被后台准备耗掉。
    let wait_for_model = state.in_place_rig_preview() || (state.playing && binding.as_ref().is_some_and(|binding| {
        super::binding::embedded_candidate(&state, &preview, documents.asset_root())
            .is_some_and(|(_, generation)| super::binding::embedded_target(&state, &preview, documents.asset_root()).is_none()
                || !binding.failed || binding.identity.as_ref().is_none_or(|id| {
                id.embedded_generation != Some(generation) || id.revision != state.source_revision()
                    || id.request != state.model_binding_revision || state.source() != Some(id.source.as_path())
            }))
    }));
    let pose_ready = runtime.as_deref().zip(binding.as_deref())
        .is_some_and(|(runtime, binding)| runtime.model_pose_published(&state, &preview, binding));
    if state.visible && state.playing && !state.playback_busy()
        && (!wait_for_model || pose_ready)
    {
        let delta = time.delta_secs_f64().min(0.1) * f64::from(state.speed);
        let mode = state.playback;
        let duration = state.playback_duration();
        if let Some(session) = state.current_mut() {
            let (position, ended) = mode.advance(&mut session.elapsed, delta, duration);
            session.position = position as f32;
            if ended { state.playing = false; }
        }
    }
}

fn release_retired(state: &mut AnimationEditorState, retired: Retired) {
    let path = state.active.clone().unwrap_or_default();
    let generation = state.model_generation.as_ref()
        .filter(|(source, _)| source == &path).map(|(_, generation)| *generation);
    state.work = Some(Work {
        path,
        generation,
        task: AsyncComputeTaskPool::get().spawn(async move {
            retired.release();
            TaskResult::Released
        }),
    });
}

fn launch_reload(state: &mut AnimationEditorState, path: std::path::PathBuf, asset_root: &Path) {
    let Some(session) = state.sessions.get(&path) else { return };
    // 冲突中撤销到保存游标仍有 redo 和外部画面，不能把它当成可整体替换的干净会话。
    let keep_draft = session.dirty() || session.mesh_visual_needs_proof();
    let snapshot = session.document.clone();
    let generation = state.model_generation.as_ref()
        .filter(|(current, _)| current == &path).map(|(_, generation)| *generation);
    state.failed = None;
    state.status = if state.author_path() == Some(path.as_path()) { "正在后台重新载入动作" }
        else { "正在后台核对模型文件" }.to_owned();
    let source = path.clone();
    let root = asset_root.to_owned();
    state.work = Some(Work { path, generation,
        task: IoTaskPool::get().spawn(async move {
            match snapshot.disk_unchanged(&source) {
                Ok(true) => TaskResult::Unchanged,
                Ok(false) if keep_draft => TaskResult::DirtySourceChanged,
                Ok(false) => TaskResult::Load(load_project_animation(&root, &source)),
                Err(error) => TaskResult::Load(Err(error)),
            }
        }),
    });
}

fn launch(state: &mut AnimationEditorState, action: PendingAction, preview: &AssetPreviewState,
    model_target: Option<(u64, &str)>, asset_root: &Path,
    project: Option<&feathrise_editor_animation_model::host::AnimationProjectIdentity>,
    model: Option<(std::path::PathBuf, ModelEditOwner)>) {
    // 任务采用前再核对当前权限。活动 GLB 退出编辑后，顶栏仍能保存已提交的草稿。
    let source = model.as_ref().map(|(path, _)| path.as_path()).or_else(|| state.author_path());
    let Some(path) = source.map(std::path::Path::to_path_buf) else { return; };
    if !matches!(&action, PendingAction::Reload | PendingAction::Command(super::editing::Command::Copy { .. }))
        && let Some(reason) = state.source_write_blocker(&path)
    {
        state.status = reason.into();
        return;
    }
    let Some(session) = state.sessions.get(&path) else { return; };
    let conflict_save = matches!(&action, PendingAction::Save)
        && session.source_changed && session.external_change_confirmed;
    if session.mesh_visual_revalidation.is_some() && !session.conflicted_mesh_history(&action)
        && !matches!(&action, PendingAction::Reload) && !conflict_save {
        state.status = "正在重新核对原网格，请稍候".into();
        return;
    }
    let material = session.material_action(&action);
    let structure = session.structure_action(&action);
    let save_draft = matches!(&action, PendingAction::Save) && {
        !session.document.read_only && session.pose.is_none() && session.dirty()
    };
    if model.is_some() && (session.document.read_only
        || session.source_changed && !session.conflicted_mesh_history(&action) || session.pose.is_some()) { return; }
    use super::types::{BakeTarget, Command};
    let root_motion = matches!(&action, PendingAction::Command(Command::Bake {
        target: BakeTarget::PreviewRootMotion { .. } | BakeTarget::ConfirmRootMotion { .. }, ..
    }));
    let motion_files = if root_motion {
        let Some(input) = state.trial_draft().and_then(|draft| draft.motion.as_ref()) else {
            state.status = "根运动的来源或目标已改变，请重新试播".into();
            return;
        };
        Some((input.source.clone(), state.sessions[&input.source].document.clone(),
            path.clone(), session.document.clone(), input.contacts.clone()))
    } else { None };
    if model.is_none() && !root_motion && !state.editable() && !material && !structure && !session.import_action(&action) && !save_draft && !matches!(&action,
        PendingAction::Reload
            | PendingAction::Command(super::editing::Command::Copy { .. } | super::editing::Command::CreateClip
                | super::editing::Command::ImportClips { .. } | super::editing::Command::GenerateMotions { .. })
    ) {
        return;
    }
    if matches!(&action, PendingAction::Command(super::editing::Command::CreateClip | super::editing::Command::ImportClips { .. } | super::editing::Command::GenerateMotions { .. })) && !state.can_create_clip() {
        return;
    }
    let snapshot = session.document.clone();
    let generation = state
        .model_generation
        .as_ref()
        .filter(|(current, _)| current == &path)
        .map(|(_, generation)| *generation);
    if let PendingAction::Command(command) = action {
        state.playing = false;
        let preview_mix = matches!(&command, Command::Bake { target: BakeTarget::PreviewMix(_), .. });
        if let Command::Bake { expected, clip, cancel, target, .. } = &command {
            if let BakeTarget::InspectQuality(report) = target
                && (!report.matches(state) || state.mix.is_some() || state.retargeting())
            {
                state.status = "动作已变化，请重新检查".into();
                return;
            }
            if !Arc::ptr_eq(expected, &snapshot) || *clip != session.clip || session.pose.is_some() {
                state.status = "动作已变化，请重新烘焙".into();
                return;
            }
            state.rig_bake = Some(RigBake {
                root_motion,
                version: AnimationDocumentVersion::capture(session), clip: *clip, cancel: cancel.clone(),
                requires_asset_tab: !matches!(target, BakeTarget::InspectQuality(_) | BakeTarget::RepairScale { .. }),
                cancel_notice: super::rig::cancel_notice(target),
            });
            state.composition_ticket = Some(Arc::new(()));
        } else if matches!(command, super::editing::Command::GenerateMotions { .. }) {
            state.composition_ticket = Some(Arc::new(()));
        }
        let contacts = motion_files.as_ref().and_then(|files| files.4.clone());
        let task = AsyncComputeTaskPool::get().spawn(async move {
                // 检查借用共享文档，只产出定位数据。不可落入下方克隆文档、应用历史的写入分支。
                if let Command::Bake { target: BakeTarget::InspectQuality(report), cancel, .. } = command {
                    return super::quality::inspect(&snapshot, report, &cancel);
                }
                if let super::editing::Command::Copy {
                    clip,
                    selection,
                    source,
                } = command
                {
                    return TaskResult::Copied(super::editing::copy(
                        &snapshot, clip, &selection, source,
                    ));
                }
                if snapshot.read_only {
                    return TaskResult::Copied(Err("该动画为只读".into()));
                }
                if let Command::Bake {
                    target: BakeTarget::PreviewRootMotion { source, position, moving }, fps, cancel, ..
                } = &command {
                    return super::root_motion::slot::prepare(
                        source, &snapshot, *position, *moving, *fps, contacts.as_ref(), cancel,
                    );
                }
                // 按合并后的键恢复选区，原区间直接平移会把沿途未移动的键也选中。
                let mut selected = super::types::KeySelection::default();
                let mut feedback = None;
                match super::editing::build_with_selection(&snapshot, command, &mut selected, &mut feedback) {
                    // 试播只向视口交付完整的候选，不复制或替换作者文档，也不产生历史。
                    Ok(Edit::ClipSlot { snapshot, .. }) if preview_mix =>
                        super::mix::candidate(snapshot, None),
                    Ok(edit) => {
                        let mut document = (*snapshot).clone();
                        let result = edit.apply(&mut document, true).map(|_| {
                            let metadata = Some(Metadata::new(&document));
                            (document, metadata)
                        });
                        let target = edit.target();
                        // 单键移动、粘贴后保留活动键，数字框可继续精确调整时间。
                        let key = match selected.0.as_slice() {
                            &[(row, start, end)] if row == target.1 && start == end => result.as_ref().ok().and_then(|(doc, _)| {
                                doc.clips[target.0].channels[row].keys.binary_search_by(|key| key.time.total_cmp(&start)).ok()
                            }),
                            _ => None,
                        };
                        TaskResult::Edit {
                            document: result,
                            action: PendingAction::Edit(edit),
                            key,
                            target,
                            selection: (!selected.0.is_empty()).then_some(selected),
                            feedback,
                        }
                    }
                    Err(error) => TaskResult::Copied(Err(error)),
                }
        });
        // 停放的来源可能没有资产热更新通知。沿用同一个 Work，在发布试播或历史前复核全部输入文件。
        let task = if let Some((source, input, path, target, contacts)) = motion_files {
            IoTaskPool::get().spawn(async move {
                let result = task.await;
                if matches!(&result, TaskResult::MixPreview { .. } | TaskResult::Edit { document: Ok(_), .. })
                {
                    use feathrise_editor_animation_model::retarget::contact::ContactRequest;
                    let check = super::root_motion::slot::verify_files(&source, &input, &path, &target)
                        .and_then(|()| match contacts {
                            Some(ContactRequest::Sword { path, document, .. }) =>
                                document.disk_unchanged(&path)?.then_some(()).ok_or_else(|| "武器已在磁盘上变化，请重新载入后再试播".into()),
                            _ => Ok(()),
                        });
                    if let Err(error) = check { return TaskResult::Copied(Err(error)); }
                }
                result
            })
        } else if let Some(transfer) = &state.transfer_work {
            transfer.clone().verify_edit(task)
        } else { task };
        state.work = Some(Work { path, generation, task });
        return;
    }
    if matches!(action, PendingAction::Reload) {
        launch_reload(state, path, asset_root);
        return;
    }
    if snapshot.read_only {
        return;
    }
    if matches!(action, PendingAction::Save) {
        if let Err(error) = launch_save(state, &path, project) {
            state.status = error;
        }
    } else {
        let edit = match &action {
            PendingAction::Edit(edit) => edit.clone(),
            PendingAction::Undo => {
                let Some(edit) = session
                    .cursor
                    .checked_sub(1)
                    .and_then(|i| session.history.get(i))
                else {
                    return;
                };
                edit.clone()
            }
            PendingAction::Redo => {
                let Some(edit) = session.history.get(session.cursor) else {
                    return;
                };
                edit.clone()
            }
            PendingAction::Save | PendingAction::Reload | PendingAction::Command(_) => {
                unreachable!()
            }
        };
        if let Edit::MeshGeometry { node, .. } = &edit {
            let target_document = match (&action, &edit) {
                (PendingAction::Undo, Edit::MeshGeometry { before, .. }) => Some(before),
                (PendingAction::Redo, Edit::MeshGeometry { after, .. }) => Some(after),
                _ => None,
            };
            let target = if session.conflicted_mesh_history(&action) {
                project.filter(|project| project.asset_root.as_path() == asset_root)
                    .zip(model_target.filter(|&(tab, source)| asset_root.join(source) == path
                        && preview.selected_tab == Some(tab)
                        && preview.selected_path.as_ref().is_some_and(|selected| asset_root.join(selected) == path)
                        && model.as_ref().is_none_or(|(_, owner)| owner.tab == tab)))
                    .zip(target_document)
                    .map(|((project, (tab, _)), target)| MeshGeometryWorkTarget::ConflictedHistory {
                        session: session.identity.clone(), project: project.clone(), tab, cursor: session.cursor,
                        forward: matches!(&action, PendingAction::Redo), target: target.clone(),
                    })
            } else {
                project.filter(|project| project.asset_root.as_path() == asset_root).and_then(|project|
                    geometry_origin(preview, model_target, asset_root, &path, &snapshot, target_document, *node)
                        .filter(|(origin, _)| model.as_ref().is_none_or(|(_, owner)| owner.tab == origin.tab
                            && owner.root == origin.root && owner.generation == origin.generation))
                        .map(|(target, displayed_before)| MeshGeometryWorkTarget::Surface { displayed_before, target,
                            session: session.identity.clone(), project: project.clone(), cursor: session.cursor }))
            };
            let Some(target) = target else {
                // 尚未取得本次实例的节点目录时保留用户动作，不能借同路径的旧历史猜测实体。
                let retry = match &action {
                    PendingAction::Undo => Some(ModelDocumentAction::Undo),
                    PendingAction::Redo => Some(ModelDocumentAction::Redo),
                    _ => None,
                };
                if let Some(((source, owner), retry)) = model.as_ref().zip(retry) {
                    state.pending_model = Some(PendingModelAction { source: source.clone(), expected: snapshot.clone(),
                        owner: *owner, action: retry });
                } else { state.pending = Some(action); }
                state.status = "正在等待网格历史的原节点与画面同步".into();
                return;
            };
            state.mesh_geometry_work = Some(MeshGeometryWork { source: path.clone(), before: snapshot.clone(),
                node: *node, target });
        }
        let forward = !matches!(action, PendingAction::Undo);
        if let Edit::Structure { origin: StructureOrigin::Cleanup(step), .. } = &edit {
            let origin = project.and_then(|p| p.origin(&path));
            state.cleanup_gate = session.cleanup_gate(&path, origin.as_ref(), Some(*step));
            if state.cleanup_gate.is_some() { state.status = "正在检查已打开场景的摆放和历史…".into(); }
        }
        if !material { state.playing = false; }
        state.work = Some(Work {
            path,
            generation,
            task: AsyncComputeTaskPool::get().spawn(async move {
                let expected = snapshot.clone();
                let mut action = action;
                let mut document = (*snapshot).clone(); // 大曲线复制发生在后台；原草稿在失败时仍完整可用。
                let result = if matches!(action, PendingAction::Edit(_)) {
                    edit.apply(&mut document, true)
                } else {
                    edit.replay(&mut document, forward)
                };
                let key = result.as_ref().ok().copied().flatten();
                // 历史记录保存实际归一化值及完整样条切线，重做不依赖事后曲线重采样。
                if let (
                    PendingAction::Edit(Edit::Key {
                        after: Some(after), ..
                    }),
                    Some(index),
                ) = (&mut action, key)
                {
                    let (clip, channel) = edit.target();
                    *after = document.clips[clip].channels[channel].keys[index].clone();
                }
                let target = edit.target();
                let selection = key.map(|index| super::types::KeySelection::single(
                    target.1, document.clips[target.0].channels[target.1].keys[index].time,
                ));
                let document = result.map(|_| {
                    // 跨文件材质导入同时属于结构历史，撤销时仍需重建完整元数据。
                    let metadata = (!material || structure).then(|| Metadata::new(&document));
                    (document, metadata)
                });
                let result = TaskResult::Edit {
                    document,
                    action,
                    key,
                    target,
                    selection,
                    feedback: None,
                };
                if let Some((_, owner)) = model {
                    TaskResult::ModelEdit { owner, expected, origin: StructureOrigin::General, pose: None, result: Box::new(result) }
                } else {
                    result
                }
            }),
        });
    }
}

/// 顶栏文档命令与工程保存共用同一个源 GLB 保存入口。
pub(super) fn launch_save(state: &mut AnimationEditorState, path: &std::path::Path,
    project: Option<&feathrise_editor_animation_model::host::AnimationProjectIdentity>) -> Result<(), String> {
    if let Some(reason) = state.source_write_blocker(path) { return Err(reason.into()); }
    if state.busy() { return Err("动画任务尚未完成，请等待后再保存".into()); }
    let session = state.sessions.get(path).ok_or("动画源会话已变化")?;
    if session.pose.is_some() { return Err("请先插入或重置未提交姿态，再保存动画".into()); }
    let snapshot = session.document.clone();
    if snapshot.read_only { return Err("该动画源为只读，草稿已保留".into()); }
    let origin = project.map(|project| project.origin(path).ok_or("GLB 保存目标不属于当前工程资产目录"))
        .transpose()?;
    let transfer = session.transfer_dirty();
    if transfer && state.transfer_blocked.iter().any(|p| p == path) {
        return Err("请先完成同一源 GLB 的场景编辑或保存".into());
    }
    if transfer && project.is_none() { return Err("组合工程已切换，未发布当前草稿".into()); }
    let gate = session.cleanup_gate(path, origin.as_ref(), None);
    state.begin_document_save(AnimationDocumentVersion::capture(session), session.planned_save(path));
    state.transfer_save = project.filter(|_| transfer).map(|project| (project.clone(), Arc::new(())));
    if let Some(gate) = gate {
        state.status = if gate.source_only { "正在检查已打开场景的同源 GLB 草稿…" }
            else { "正在检查已打开场景的摆放和历史…" }.into();
        state.cleanup_gate = Some(gate);
    } else {
        start_save(state, path.to_owned(), origin, Ok(snapshot));
    }
    Ok(())
}

/// 组合和清理的场景核查结束后，成功、失败和磁盘发布仍使用原回执。
fn start_save(state: &mut AnimationEditorState, path: std::path::PathBuf,
    origin: Option<feathrise_editor_animation_model::host::GlbSaveOrigin>,
    snapshot: Result<Arc<AnimationDocument>, String>) {
    let generation = state.model_generation.as_ref()
        .filter(|(current, _)| current == &path).map(|(_, generation)| *generation);
    let source = path.clone();
    let permit = state.transfer_save.as_ref().map(|(_, permit)| Arc::downgrade(permit));
    state.status = match &snapshot {
        Ok(doc) if doc.has_material_draft() || doc.has_structure_draft() => "正在校验磁盘版本并保存 GLB".into(),
        Ok(_) => "正在后台校验磁盘版本并保存动画".into(),
        Err(error) => error.clone(),
    };
    state.work = Some(Work {
        path, generation,
        task: IoTaskPool::get().spawn(async move {
            let entered_save = snapshot.is_ok();
            let (result, write) = match snapshot {
                Ok(snapshot) => snapshot.save_rebased_report(&source, || {
                    if permit.as_ref().is_some_and(|ticket| ticket.strong_count() == 0) {
                        return Err(TRANSFER_SAVE_CANCELLED.into());
                    }
                    Ok(())
                }),
                Err(reason) => (Err(reason), GlbWrite::Skipped),
            };
            TaskResult::Save { result, entered_save, write, origin }
        }),
    });
}

#[cfg(test)]
mod geometry_origin_tests {
    use super::*;
    use feathrise_editor_animation_model::media::{AssetPreviewContent, AssetPreviewModelSession,
        AssetPreviewPhase, AssetPreviewSceneNode, DisplayedModelDocument, ExpandedAssetPreview};
    use feathrise_editor_core::PresetWorkspaceTab;

    #[test]
    fn late_file_read_cannot_replace_the_reopened_session_after_writer_release() {
        use feathrise_editor_animation_model::{data::tests::test_document, host::SceneEditorNumericScrubMouseGuard};
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        let root = std::path::PathBuf::from("C:/fixture/assets");
        let path = root.join("Moved.glb");
        let replacement = Session::new(test_document());
        let identity = replacement.identity.clone();
        let mut state = AnimationEditorState {
            active: Some(path.clone()),
            failed: Some(path.clone()),
            moved_during_read: true, // 真实文件回执采用时记录，归还写票据后也须拒绝旧读结果。
            ..default()
        };
        state.sessions.insert(path.clone(), replacement);
        state.work = Some(Work {
            path: path.clone(), generation: None,
            task: AsyncComputeTaskPool::get().spawn(async {
                TaskResult::Load(Ok(Session::new(test_document())))
            }),
        });
        app.insert_resource(AnimationHost { asset_root: root, ..default() })
            .init_resource::<SceneEditorNumericScrubMouseGuard>()
            .insert_resource(AssetPreviewState { selected_path: Some("Moved.glb".into()), ..default() })
            .init_resource::<AssetPreviewWorkspace>().insert_resource(state)
            .add_systems(Update, drive);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while app.world().resource::<AnimationEditorState>().busy() && std::time::Instant::now() < deadline {
            app.update();
            std::thread::yield_now();
        }
        let state = app.world().resource::<AnimationEditorState>();
        assert!(!state.busy());
        assert!(!state.moved_during_read);
        assert!(Arc::ptr_eq(&state.sessions[&path].identity, &identity));
    }

    #[test]
    fn undo_waits_without_exact_snapshot_and_accepts_its_displayed_history_target() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/animation_preview/skinned_rig.glb");
        let root_path = path.parent().unwrap();
        let project = feathrise_editor_animation_model::host::AnimationProjectIdentity {
            asset_root: root_path.to_owned(), context: Some(1) };
        let before = Arc::new(AnimationDocument::load(&path).unwrap());
        let current = Arc::new((*before).clone());
        let visible = Arc::new((*current).clone()); // 同一来源，但不能据此证明其他节点相同。
        assert!(Arc::ptr_eq(&visible.source_identity, &current.source_identity));
        let root = Entity::from_raw_u32(1).unwrap();
        let entity = Entity::from_raw_u32(2).unwrap();
        let mut model = AssetPreviewModelSession::new(1, default());
        model.scene_ready = true;
        model.scene_nodes.insert(0, AssetPreviewSceneNode { entity, local_bounds: None });
        let mut preview = AssetPreviewState { selected_path: Some("skinned_rig.glb".into()), selected_tab: Some(1),
            content: AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Ready },
            displayed_document: Some(DisplayedModelDocument { document: visible, root, generation: 1,
                gltf: default(), scene: default(), valid: true, complete_root: true }), model: Some(model), ..default() };
        let media = AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview { id: 1, path: "skinned_rig.glb".into(),
            return_tab: PresetWorkspaceTab::Scene, view: default(), image: default(),
            framed: false, target: default(), audio_position: 0.0 }), central_active: true, ..default() };
        let model_target = media.model_tool_target(PresetWorkspaceTab::AssetPreview);
        let mut session = Session::new((*current).clone());
        session.document = current.clone();
        session.history.push(Edit::MeshGeometry { before: before.clone(), after: current.clone(), node: 0 });
        session.cursor = 1;
        let mut state = AnimationEditorState { active: Some(path.clone()),
            model_generation: Some((path.clone(), 1)), ..default() };
        state.sessions.insert(path.clone(), session);

        launch(&mut state, PendingAction::Undo, &preview, model_target, root_path, Some(&project), None);
        assert!(state.work.is_none(), "不同文档不得启动单节点局部交接");
        assert!(matches!(state.pending, Some(PendingAction::Undo)));
        assert_eq!(state.sessions[&path].cursor, 1);

        preview.displayed_document.as_mut().unwrap().document = before.clone();
        preview.displayed_document.as_mut().unwrap().valid = false;
        state.pending = None;
        launch(&mut state, PendingAction::Undo, &preview, model_target, root_path, Some(&project), None);
        assert!(state.work.is_none(), "冲突失效的旧显示不能仅凭历史 Arc 直接恢复信用");

        preview.displayed_document.as_mut().unwrap().valid = true;
        state.pending = None;
        AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new);
        launch(&mut state, PendingAction::Undo, &preview, model_target, root_path, Some(&project), None);
        assert!(state.work.is_some(), "撤销目标正是仍有效的旧画面时应继续用户操作");
        let frozen = state.mesh_geometry_work.as_ref().unwrap();
        assert!(Arc::ptr_eq(&frozen.before, &current));
        let MeshGeometryWorkTarget::Surface { displayed_before, target, .. } = &frozen.target else { panic!("应保留完整画面票据") };
        assert!(Arc::ptr_eq(displayed_before, &before));
        assert_eq!((target.tab, target.entity, target.root, target.generation), (1, entity, root, 1));

        let mut session = Session::new((*before).clone());
        session.document = before.clone();
        session.history.push(Edit::MeshGeometry { before: before.clone(), after: current.clone(), node: 0 });
        session.cursor = 0;
        let mut redo = AnimationEditorState { active: Some(path.clone()),
            model_generation: Some((path.clone(), 1)), ..default() };
        redo.sessions.insert(path.clone(), session);
        preview.displayed_document.as_mut().unwrap().document = current.clone();
        launch(&mut redo, PendingAction::Redo, &preview, model_target, root_path, Some(&project), None);
        let frozen = redo.mesh_geometry_work.as_ref().expect("重做目标恰为可见历史快照时应启动");
        assert!(Arc::ptr_eq(&frozen.before, &before));
        let MeshGeometryWorkTarget::Surface { displayed_before, .. } = &frozen.target else { panic!("应保留完整画面票据") };
        assert!(Arc::ptr_eq(displayed_before, &current));
    }

    #[test]
    fn conflicted_history_ticket_rejects_changed_session_tab_project_and_cursor() {
        use feathrise_editor_animation_model::host::AnimationProjectIdentity;
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/animation_preview/skinned_rig.glb");
        let root_path = path.parent().unwrap();
        let before = Arc::new(AnimationDocument::load(&path).unwrap());
        let after = Arc::new((*before).clone());
        let mut session = Session::new((*after).clone());
        session.document = after.clone();
        session.mesh_visual_conflict = true;
        session.history.push(Edit::MeshGeometry { before: before.clone(), after: after.clone(), node: 0 });
        session.cursor = 1;
        let mut state = AnimationEditorState { active: Some(path.clone()), ..default() };
        state.sessions.insert(path.clone(), session);
        let preview = AssetPreviewState { selected_path: Some("skinned_rig.glb".into()), selected_tab: Some(1), ..default() };
        let mut media = AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview { id: 1, path: "skinned_rig.glb".into(),
            return_tab: PresetWorkspaceTab::Scene, view: default(), image: default(),
            framed: false, target: default(), audio_position: 0.0 }), central_active: true, ..default() };
        let project = AnimationProjectIdentity { asset_root: root_path.to_owned(), context: Some(1) };
        let mut host = AnimationHost { asset_root: root_path.to_owned(), project_identity: Some(project.clone()), ..default() };
        AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new);
        launch(&mut state, PendingAction::Undo, &preview, media.model_tool_target(PresetWorkspaceTab::AssetPreview), root_path, Some(&project), None);
        let origin = state.mesh_geometry_work.as_ref().expect("冲突中应取得独立作者票据");
        assert!(matches!(&origin.target, MeshGeometryWorkTarget::ConflictedHistory { .. }));
        let session = state.sessions.get_mut(&path).unwrap();
        assert!(conflict_history_current(origin, &PendingAction::Undo, session, &media, &host));
        assert!(!conflict_history_current(origin, &PendingAction::Redo, session, &media, &host));
        session.cursor = 0;
        assert!(!conflict_history_current(origin, &PendingAction::Undo, session, &media, &host));
        session.cursor = 1;
        let identity = std::mem::replace(&mut session.identity, Arc::new(()));
        assert!(!conflict_history_current(origin, &PendingAction::Undo, session, &media, &host));
        session.identity = identity;
        media.expanded.as_mut().unwrap().id = 2;
        assert!(!conflict_history_current(origin, &PendingAction::Undo, session, &media, &host));
        // 场景工具的原实例可认领冲突历史；只打开动画的同名引用不能认领。
        host.tab = PresetWorkspaceTab::Scene;
        media.scene_animation = Some(feathrise_editor_animation_model::media::SceneAnimationTarget {
            id: 1, scene: default(), path: "skinned_rig.glb".into(), asset_root: root_path.into(),
            instance: "one".into(), index: 0, root: Entity::PLACEHOLDER, world: Mat4::IDENTITY, layer: 0, model_tool: false,
        });
        assert!(!conflict_history_current(origin, &PendingAction::Undo, session, &media, &host));
        media.scene_animation.as_mut().unwrap().model_tool = true;
        assert!(conflict_history_current(origin, &PendingAction::Undo, session, &media, &host));
        host.project_identity.as_mut().unwrap().context = Some(2);
        assert!(!conflict_history_current(origin, &PendingAction::Undo, session, &media, &host));
        host.project_identity = Some(project);
        session.history[0] = Edit::MeshGeometry { before: Arc::new((*before).clone()), after, node: 0 };
        assert!(!conflict_history_current(origin, &PendingAction::Undo, session, &media, &host),
            "同节点但不同历史目标不能认领迟到结果");
    }
}
