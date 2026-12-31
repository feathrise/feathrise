//! 保存请求的派生完成门、作者预览门与单一IO任务启动。

mod boundary_snapshot;
pub(in crate::authoring::save) use boundary_snapshot::snapshot;
mod deletion_snapshot; // 删除ID与弱票数组由单飞CPU任务完整捕获，启动帧只共享O(1)源。
mod placement_snapshot; // 正式摆放与预览交接身份共用分帧预算。
mod water_snapshot; // 多个水画布的路径身份按8画布/64层预算冻结，不把整图元数据遍历放进启动帧。

use bevy::ecs::system::SystemParam; // 保存入口的多项只读正式证据收拢后保持在Bevy系统参数上限内。
use bevy::prelude::*; // 保存系统资源与后台任务句柄。
use bevy::tasks::IoTaskPool; // 完整作者快照只在有界IO任务中落盘。
use feathrise_scene_content::{
    ActiveDynamicScene, BuildingPresetRegistry, SCENE_MANIFEST_FILE_NAME, SceneTerrainKind,
}; // 当前玩法场景身份、建筑目录、摆放作者快照与动态高度场水预览契约。
use feathrise_scene::{
    DynamicWaterStatus, ScenePlacementRuntimeStatus,
};

use super::super::resources::{
    DraftSaveTask, EditorAuthoringSession, GlobalEnvironmentAuthoringState,
    GlobalEnvironmentSaveTask, PlacementSaveHandoffSnapshot,
    WaterBrushStroke, WaterPreviewState,
    WaterSaveHandoffSnapshot,
}; // 保存single-flight、作者修订、活动水笔划与联合水预览证据。
#[cfg(test)]
use super::super::resources::{TerrainLiveApplyState, TerrainPreviewState}; // 退休GLB候选只供旧算法回归夹具构造。
use super::super::vegetation_compile::VegetationCompileState; // 保存只能克隆与作者修订一致的完整正式输出。
use super::super::water_handoff::{WaterFileHandoff, needs_scene_retry}; // 旧水文件交接完成前不能被第二次保存覆盖。
use super::super::{PlacementGroundingReadiness, PlacementTerrainFollowState}; // 摆放快照必须等待当前地形修订的分帧重贴地完成。
use super::super::{SurfaceBrushStroke, SurfaceLayerEditTask}; // 地表删除和共享写侧待补段必须先形成完整作者版本。
use crate::resources::{SceneDeletionTask, SceneEditorState};
pub(in crate::authoring) use placement_snapshot::PlacementSaveCapture;
#[derive(SystemParam)]
pub(crate) struct SaveRuntimeReadiness<'w, 's> {
    io: Res<'w, feathrise_editor_scene_model::io::SceneIo>,
    terrain: crate::authoring::terrain_documents::TerrainBackend<'w>,
    mesh: Option<Res<'w, crate::authoring::mesh_edit::MeshEditState>>, // 首次转换也要等历史接管后才能冻结场景。
    scene_motion: Option<Res<'w, crate::ui::scene_motion::Workbench>>, // 等待已释放的关键帧拖动整笔采用后再冻结保存快照。
    placement_previews: placement_snapshot::PlacementPreviewRoots<'w, 's>,
    vegetation_cross: Option<Res<'w, crate::authoring::vegetation_paint_scope::VegetationPaintState>>,
    vegetation_layers: Option<Res<'w, crate::ui::vegetation_layers::VegetationBlankLayerAllocation>>,
    terrain_objects: Option<Res<'w, crate::ui::terrain_objects::TerrainObjectsEditorState>>,
    sparse_terrain: Option<Res<'w, crate::authoring::SparseTerrainAuthoringState>>,
    scene_objects: Option<Res<'w, crate::ui::scene_objects::SceneObjectState>>,
    terrain_content: Option<Res<'w, crate::authoring::content_bindings::ContentTerrainFollowState>>,
    volume_tools: Option<Res<'w, feathrise_editor_scene_queries::volume_sculpt::VolumeSculptTools>>,
    volume: Option<Res<'w, crate::authoring::volume_sculpt::VolumeAuthoringState>>, // 尚未dirty的冻结点击和联合碰撞也必须先收口。
    folder_persistence: Option<Res<'w, crate::resources::SceneFolderPersistence>>, // 名称事务不能与旧清单保存并发。
    boundary_capture: Local<'s, boundary_snapshot::BoundarySaveCapture>, // 复用系统参数组，不突破系统参数数量。
    water_capture: Local<'s, water_snapshot::WaterSaveCapture>,
    deletion_capture: Local<'s, deletion_snapshot::DeletionSaveCapture>,
    placement_capture: Local<'s, placement_snapshot::PlacementSaveCapture>,
    authoring_retirement: Option<ResMut<'w, crate::authoring::AuthoringRetirement>>, // 独立保存工具缺省时由捕获槽承担有界后台退役。
    file_writes: Option<ResMut<'w, crate::ui::file_manager::FileWriteReservations>>,
    external_file_authors: crate::ui::file_manager::ExternalFileAuthors<'w>,
    glb_backend: Option<Res<'w, crate::authoring::source_glbs::deletion::GlbDeletionBackend>>,
    glb_author_preflight: Local<'s, crate::authoring::source_glbs::deletion::GlbAuthorPreflight>,
    parked_documents: Option<Res<'w, crate::ui::scene_documents::SceneDocuments>>,
    report: Option<ResMut<'w, super::SceneSaveReport>>,
    boundary_numeric: Option<Res<'w, crate::authoring::boundary::BoundaryThicknessInputState>>, // 两个墙面高度字段共享收口门。
    environment: super::EnvironmentSaveInputs<'w>,
    surface_task: Option<Res<'w, SurfaceLayerEditTask>>, // 可选资源保持不含地表UI的既有保存测试和独立工具兼容。
    puddles: Option<Res<'w, crate::authoring::PuddleAuthoringState>>, // 保存等待积水整笔后台收口。
    surface_stroke: Option<Res<'w, SurfaceBrushStroke>>, // 已受理但尚未dirty的共享等待单击同样不能被保存越过。
    active_scene: Res<'w, ActiveDynamicScene>,               // 只有当前玩法场景保存需要建立正式交接门。
    dynamic_water: Res<'w, DynamicWaterStatus>,          // IO启动前冻结当前水域期望代次。
    root_water_draft: Option<Res<'w, feathrise_scene::DynamicClipmapWaterDraft>>,
    water_live: Option<Res<'w, super::super::live_water_dynamic::LiveClipmapWaterState>>,
    placements: Res<'w, ScenePlacementRuntimeStatus>,      // 新摆放Ready必须严格越过当前修订。
    water_preview: Res<'w, WaterPreviewState>,           // 完整作者水网必须已由正式构建器预检。
    placement_grounding: Res<'w, PlacementTerrainFollowState>, // 跟随型资产完整采用前不得冻结旧世界Y。
    building_registry: Option<Res<'w, BuildingPresetRegistry>>, // 建筑目录尚未Ready时保存请求继续等待。
    building_state: Option<Res<'w, crate::authoring::buildings::BuildingAuthoringState>>, // 当前联合身份BVH与审计是唯一建筑保存信用。
    courtyard_state: Option<Res<'w, crate::authoring::courtyards::CourtyardAuthoringState>>, // 整组分页校验尚未完成时保留保存请求。
    clipmap: Option<Res<'w, feathrise_scene::DynamicClipmapGroundSurface>>, // 最终保存门再次核对基础地形内容来源。
}

/// 保存按钮只克隆当前完整草稿并启动一个IO任务；保存期间编辑被暂时拒绝。
pub(crate) fn start_draft_save(
    domain_state: Option<Res<crate::game_authoring::scene_interaction::SceneInteractionState>>, // 保存不得截断外部作者的后台笔划。
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut save: ResMut<DraftSaveTask>,
    global_environment: Res<GlobalEnvironmentAuthoringState>, // 场景与全局同时脏时冻结到同一跨文件事务。
    global_save: Res<GlobalEnvironmentSaveTask>, // 单文件全局任务存在时禁止启动联合任务。
    compile: Res<VegetationCompileState>,
    deletion: Res<SceneDeletionTask>, // 最后一道低层门防止迟到保存与catalog回收并发。
    mut readiness: SaveRuntimeReadiness, // 收拢只读正式证据及分帧捕获，避免越过Bevy顶层SystemParam数量上限。
    water_handoff: Res<WaterFileHandoff>, // 连续保存必须串行保留上一事务的R8/兼容高度源/目录失败恢复责任。
    water_stroke: Res<WaterBrushStroke>,  // pending快速单击必须先补画收口，保存请求保持到下一帧。
) {
    readiness.deletion_capture.poll(&session, editor.save_requested, readiness.authoring_retirement.as_deref_mut());
    let completing = !editor.save_requested && readiness.report.as_deref().is_some_and(super::SceneSaveReport::rejection_pending);
    readiness.placement_capture.poll(&session, editor.save_requested || completing, readiness.authoring_retirement.as_deref_mut());
    let retry = needs_scene_retry(&session, Some(&water_handoff));
    if completing && let Some(report) = readiness.report.as_deref_mut() {
        report.complete_rejection(&session, readiness.parked_documents.as_deref(), &global_environment, retry,
            &mut readiness.placement_capture, super::report::PlanInputs {
                io: Some(*readiness.io), tools: Some(readiness.terrain.tools()), volume: readiness.volume.as_deref(),
            });
    }
    let mut reject_at = |editor: &mut SceneEditorState, message: String, blocked| {
        // 清单可能还要分帧补齐，但确定拒绝的请求当帧即停止。解除占用后须由作者重新保存。
        editor.save_requested = false;
        if let Some(report) = readiness.report.as_deref_mut() {
            report.reject(&session, readiness.parked_documents.as_deref(), &global_environment, retry, &message, blocked);
        }
        editor.cancel_close_with_error(message);
    };
    if editor.save_requested && deletion.busy() {
        reject_at(&mut editor, "场景回收事务完成前不能保存".into(), None);
        return;
    }
    if readiness.mesh.as_ref().is_some_and(|state| state.committing_scene())
        || readiness.scene_motion.as_ref().is_some_and(|state| state.editing_keys()) { return; }
    if session.preset_delete_pending() || session.source_glb_busy { return; } // 后台整笔采用前不冻结半份内容。
    if readiness.vegetation_layers.as_ref().is_some_and(|state| state.busy()) { return; } // 作者层结构完整采用后再响应保存意图。
    // 最先轮询：请求撤销、切换场景或其他领域仍在等待时，也不能遗弃持有旧源的后台任务。
    if readiness.terrain_objects.as_ref().is_some_and(|state| state.busy()) { return; } // 对象完整采用前不冻结过期集合。
    if readiness.vegetation_cross.as_ref().is_some_and(|state| state.busy()) {return;} // 本笔与全部成员图片收口前保留保存意图。
    if editor.vegetation_preset_change.as_ref().is_some_and(|request| request.is_applying()) {
        return; // 已确认的批量更换完成后，再由公共保存冻结全部作者画布。
    }
    if readiness
        .folder_persistence
        .as_deref()
        .is_some_and(|state| state.rename_task.is_some())
    {
        return; // 保留保存请求，等名称采用到草稿后再冻结快照。
    }
    if !editor.save_requested {
        readiness.glb_author_preflight.reset(readiness.authoring_retirement.as_deref_mut());
        *readiness.boundary_capture = default(); // 已取消的请求不保留待保存墙点。
        *readiness.water_capture = default();
        return;
    }
    if water_handoff.blocks_new_save_for(session.draft.as_ref().map(|draft| &draft.scene_id)) {
        editor.status = super::super::water_handoff::WAIT_FOR_HANDOFF.into();
        return; // 前笔交接尚未收口，不得让新预检覆盖待采用回执。
    }
    if readiness.sparse_terrain.as_ref().is_some_and(|state| state.stroke_in_progress()) {
        return; // 首枚刷印完成前，旧根 Clipmap 尚未标脏，也没有独立对象编辑状态。
    }
    if readiness.environment.dragging() {
        editor.status = "环境滑块尚未松手；松手后自动继续保存".into();
        return; // 松手提交一笔历史后，再冻结完整场景快照。
    }
    if readiness.scene_objects.as_ref().is_some_and(|state| state.busy()) {
        editor.status = "等待场景对象管理完成后保存…".into();
        return; // 保存仍从原摆放格式读取，等整批元数据有界写回。
    }
    if readiness.file_writes.as_ref().is_some_and(|files| {
        !files.is_empty() && session.draft.as_ref().is_some_and(|draft| draft.save_files_busy(&feathrise_editor_core::workspace_asset_root(), files))
    }) {
        // 保存与同一场景作者文件的移动/重命名不能并发发布，未受影响的场景仍照常保存。
        editor.status = "正在整理此场景的作者文件，完成后继续保存".into();
        return;
    }
    if let Some(draft) = session.draft.as_ref().filter(|draft| !draft.glb_deletions.is_empty()) {
        let root = crate::authoring::workspace_asset_root();
        let Some(backend) = readiness.glb_backend.as_deref().copied() else {
            reject_at(&mut editor, "源 GLB 删除事务尚未安装".into(), None);
            return;
        };
        match readiness.glb_author_preflight.advance(&root, &draft.glb_deletions, backend,
            &readiness.external_file_authors, readiness.authoring_retirement.as_deref_mut()) {
            Ok(true) => {}
            Ok(false) => {
                editor.status = "正在核对待删除源 GLB 的动画草稿…".into();
                return;
            }
            Err((path, reason)) => {
                reject_at(&mut editor, reason, Some(path));
                return;
            }
        }
        if let Some(documents) = readiness.parked_documents.as_ref() {
            match readiness.glb_author_preflight.advance_parked(documents) {
                Ok(true) => {}
                Ok(false) => {
                    editor.status = "正在核对其他打开场景中的 GLB 引用…".into();
                    return;
                }
                Err((path, reason)) => {
                    reject_at(&mut editor, reason, Some(path));
                    return;
                }
            }
        }
    }
    let mut reject = |editor: &mut SceneEditorState, message| reject_at(editor, message, None);
    if let Some(content) = readiness.terrain_content.as_ref() {
        if let Some(error) = &content.failure {
            reject(&mut editor, format!(
                "地形关联内容尚未形成完整版本，保存未开始：{error}；本次关闭已取消"
            )); // 复用明确错误回执，让统一底栏保留故障，同时保留当前多地形草稿。
            return;
        }
        if !content.ready(&session) { editor.status = "等待地形关联内容完整更新后保存…".into(); return; }
    }
    if readiness.volume.as_ref().is_some_and(|state| state.busy()) {
        editor.status = "等待三维雕刻、洞口和真实碰撞完整收口后保存…".into();
        return; // 保留请求，不能保存中间密度或尚未生效的洞口。
    }
    if readiness
        .boundary_numeric
            .as_ref()
            .is_some_and(|input| input.busy())
    {
        editor.status = "空气墙编辑尚未完成；松手或完成输入后继续保存".into(); // 捕获不能读取尚未推进修订的中间值。
        return;
    }
    if domain_state.as_ref().is_some_and(|state| state.busy()) {
        editor.status = "外部作者操作正在后台完成；随后自动保存整个场景".into();
        return;
    } // 保留请求不截断一次笔划。
    if readiness // 依据完整作者条件选择有限处理分支。
        .surface_task // 完成当前地表作者事务的受检参数或值转换。
        .as_deref() // 完成当前地表作者事务的受检参数或值转换。
        .is_some_and(SurfaceLayerEditTask::is_deleting) // 地表删除和写侧准备共用single-flight任务槽。
        || readiness // 依据完整作者条件选择有限处理分支。
            .surface_stroke // 完成当前地表作者事务的受检参数或值转换。
            .as_deref() // 完成当前地表作者事务的受检参数或值转换。
            .is_some_and(|stroke| stroke.active)
    // 只继续处理存在且身份仍匹配的作者值。
    {
        // 满足上述完整条件后才进入当前分支。
        // 删除的定义/像素和最后一笔必须先同修订原子收口。
        editor.status = "当前地表作者操作正在后台完成；收口后会自动继续保存".to_owned(); // 当前完整地表继续可见，保存请求稍后自动继续。
        return; // 不消费save_requested，也不冻结旧草稿或启动IO。
    } // 地表后台作者事务保存门结束。
    if readiness.puddles.as_ref().is_some_and(|state| state.busy()) {
        // 等待整笔后台块与历史共同完成。
        editor.status = "等待积水笔划完成后保存…".into(); // 不消费保存请求。
        return; // 不能保存半个画布版本。
    } // 结束积水保存门。
    if water_stroke.active {
        editor.status = "当前水笔刷段正在等待作者源并收口；完成后会自动继续保存".to_owned();
        return; // 不消费save_requested，防止未dirty的pending点击被保存门越过。
    }
    if readiness
        .courtyard_state
        .as_deref()
        .is_some_and(|state| state.save_pending())
    {
        editor.status = "院落模板、成员成组或地基校验尚未完成，完成后继续场景保存".into();
        return;
    }
    // 建筑域统一核对当前索引与地基来源；空场景不能先被旧空索引的来源票据挡住。
    match crate::authoring::buildings::save_readiness(
        &session,
        readiness.building_registry.as_deref(),
        readiness.building_state.as_deref(),
        readiness.clipmap.as_deref(),
    ) {
        crate::authoring::buildings::BuildingSaveReadiness::Ready => {}
        crate::authoring::buildings::BuildingSaveReadiness::Waiting(detail) => {
            editor.status = format!("正在等待建筑保存预检：{detail}；完成后自动继续保存");
            return; // 保留save_requested，索引和审计系统下一帧继续推进。
        }
        crate::authoring::buildings::BuildingSaveReadiness::Failed(detail) => {
            reject(&mut editor, format!(
                "场景保存已停止：建筑预检失败：{detail}；请移动、旋转或删除对应建筑后重试"
            ));
            return; // 尚未克隆草稿或启动任何IO。
        }
    }
    if let Some(draft) = session.draft.as_ref() {
        match readiness.placement_grounding.readiness_for(
            &draft.scene_id,                        // 当前待保存场景身份。
            session.terrain_revision,             // 当前地形高度作者修订。
            session.placement_structure_revision, // 当前摆放数组下标语义。
            draft.placements.placements.len(),    // 完整文档记录总数。
        ) {
            PlacementGroundingReadiness::Ready => {} // 全部跟随记录已经写回当前解析世界Y。
            PlacementGroundingReadiness::Waiting { processed, total } => {
                editor.status = format!(
                    "正在分帧让跟随型资产匹配当前地形：{processed}/{total}；完成后自动继续保存"
                );
                return; // 保留save_requested，下一帧从既有游标继续。
            }
            PlacementGroundingReadiness::Failed(detail) => {
                reject(&mut editor, format!(
                    "场景保存已停止：跟随型资产重贴地失败：{detail}；请修正高度模式或地形后重试"
                ));
                return; // 首个文件stage前失败，磁盘与上一正式摆放保持不变。
            }
        }
    }
    let vegetation_needs_compile = session
        .draft
        .as_ref()
        .is_some_and(|draft| {
            // 容器的空植被描述没有作者画布，编译器不会受理；不能等待不存在的任务。
            // 旧单地形与已活动网格仍须同修订完成；载入中也不能借active暂空越过保存门。
            draft.vegetation.is_some()
                && (draft.manifest.terrains.is_none()
                    || draft.terrain_documents.active.is_some()
                    || draft.terrain_documents.loading)
        })
        && session.vegetation_compiled_revision != session.vegetation_revision; // 保存不能发布新作者图配旧正式密度。
    if vegetation_needs_compile {
        let failed = session.draft.as_ref().is_some_and(|draft| {
            compile.failed_scene_id.as_ref() == Some(&draft.scene_id)
                && compile.failed_revision == Some(session.vegetation_revision)
        }); // 同修订确定失败时停止自动等待，保留草稿供作者修复。
        if failed {
            reject(&mut editor,
                "场景保存已停止：当前植被作者图层编译失败，本次关闭已取消；请修正图层或组参数后重试".into(),
            ); // 正式输出仍保持上一完整版本；确定失败必须归还F12笔刷输入。
        } else {
            editor.status = "正在等待植被作者图层后台编译完成，随后自动继续原子保存".to_owned(); // 请求保持为true。
        }
        return;
    }
    let water_preview_requirement = session.draft.as_ref().and_then(|draft| {
        (draft.terrain_manifest().is_data_driven()
            && (matches!(draft.terrain_manifest().terrain.kind, SceneTerrainKind::SparseClipmap)
                || draft.terrain_documents.active.is_none() && draft.manifest.terrain.is_empty())
            && draft.water.as_ref().is_some_and(|water| {
                !water.layers.is_empty() || !water.rivers.is_empty() || !water.waterfalls.is_empty()
            }))
        .then(|| {
            (
                &draft.scene_id,
                session.water_revision,
                session.terrain_revision,
            )
        })
    }); // 与关闭门使用相同联合身份；静水构建失败也必须发生在首次文件写入前。
    if let Some((scene_id, water_revision, terrain_revision)) = water_preview_requirement {
        if readiness
            .water_preview
            .failed_for(scene_id, water_revision, terrain_revision)
        {
            reject(&mut editor,
                "场景保存已停止：当前静水、河流或瀑布正式预览构建失败，本次关闭已取消；请修正水域后重试".into(),
            );
            return;
        }
        if !readiness
            .water_preview
            .ready_for(scene_id, water_revision, terrain_revision)
        {
            editor.status = readiness.water_preview
                .waiting_detail_for(scene_id, water_revision, terrain_revision)
                .map(|detail| format!("{detail}；完成后自动继续保存"))
                .unwrap_or_else(|| "正在等待当前水域完成同修订后台预检，随后自动继续保存".to_owned());
            // 保留save_requested；只报告当前版本的真实进度，不能再把Clipmap预检笼统归为GLB构建。
            return;
        }
        // 已采用的作者预览证明静水和已完成样条可由正式共享构建器生成；下方保存预检再严格拒绝中间态。
    }
    if let Some(draft) = session.draft.as_ref().filter(|draft| draft.terrain_documents.active.is_some()) {
        let root = super::super::terrain_documents::root_water::source(draft);
        if root.water.is_some_and(|water| !water.layers.is_empty() || !water.rivers.is_empty() || !water.waterfalls.is_empty())
            && readiness.active_scene.scene_id.as_ref() == Some(&draft.scene_id) {
            let expected = super::super::terrain_documents::root_water::revision(draft, session.water_revision);
            let status = &readiness.dynamic_water;
            if let Some(error) = readiness.water_live.as_deref().and_then(|live| live.root_failure_for(&draft.scene_id, expected)) {
                reject(&mut editor, format!("场景保存已停止：根静水后台准备失败：{error}"));
                return;
            }
            let published = readiness.root_water_draft.as_deref();
            let source_matches = published.and_then(|published| published.root_for_scene(&draft.scene_id))
                .is_some_and(|snapshot| snapshot.source_revision == expected);
            let published_revision = published.and_then(|published| published.root_revision_for_scene(&draft.scene_id));
            if !source_matches || status.scene_id.as_ref() != Some(&draft.scene_id) || status.input_draft_revision != published_revision
                || status.phase != feathrise_scene::DynamicWaterPhase::Ready
                || status.applied_generation != status.desired_generation {
                if source_matches && status.scene_id.as_ref() == Some(&draft.scene_id) && status.input_draft_revision == published_revision
                    && status.phase == feathrise_scene::DynamicWaterPhase::Failed {
                    reject(&mut editor, format!("场景保存已停止：根静水正式预览失败：{}", status.detail));
                } else { editor.status = "正在等待场景根静水的同修订正式水面与GPU遮罩完整采用，随后自动继续保存".into(); }
                return; // 当前private预览Ready不能替代停放根水自己的正式CPU/GPU证据。
            }
        }
    }

    if let Some(draft) = session.draft.as_ref() {
        let identity = Some((draft.scene_id.clone(), session.revision)); // 同一作者完整版本才能提交。
        if readiness.boundary_capture.identity != identity {
            *readiness.boundary_capture = boundary_snapshot::BoundarySaveCapture {
                identity,
                capture: default(),
            }; // 修改或切换场景时丢弃旧捕获。
        }
        if let Some(boundaries) = draft.boundaries.as_ref() {
            if !readiness
                .boundary_capture
                .capture
                .step(boundaries, 4096, 64)
            {
                editor.status = "正在准备空气墙保存快照…".into(); // 保留请求，继续响应编辑器输入。
                return;
            }
        }
    }
    // 关闭队列按真实草稿责任排队。界面脏标记清除后，场景或全局待写数据仍须取得原保存回执。
    if !retry && !editor.dirty && !session.has_scene_data_changes() && !global_environment.dirty {
        editor.save_requested = false;
        editor.status = "当前场景没有未保存变更".to_owned();
        return; // 已通过实时采用预检的干净文档没有IO批次，不再捕获水文件交接表。
    }
    if !readiness.water_capture.step(&session, &water_handoff) {
        editor.status = "正在准备独立水画布的保存交接身份…".into();
        return;
    }
    if !readiness.deletion_capture.step(&session) {
        editor.status = "正在后台准备摆放删除的保存确认快照…".into();
        return; // 完整删除scope与独立修订匹配前保留请求，ack换代也不能借session.revision旧值通过。
    }
    if !readiness.placement_capture.step(&session, &readiness.placement_previews) {
        editor.status = "正在分帧准备摆放和预览交接…".into();
        return;
    }
    editor.save_requested = false; // 只在完整派生输入及交接快照就绪后消费请求。
    if save.task.is_some() || global_save.task.is_some() || session.saving {
        editor.status = "场景保存任务正在执行".to_owned();
        return;
    }
    let Some(source) = session.draft.as_ref() else {
        editor
            .cancel_close_with_error("场景作者数据尚未就绪，本次关闭已取消；请等待场景加载完成后重试"); // 保存没有可冻结的权威草稿时不能继续消费关闭请求。
        return;
    };
    let boundaries = if source.boundaries.is_some() {
        let Some(completed) = readiness.boundary_capture.capture.take() else {
            editor.save_requested = true; // 不允许丢失墙对象后继续保存其他领域。
            return;
        };
        Some(completed) // 直接移交已完成墙点，不再次clone。
    } else {
        None
    }; // 没有文档时不采用上一请求残留值。
    let (deleted, deleted_ids) = readiness.deletion_capture.take(&session)
        .expect("保存请求消费前已确认完整删除快照，当前系统内作者删除表不会被其他系统修改");
    let (placements, editor_previews) = readiness.placement_capture.take(&source.placements);
    let mut draft = boundary_snapshot::snapshot(source, boundaries, placements);
    let global_environment_snapshot = global_environment
        .dirty
        .then(|| global_environment.draft.clone()); // 只有未保存全局草稿才加入场景批次，场景单独保存不制造无关全局写入。
    save.global_environment_snapshot = global_environment_snapshot
        .as_ref()
        .map(|asset| (global_environment.revision, asset.clone())); // 主线程成功采用必须复核同一全局修订。
    save.water_handoff_snapshot = (readiness.active_scene.scene_id.as_ref() == Some(&draft.scene_id))
        .then(|| {
            let dirty_layers = readiness.water_capture.take_root();
            let terrains = readiness.water_capture.take();
            let root = super::super::terrain_documents::root_water::source(&draft);
            if root.water.is_none() && terrains.is_empty() { return None; }
            Some(WaterSaveHandoffSnapshot {
                scene_id: draft.scene_id.clone(),
                water_revision: session.water_revision,
                root_water_revision: super::super::terrain_documents::root_water::revision(&draft, session.water_revision),
                terrain_revision: session.terrain_revision,
                baseline_generation: readiness.dynamic_water.desired_generation,
                manifest_asset_path: format!("{}/{}", draft.folder.trim_end_matches('/'), SCENE_MANIFEST_FILE_NAME),
                water_asset_path: root.water.map_or_else(String::new, |_| root.asset_path.to_owned()),
                dirty_layers,
                dirty_height_path: (draft.manifest.terrains.is_none() && draft.terrain_dirty)
                    .then(|| draft.manifest.legacy_terrain().height_path.clone()).flatten(),
                catalog_registration_required: root.registration_required,
                terrains,
            })
        }).flatten(); // 根水与全部私有水同批冻结，文件和正式Ready按各自来源串行交接。
    save.placement_handoff_snapshot = Some(PlacementSaveHandoffSnapshot {
        scene_id: draft.scene_id.clone(), // 非当前场景不建正式门，但仍用同一精确快照分帧回收本批预览。
        baseline_revision: readiness.placements.revision, // 新正式根必须严格越过本次IO启动时已采用值。
        baseline_attempt_revision: readiness.placements.attempt_revision, // 保存前旧Failed不能冒充本次发布失败。
        retry_failed_runtime: readiness.active_scene.scene_id.as_ref() == Some(&draft.scene_id)
            && water_handoff.placement_retry_required_for(&draft.scene_id), // 只有当前玩法场景允许原样重建正式候选。
        editor_previews,
        deleted, // 移动后台完成且scope/独立删除修订仍匹配的弱票；完成帧不得直接清空当前删除表。
    }); // 摆放预览始终按本次快照精确认领。
    let revision = session.revision;
    save.ticket = save.ticket.wrapping_add(1);
    let ticket = save.ticket;
    if !draft.glb_deletions.is_empty() {
        save.glb_deletion_generation = readiness.external_file_authors.animation_generation();
        let sources = readiness.glb_author_preflight.sources().expect("保存前已核对待删除源路径");
        if let Some(writes) = readiness.file_writes.as_deref_mut() { writes.reserve_scene_deletions(Some(sources.clone())); }
        readiness.external_file_authors.reserve_glb_deletions(Some(sources.clone()));
    }
    session.saving = true;
    session.loaded_migration_revision = None; // 文件事务开始后必须保留成功/失败及正式交接责任，不能按未编辑加载草稿离开。
    let volumes = super::volume::FrozenVolumes {
        files: readiness.volume.as_ref().map_or_else(Vec::new, |state| state.save_files()),
        tools: readiness.volume_tools.as_deref().copied(),
    };
    let file_access = readiness.file_writes.as_deref_mut().map(|files| files.begin_scene_save());
    if let Some(access) = &file_access { readiness.external_file_authors.observe_scene_save(access); }
    let io = *readiness.io;
    let terrain = readiness.terrain.tools();
    let glb_backend = readiness.glb_backend.as_deref().copied();
    let report = readiness.report.as_deref_mut().map(|report| report.begin(
        &draft, readiness.parked_documents.as_deref(), revision,
        global_environment_snapshot.as_ref().map(|_| global_environment.revision), ticket,
    ));
    save.task = Some(IoTaskPool::get().spawn(async move {
        let result = super::batch::save_draft_with_volumes(io, terrain, &mut draft, global_environment_snapshot.as_ref(),
            volumes, file_access, glb_backend, deleted_ids, report.as_deref()).await;
        if let Some(report) = &report { report.complete(&draft, &result); }
        (ticket, revision, result)
    }));
    // 高度作者源由分页事务保存；场景模型继续使用既有scene.glb保存，不派生旧地形GLB/Blend。
    editor.status = if global_environment.dirty {
        "正在后台原子联合保存全局环境、场景清单、JSON和作者资源".to_owned()
    } else {
        "正在后台原子保存场景清单、JSON、作者资源和场景模型".to_owned()
    };
}

#[cfg(test)]
mod tests; // 大批摆放快照与保存失败回归独立文件，保持保存系统入口短小。
#[cfg(test)]
mod vegetation_tests; // 空容器与真实网格分别验证植被编译保存门，避免永久等待不存在的任务。
