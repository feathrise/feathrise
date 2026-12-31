//! F12 新图稀疏高度接线：单飞后台任务、笔刷收口、局部保存及异步历史恢复。
//!
//! 本模块不接触旧 GLB 作者源；所有任务都绑定 SceneId 与票据，切换场景后的迟到结果只能丢弃。

use std::collections::BTreeMap; // 一次按下到松开按全局格点合并首次值和最终值。
use std::sync::Arc; // 后台冻结的局部块由编辑器和场景共享，不在主线程复制高度数组。

use bevy::prelude::*; // ECS 资源、输入、时间和查询。
use super::super::terrain_documents::TerrainBackend;
use super::super::water_handoff::{WAIT_FOR_HANDOFF, WaterFileHandoff, needs_scene_retry};
use feathrise_editor_scene_model::terrain::height::{HeightOutcome, HeightRequest, HeightWorker, SparseTerrainTaskSuccess};
#[cfg(test)]
use bevy::tasks::IoTaskPool;
use bevy::tasks::{AsyncComputeTaskPool, Task, futures::check_ready}; // IO 与格点计算分池执行。
use bevy::ui::RelativeCursorPosition; // 左键只由中央视口消费。
use feathrise_scene_content::{
    SceneId, SceneTerrainKind, SparseHeightLiveOverride, SparseHeightTileKey,
}; // 新格式身份、场景类型门、块坐标与未保存局部块共享覆盖。

use super::{
    SparseTerrainAuthorSession, SparseTerrainBrushInput, SparseTerrainBrushKind,
    SparseTerrainHeightChange,
}; // 独立编辑器与 F12 共用同一局部作者接口。
use crate::authoring::{EditorAuthoringSession, EditorCommand, GlobalEnvironmentAuthoringState}; // 统一历史与保存门。
use crate::components::SceneEditorViewport; // 防止 UI 外左键误雕刻。
use crate::resources::{SceneCursorHit, SceneEditorState}; // 当前工具、光标和可见状态。
use crate::types::EditorTool; // 抬升、压低、平滑和压平共享同一稀疏雕刻入口。
use crate::viewport::VegetationGroundCursor; // 复用单飞精确光标，雕刻不再消费通用零平面落点。

#[path = "building_history.rs"]
mod building_history; // 联合历史在同一稀疏任务槽构造页候选，建筑与高度只能共同采用。
pub(crate) use building_history::poll_sparse_building_history;
#[path = "history.rs"]
mod history; // 历史按对象和源路径定向恢复，继续使用同一后台作者槽。
pub(crate) use history::apply_sparse_terrain_undo_redo;

/// 请求上下文在场景保留，不向计算插件暴露建筑、历史栈或私有草稿。
struct PendingTerrainTask {
    ticket: u64, // 切换场景或重载后旧票据失效。
    scene_id: SceneId, // 同票据仍必须复核场景身份。
    context: SparseTerrainTaskContext,
    task: Task<HeightOutcome>,
}

/// 单飞槽中的操作上下文；失败时仍足以恢复 UI 和历史责任。
enum SparseTerrainTaskContext {
    Load, // 从小型清单建立按需作者会话。
    CursorPrefetch {
        key: SparseHeightTileKey, // 主命中块用于失败背压，不按浮点光标位置无限重试。
    },
    Brush, // 一次局部 dab，整笔历史由主线程继续合并。
    Replay {
        undoing: bool,                                // true 从 after 恢复 before。
        changes: Arc<Vec<SparseTerrainHeightChange>>, // 与栈顶共享完整笔划，不复制大数组。
        target: super::types::SparseHistoryTarget,
        author_revision: u64,
        terrain_revision: u64,
    },
    BuildingReplay(super::types::SparseBuildingHistoryRequest),
    ReplayRollback, // 取消的私有候选先在原槽恢复旧页，再归还作者源。
    RetireReplay,   // 大量旧页只在后台释放，完成前继续占用同一任务槽。
    Save,           // 只写脏块及最后的版本化清单。
}

/// 当前一次鼠标按压的有界差分聚合；不复制任何完整高度图。
#[derive(Default)]
struct SparseTerrainStroke {
    active: bool,                       // 按下后直到已提交的单飞刷印完成。
    release_requested: bool,            // 松开可能先于后台任务完成。
    tool: Option<EditorTool>,           // 切工具必须收口原笔，不能把等待结果交给新工具。
    input_authority: Option<u64>,       // 显式网格输入被run_if跳过后，取消票据仍能阻止旧按压复活。
    flatten_target_meters: Option<f32>, // 首个 dab 从真实作者高度冻结，整笔复用。
    changes: BTreeMap<(u64, u64), SparseTerrainHeightChange>, // 同格点首次 before 和最终 after。
    #[cfg(any(test, feature = "validation"))]
    pending_world_point: Option<Vec3>, // 只记录这一次后台刷印使用的真实世界点。
    #[cfg(any(test, feature = "validation"))]
    applied_world_point: Option<Vec3>, // 非空刷印完整发布后才可用于证明连续按压已经落笔。
}

/// F12 新图稀疏作者状态；作者会话在后台任务运行期间临时移入单飞槽。
#[derive(Resource, Default)]
pub(crate) struct SparseTerrainAuthoringState {
    desired_scene_id: Option<SceneId>, // 当前保留草稿只有 SparseClipmap 才设置；关闭F12不结束作者会话。
    desired_source: Option<(Option<feathrise_scene_content::TerrainId>, String)>, // 同图对象的作者会话还必须匹配源命名空间和版本路径。
    ticket: u64,                                                          // 每次目标场景变化递增。
    author: Option<SparseTerrainAuthorSession>, // 空闲时唯一可写作者会话。
    task: Option<PendingTerrainTask>, // 载入、笔刷、历史和保存严格串行。
    stroke: SparseTerrainStroke,                // 当前按压的局部历史聚合。
    pending_save: bool,                         // 用户保存请求等待当前 dab 完整收口。
    deferred_history_undoing: Option<bool>,     // 笔划结束前暂存一次撤销或重做方向。
    load_failed_for_ticket: bool,               // 确定失败不在稳定帧无限重新读取同一坏清单。
    failed_cursor_prefetch: Option<SparseHeightTileKey>, // 同一坏块在光标离开前不再逐帧请求 IO。
    live_publish_failed: bool, // 作者已变化但实时页发布失败时，旧live与旧GPU相等也不能恢复写权限。
    external_lease: bool, // 建筑单飞槽暂借原会话时，不重新加载或并发雕刻/保存。
    building_history_ready: Option<super::types::SparseBuildingHistoryReady>,
}

impl SparseTerrainAuthoringState {
    fn begin(&mut self, scene_id: SceneId, context: SparseTerrainTaskContext, task: Task<HeightOutcome>) {
        debug_assert!(self.task.is_none());
        self.task = Some(PendingTerrainTask { ticket: self.ticket, scene_id, context, task });
    }

    /// 第一枚刷印在途时仍未标脏，其他保存入口也必须等当前笔划收口。
    pub(crate) fn stroke_in_progress(&self) -> bool {
        self.stroke.active
    }

    /// 高度任务沿用当前地形作者票据，点击保存本身不会递增此票。
    #[cfg(feature = "validation")]
    pub(crate) fn validation_ticket(&self) -> u64 { self.ticket }

    #[cfg(any(test, feature = "validation"))]
    pub(crate) fn validation_applied_sculpt_point(&self) -> Option<Vec3> {
        self.stroke.applied_world_point.filter(|_| self.stroke.active)
    }

    /// 全局地形修订还覆盖姿态与LOD；高度写入只接受当前完整画布实际发布的同源live内容。
    fn current_live_height_revision(
        &self,
        session: &EditorAuthoringSession,
        live: &SparseHeightLiveOverride,
    ) -> Option<u64> {
        let draft = session.draft.as_ref()?;
        if self.live_publish_failed || self.desired_scene_id.as_ref() != Some(&draft.scene_id)
            || live.scene_id() != Some(&draft.scene_id)
            || self.author.as_ref().is_none_or(|author| author.scene_id() != &draft.scene_id)
            || draft.terrain_manifest().terrain.kind != SceneTerrainKind::SparseClipmap {
            return None;
        }
        let path = draft.terrain_manifest().terrain.height_path.as_ref()?;
        if draft.manifest.terrains.is_some() {
            let active = draft.terrain_documents.active.as_ref()?;
            let (namespace, source) = self.desired_source.as_ref()?;
            if draft.terrain_documents.loading || active.manifest.id != draft.scene_id
                || active.definition.terrain.height_path.as_ref() != Some(path)
                || source != path
                || feathrise_scene_content::sparse_height_manifest_terrain_id(&draft.scene_id, path).ok().as_ref() != Some(namespace)
                || namespace.as_ref().is_some_and(|id| id != &active.definition.id)
                || (namespace.is_none() && active.definition.id != feathrise_scene_content::TerrainId::legacy()) {
                return None;
            }
        } else if self.desired_source.is_some()
            || path != &feathrise_scene_content::sparse_height_manifest_asset_path(&draft.scene_id) {
            return None;
        }
        Some(live.revision())
    }

    pub(crate) fn current_height_snapshot<'a>(
        &self,
        session: &EditorAuthoringSession,
        live: &SparseHeightLiveOverride,
        surface: &'a feathrise_scene::TerrainObjectClipmapGround<'_>,
    ) -> Option<&'a feathrise_scene::ClipmapGroundSnapshot> {
        let revision = self.current_live_height_revision(session, live)?;
        let draft = session.draft.as_ref()?;
        let terrain = draft.manifest.terrains.as_ref().and_then(|_|
            draft.terrain_documents.active.as_ref().map(|active| &active.definition.id));
        surface.authoring_snapshot(&draft.scene_id, terrain,
            draft.terrain_manifest().terrain.height_path.as_deref()?, revision)
    }

    /// 标签暂停只允许完整作者会话；在途任务或外借整平源仍需非阻塞等待收口。
    pub(crate) fn document_can_park(&self) -> bool {
        self.task.is_none()
            && !self.stroke.active
            && !self.pending_save
            && !self.external_lease
            && self.building_history_ready.is_none()
    }

    /// 单栋整平复用当前唯一作者源；忙时保留已受理建筑请求，不另开作者会话。
    pub(crate) fn take_building_author(&mut self) -> Option<super::SparseTerrainAuthorLease> {
        if self.task.is_some()
            || self.external_lease
            || self.stroke.active
            || self.pending_save
            || self.building_history_ready.is_some()
        {
            return None;
        }
        let author = self.author.take()?;
        self.external_lease = true;
        Some(super::SparseTerrainAuthorLease {
            ticket: self.ticket,
            author,
        })
    }

    pub(crate) fn return_building_author(&mut self, lease: super::SparseTerrainAuthorLease) {
        if lease.ticket == self.ticket
            && self.desired_scene_id.as_ref() == Some(lease.author.scene_id())
        {
            self.external_lease = false;
            self.author = Some(lease.author); // 即使落点失败或被取消，也归还未修改的原作者会话。
        }
    }

    pub(crate) fn install_building_edit(
        &mut self,
        edit: feathrise_scene_content::SparseTerrainPreparedEdit,
    ) -> Result<feathrise_scene_content::SparseTerrainAppliedEdit, String> {
        if self.task.is_some() || self.external_lease || self.stroke.active {
            return Err("稀疏作者源仍被其他任务占用".into());
        }
        self.author
            .as_mut()
            .ok_or("稀疏作者源尚未就绪")?
            .install_prepared_edit(edit)
    }

    pub(crate) fn rollback_building_edit(
        &mut self,
        rollback: feathrise_scene_content::SparseTerrainEditRollback,
    ) -> Result<(), String> {
        self.author
            .as_mut()
            .ok_or("稀疏作者源已失效")?
            .rollback_prepared_edit(rollback)
    }
    /// 供尚未接入精确查询的通用工具读取驻留高度；雕刻改用共享已采用曲面，缺页不回退平面。
    pub(crate) fn sample_loaded_world_height(&self, x: f64, z: f64) -> Option<f32> {
        self.author
            .as_ref()
            .and_then(|author| author.sample_world_height(x, z).ok().flatten())
    }

    /// 透视视口用真实射线迭代已驻留稀疏高度，避免先打零平面再只改 Y 造成 X/Z 偏移。
    pub(crate) fn intersect_loaded_height_ray(
        &self,
        origin: Vec3,
        direction: Vec3,
    ) -> Option<Vec3> {
        self.author.as_ref().and_then(|author| {
            author
                .intersect_loaded_height_ray(
                    origin.as_dvec3().to_array(),
                    direction.as_dvec3().to_array(),
                )
                .map(Vec3::from_array)
        })
    }
}

/// 草稿换代后启动稀疏清单载入；不会枚举或读取全部实际高度块。
pub(crate) fn sync_sparse_terrain_authoring(
    backend: TerrainBackend,
    mut state: ResMut<SparseTerrainAuthoringState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut editor: ResMut<SceneEditorState>,
    mut live: ResMut<SparseHeightLiveOverride>,
    mut retirement: ResMut<crate::authoring::AuthoringRetirement>,
) {
    let desired = session.draft.as_ref().and_then(|draft| {
        (draft.terrain_manifest().legacy_terrain().kind == SceneTerrainKind::SparseClipmap)
            .then(|| draft.scene_id.clone())
    }); // F12关闭只隐藏界面；同图未保存高度仍由玩法渲染和碰撞消费。
    let desired_source = session
        .draft
        .as_ref()
        .filter(|draft| draft.manifest.terrains.is_some())
        .and_then(|draft| {
            let path = draft.terrain_manifest().terrain.height_path.clone()?;
            let id =
                feathrise_scene_content::sparse_height_manifest_terrain_id(&draft.scene_id, &path).ok()?;
            Some((id, path))
        });
    if state.desired_scene_id != desired || state.desired_source != desired_source {
        let same_primary_source = desired.as_ref().is_some_and(|map| {
            state.desired_scene_id.as_ref() == Some(map)
                && matches!((&state.desired_source, &desired_source),
                    (None, Some((None, path))) | (Some((None, path)), None)
                    if path == &feathrise_scene_content::sparse_height_manifest_asset_path(map))
        });
        if same_primary_source {
            // 旧单地形与显式primary指向同一主清单。仅认领身份，保留脏页、在途笔划和实时覆盖。
            state.desired_source = desired_source;
        } else {
            state.ticket = state.ticket.wrapping_add(1); // 任何真实源换代的旧任务完成值立刻失效。
            state.desired_scene_id = desired.clone();
            state.desired_source = desired_source;
            if let Some(author) = state.author.take() {
                retirement.push(author); // 米制页仍可能覆盖许多脏块；换源只移动所有权，完整析构沿原回收槽后台执行。
            }
            retirement.push(std::mem::take(&mut state.stroke)); // 跨场景笔划不形成历史，大差分同样不在输入帧析构。
            state.pending_save = false; // 原图保存责任由切换场景关闭门处理。
            state.deferred_history_undoing = None; // 上一图按钮请求不能应用到新图历史。
            state.load_failed_for_ticket = false; // 新票据允许一次新的受检载入。
            state.failed_cursor_prefetch = None; // 失败块身份不能跨场景阻止合法预取。
            state.live_publish_failed = false;
            state.external_lease = false; // 旧借用完成值按票据丢弃，不能归还到新图。
            if let Some(ready) = state.building_history_ready.take() {
                retirement.push(ready);
                session.saving = false; // 已完成候选没有在途任务再归还输入门，切换场景必须在此释放。
            }
            if live.scene_id() != desired.as_ref() && live.tile_count() > 0 {
                // 完整持久索引最后一个Arc也可能拥有全图子树；同原BTreeMap一起移交既有全域回收槽。
                retirement.push(std::mem::take(&mut *live)); // 只移动所有权，不在清图帧遍历或递归释放全部旧节点。
            }
            live.retarget(desired.clone(), session.terrain_revision); // 空索引切换场景；同SceneId的画布接管仍保留已发布页。
        }
    }
    let Some(scene_id) = desired else {
        return;
    };
    if state.author.is_some()
        || state.task.is_some()
        || state.external_lease
        || state.building_history_ready.is_some()
        || state.load_failed_for_ticket
    {
        return; // 单飞槽空闲后再为当前目标启动一次载入。
    }
    let request = HeightRequest::Load {
        root: crate::authoring::workspace_asset_root(),
        scene: scene_id.clone(),
        source: state.desired_source.clone(),
    };
    state.begin(scene_id.clone(), SparseTerrainTaskContext::Load, (backend.tools().height)(request));
    editor.status = format!("正在后台载入场景{scene_id}的稀疏高度清单");
}

/// 非阻塞采用后台完成值；场景、票据与当前草稿必须同时匹配。
pub(crate) fn poll_sparse_terrain_task(
    backend: TerrainBackend,
    mut state: ResMut<SparseTerrainAuthoringState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut editor: ResMut<SceneEditorState>,
    global: Res<GlobalEnvironmentAuthoringState>,
    mut live: ResMut<SparseHeightLiveOverride>,
    handoff: Option<Res<WaterFileHandoff>>,
    mut report: Option<ResMut<crate::authoring::save::SceneSaveReport>>,
) {
    use feathrise_editor_core::save_report::SaveState;
    let Some(task) = state.task.as_mut() else {
        return;
    };
    let Some(finished) = check_ready(&mut task.task) else {
        return;
    };
    let output = state.task.take().unwrap();
    if matches!(&output.context, SparseTerrainTaskContext::RetireReplay) {
        return; // 此完成值只有小型身份，已在后台释放的旧页不再受当前场景身份影响。
    }
    if matches!(&output.context, SparseTerrainTaskContext::Save) {
        // 迟到的保存可能已写盘，失败也可能源于清单外改。只撤下同图旧起点，完整成功后再确认。
        session.forget_history_start_for(&output.scene_id);
    }
    let current_scene = session.draft.as_ref().map(|draft| &draft.scene_id);
    let stale = output.ticket != state.ticket
        || state.desired_scene_id.as_ref() != Some(&output.scene_id)
        || current_scene != Some(&output.scene_id);
    if matches!(output.context, SparseTerrainTaskContext::Save)
        && let Some(report) = report.as_deref_mut() {
        match &finished.result {
            Ok(SparseTerrainTaskSuccess::Saved { dirty_tiles }) if stale => report.finish_sparse(output.ticket,
                SaveState::PendingAdoption, format!("已保存{dirty_tiles}个稀疏高度块，原场景已切换"), false),
            Err(error) => report.finish_sparse(output.ticket, SaveState::Failed, error.to_string(), false),
            _ => {}
        }
    }
    if stale {
        if matches!(
            &output.context,
            SparseTerrainTaskContext::Replay { .. }
                | SparseTerrainTaskContext::BuildingReplay(_)
                | SparseTerrainTaskContext::ReplayRollback
                | SparseTerrainTaskContext::Save
        ) {
            session.saving = false; // 防御性释放旧图任务留下的全局输入冻结门。
        }
        history::retire(&mut state, output.scene_id, (output.context, finished));
        return; // 迟到大作者和候选在同一后台槽释放，不触碰新图会话。
    }
    let mut returned_author = finished.author;
    if !matches!(&output.context, SparseTerrainTaskContext::Replay { .. }) {
        if let Some(author) = returned_author.take() {
            state.author = Some(author); // 原作者或完整回滚后的作者才进入公共槽。
        }
    }
    match (output.context, finished.result) {
        (SparseTerrainTaskContext::BuildingReplay(request), result) => {
            state.building_history_ready = Some((
                request,
                result.and_then(|success| match success {
                    SparseTerrainTaskSuccess::BuildingReplayed(edit) => Ok(edit),
                    _ => Err("稀疏建筑历史完成类型不一致".into()),
                }),
            ));
        }
        (SparseTerrainTaskContext::Load, Ok(SparseTerrainTaskSuccess::Loaded)) => {
            state.load_failed_for_ticket = false;
            editor.status = format!("场景{}稀疏高度作者清单已就绪", output.scene_id);
        }
        (
            SparseTerrainTaskContext::CursorPrefetch { key },
            Ok(SparseTerrainTaskSuccess::CursorPrefetched),
        ) => {
            if state.failed_cursor_prefetch == Some(key) {
                state.failed_cursor_prefetch = None; // 资产修复后的成功结果恢复该块后续正常预取。
            }
        }
        (
            SparseTerrainTaskContext::Brush,
            Ok(SparseTerrainTaskSuccess::Brushed {
                changes,
                dirty_tiles,
                flatten_target_meters,
                tiles,
            }),
        ) => {
            #[cfg(any(test, feature = "validation"))]
            let applied_world_point = state.stroke.pending_world_point.take();
            if state.stroke.flatten_target_meters.is_none() {
                state.stroke.flatten_target_meters = flatten_target_meters; // 首次真实采样成为整笔固定目标。
            }
            if !changes.is_empty() {
                merge_stroke_changes(&mut state.stroke.changes, changes); // 多个 dab 保持一条撤销命令。
                session.mark_sparse_terrain_changed(&mut editor); // 仅标局部块保存责任。
                match live.publish_tiles(&output.scene_id, session.terrain_revision, tiles) {
                    Ok(count) => {
                        state.live_publish_failed = false;
                        #[cfg(any(test, feature = "validation"))]
                        if let Some(point) = applied_world_point {
                            state.stroke.applied_world_point = Some(point);
                        }
                        editor.status = format!(
                            "稀疏地形高度已修改；当前{dirty_tiles}个脏块，已发布{count}个实时 Clipmap 块"
                        );
                    }
                    Err(error) => {
                        state.live_publish_failed = true;
                        editor.status = format!("稀疏地形高度已修改，但实时覆盖发布失败：{error}");
                    }
                }
            }
        }
        (
            SparseTerrainTaskContext::Replay {
                undoing,
                changes,
                target,
                author_revision,
                terrain_revision,
            },
            Ok(SparseTerrainTaskSuccess::Replayed { tiles, rollback }),
        ) => {
            let author = returned_author
                .take()
                .expect("历史候选始终保留唯一私有作者源");
            let top = if undoing {
                session.undo.last()
            } else {
                session.redo.last()
            };
            let matches_top = top.is_some_and(|command| {
                history::command_scope(command) == target.terrain.as_ref()
                    && matches!(command.unscoped(), EditorCommand::SparseTerrainChanged(current) if Arc::ptr_eq(current, &changes))
            });
            if !matches_top
                || !history::target_is_current(&target, &state, &session)
                || session.revision != author_revision
                || session.terrain_revision != terrain_revision
                || !editor.open
                || editor.close_requested
                || editor.new_scene_dialog_open
                || live.scene_id() != Some(&output.scene_id)
                || live.revision() > session.terrain_revision
            {
                let request = HeightRequest::Rollback(author, rollback, tiles);
                state.begin(output.scene_id, SparseTerrainTaskContext::ReplayRollback, (backend.tools().height)(request));
                session.saving = true; // 原页恢复完成前仍禁止作者修改、保存和停放。
                editor.status = "稀疏历史已取消或失效；正在后台恢复原作者页，撤销栈保持原样".into();
                return;
            }
            state.author = Some(author); // 身份完整后才发布恢复后的作者，不暴露失效候选。
            session.saving = false;
            let command = if undoing {
                session.pop_undo()
            } else {
                session.redo.pop()
            }
            .expect("已验证稀疏命令仍是栈顶");
            if undoing {
                session.redo.push(command);
            } else {
                session.undo.push(command);
            }
            session.mark_sparse_terrain_changed(&mut editor); // 恢复也产生新的作者代次和保存责任。
            let action = if undoing { "撤销" } else { "重做" };
            match live.publish_tiles(&output.scene_id, session.terrain_revision, tiles) {
                Ok(count) => {
                    state.live_publish_failed = false;
                    editor.status = format!("已{action}上一笔稀疏地形操作；已发布{count}个实时块");
                }
                Err(error) => {
                    state.live_publish_failed = true;
                    editor.status =
                        format!("已{action}上一笔稀疏地形操作，但实时覆盖发布失败：{error}");
                }
            }
            history::retire(&mut state, output.scene_id.clone(), rollback);
        }
        (
            SparseTerrainTaskContext::ReplayRollback,
            Ok(SparseTerrainTaskSuccess::ReplayRolledBack),
        ) => {
            session.saving = false;
            editor.status = "稀疏历史未执行；原作者页、脏责任和撤销栈已保留".into();
        }
        (SparseTerrainTaskContext::Save, Ok(SparseTerrainTaskSuccess::Saved { dirty_tiles })) => {
            session.saving = false;
            session.sparse_terrain_dirty = false; // 块与清单事务完整成功后才清除责任。
            state.pending_save = false;
            let continuing = needs_scene_retry(&session, handoff.as_deref())
                || session.has_non_sparse_scene_changes() || global.dirty;
            if let Some(report) = report.as_deref_mut() {
                report.finish_sparse(output.ticket, SaveState::Written,
                    format!("已保存{dirty_tiles}个稀疏高度块"), continuing);
            }
            if continuing {
                editor.save_requested = true; // 下一帧继续既有 JSON/地表/全局联合保存。
                editor.status =
                    format!("已保存{dirty_tiles}个稀疏高度块；正在继续保存其余场景作者资源");
            } else {
                session.clear_history(None); // 稀疏源独立保存同样建立新历史基线，下一笔须重新绑定对象。
                editor.dirty = false;
                session.record_successful_save(&editor); // 只有无需后续联合保存时，稀疏块事务才独立提供完整成功回执。
                editor.status = format!("场景{}已保存（{dirty_tiles}个稀疏高度块）", output.scene_id);
            }
        }
        (context, Err(error)) => {
            if matches!(&context, SparseTerrainTaskContext::Load) {
                state.load_failed_for_ticket = true; // 等草稿/资产票据变化后再重试。
            }
            if matches!(&context, SparseTerrainTaskContext::Save) {
                session.saving = false;
                state.pending_save = false;
                session.sparse_terrain_dirty = true; // 保存失败保留明确责任和内存作者值。
                editor.dirty = true;
            }
            if matches!(&context, SparseTerrainTaskContext::Replay { .. }) {
                state.author = returned_author.take(); // 候选构造失败尚未安装，仍是原作者源。
                session.saving = false; // 历史失败保留栈顶但不能永久冻结输入。
            }
            if matches!(&context, SparseTerrainTaskContext::ReplayRollback) {
                session.saving = false;
            }
            if matches!(&context, SparseTerrainTaskContext::Brush) {
                state.stroke.release_requested = true; // 失败 dab 不无限自动重试。
            }
            if let SparseTerrainTaskContext::CursorPrefetch { key } = context {
                state.failed_cursor_prefetch = Some(key); // 同一内容地址坏页只报告一次，移动到其他块仍可继续工作。
                editor.status = format!("稀疏地形光标高度页预取失败：{error}");
            } else {
                editor.status = format!("稀疏地形后台操作失败：{error}");
            }
        }
        _ => {
            editor.status = "稀疏地形后台结果类型不一致，已拒绝采用".into();
        }
    }
}

/// 光标落到未驻留非平地页时启动一次有界 IO；下一帧视口会重新执行真实高度射线命中。
pub(crate) fn prefetch_sparse_terrain_cursor(
    backend: TerrainBackend,
    mut state: ResMut<SparseTerrainAuthoringState>, // 独占作者会话只在任务启动时短暂移入单飞槽。
    session: Res<EditorAuthoringSession>,           // 保存、笔划与光标预取不能并发修改同一作者源。
    editor: Res<SceneEditorState>,
    cursor_hit: Res<SceneCursorHit>,                    // 使用本帧相机系统刚发布的严格场景命中点。
) {
    if !editor.open
        || session.saving
        || state.pending_save
        || state.stroke.active
        || state.task.is_some()
    {
        return; // 作者操作优先，光标预取绝不增加第二个并发任务。
    }
    let Some(draft) = session.draft.as_ref() else {
        return; // 尚无场景草稿时没有稀疏清单身份。
    };
    if editor.tool == crate::types::EditorTool::Vegetation {
        return;
    } // 植被使用正式显示窗口独立驱动的高度页，不依赖已接受鼠标点预取作者块。
    if draft.terrain_manifest().legacy_terrain().kind != SceneTerrainKind::SparseClipmap {
        return; // 旧 GLB 场景继续由真实三角索引命中。
    }
    let Some(point) = cursor_hit.cursor_world.map(|point| draft.terrain_point(point)) else {
        return; // 场景外或视口外光标不读取作者块。
    };
    let Some(author) = state.author.as_ref() else {
        return; // 清单载入或其他单飞任务期间保持当前安全托底。
    };
    if !matches!(
        author.sample_world_height(f64::from(point.x), f64::from(point.z)),
        Ok(None)
    ) {
        return; // 已驻留真实页、隐式平地或非法坐标都不需要 IO。
    }
    let Ok(key) = author.world_sample_tile_key(f64::from(point.x), f64::from(point.z)) else {
        return; // 受检严格命中正常不会进入这个防御分支。
    };
    if state.failed_cursor_prefetch == Some(key) {
        return; // 坏内容地址页在光标离开本块前只尝试一次。
    }
    let Some(author) = state.author.take() else {
        return; // 上方不可变检查后仍保留竞争防御。
    };
    let scene_id = author.scene_id().clone();
    let sample = [f64::from(point.x), f64::from(point.z)];
    let task = (backend.tools().height)(HeightRequest::Prefetch(author, sample));
    state.begin(scene_id, SparseTerrainTaskContext::CursorPrefetch { key }, task); // 失败背压按主块记录。
}

/// 四种雕刻工具只在精确光标、整刷基础页和同修订显示同时就绪后提交一次刷印。
pub(crate) fn apply_sparse_terrain_brush(
    backend: TerrainBackend,
    mouse: Res<ButtonInput<MouseButton>>,
    time: Res<Time<Real>>,
    viewport: Query<&RelativeCursorPosition, With<SceneEditorViewport>>,
    mut state: ResMut<SparseTerrainAuthoringState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut editor: ResMut<SceneEditorState>,
    cursor_hit: Res<SceneCursorHit>,
    ground: Res<VegetationGroundCursor>,
    surface: Option<feathrise_scene::TerrainObjectClipmapGround>,
    live: Option<Res<SparseHeightLiveOverride>>,
    objects_cursor: Option<Res<crate::authoring::terrain_ground::TerrainGroundCursor>>,
    mode: Option<Res<crate::viewport::modes::ViewportModeState>>,
    mut objects_selection: Option<ResMut<crate::ui::terrain_objects::TerrainObjectsEditorState>>,
) {
    let tool = match editor.tool {
        EditorTool::Raise => Some(SparseTerrainBrushKind::Raise),
        EditorTool::Lower => Some(SparseTerrainBrushKind::Lower),
        EditorTool::Smooth => Some(SparseTerrainBrushKind::Smooth),
        EditorTool::Flatten => Some(SparseTerrainBrushKind::Flatten),
        _ => None, // 非高度工具继续由各自作者域处理。
    };
    let objects = session.draft.as_ref().is_some_and(|draft| draft.manifest.terrains.is_some());
    let input_available = !objects || (objects_cursor.as_ref().is_some_and(|cursor| cursor.input_authority().is_some())
        && mode.as_ref().is_none_or(|mode| mode.mode == crate::viewport::modes::ViewportMode::Edit)
        && ground.source_authoring_available());
    let sparse_scene = session.draft.as_ref().is_some_and(|draft| {
        draft.terrain_manifest().is_data_driven()
            && draft.terrain_manifest().terrain.kind == SceneTerrainKind::SparseClipmap
    }) && crate::authoring::terrain_documents::canvas_writable(&session, &editor);
    let hovered = viewport
        .single()
        .is_ok_and(RelativeCursorPosition::cursor_over);
    if editor.close_requested
        || editor.save_requested
        || state.pending_save
        || session.saving
        || !editor.open
        || !sparse_scene
        || !input_available
        || !hovered // 离开视口立即收口；回来时仍按住的旧点必须等待下一次真实按下。
        || (objects && state.stroke.active && state.stroke.input_authority != objects_cursor.as_ref().and_then(|cursor| cursor.input_authority()))
        || tool.is_none()
        || (state.stroke.active && state.stroke.tool != Some(editor.tool))
        || !mouse.pressed(MouseButton::Left)
    {
        state.stroke.release_requested |= state.stroke.active;
    }
    finish_sparse_stroke_if_ready(&mut state, &mut session);
    if objects && session.draft.as_ref().is_some_and(|draft| draft.terrain_manifest().terrain.kind == SceneTerrainKind::SparseClipmap)
        && let Some(selection) = objects_selection.as_mut() {
        selection.brushing = state.stroke.active; // 整笔所有权沿用对象操作互斥门，不能在页任务在途时改姿态或删除源。
    }
    if !editor.open
        || editor.close_requested
        || editor.save_requested
        || state.pending_save
        || session.saving
        || !sparse_scene
        || !input_available
        || tool.is_none()
        || !hovered
    {
        return;
    }
    if mouse.just_pressed(MouseButton::Left) && mouse.pressed(MouseButton::Left) {
        if state.stroke.active {
            state.stroke.release_requested = true;
            return; // 上一笔仍有在途任务时不能清空其差分；本次点击等待下一次重试。
        }
        state.stroke = SparseTerrainStroke {
            active: true,
            tool: Some(editor.tool),
            input_authority: objects_cursor.as_ref().and_then(|cursor| cursor.input_authority()),
            ..default()
        }; // 起笔先记录按压；缺页期间持续按住可在就绪后开始，松手则取消未提交输入。
        if objects && let Some(selection) = objects_selection.as_mut() { selection.brushing = true; }
    }
    if !mouse.pressed(MouseButton::Left)
        || !state.stroke.active
        || state.stroke.release_requested
        || state.task.is_some()
        || state.author.is_none()
    {
        return; // 等待期间不积累旧修订刷印或时间；最新射线由公共单飞光标合并。
    }
    let Some(draft) = session.draft.as_ref() else {
        return;
    };
    let Some(snapshot) = surface.as_ref().zip(live.as_deref())
        .and_then(|(surface, live)| state.current_height_snapshot(&session, live, surface))
    else {
        editor.status = "正在等待当前作者高度正式显示；地形雕刻暂停".into();
        return;
    };
    let hit = if objects {
        let active = draft.terrain_documents.active.as_ref();
        let cursor = objects_cursor.as_deref();
        active.zip(cursor).filter(|(_, cursor)|
            cursor.identity.as_ref().is_some_and(|identity|
                    identity.scene_id == draft.scene_id && identity.revision == session.revision
                        && identity.terrain_revision == session.terrain_revision && identity.tool == editor.tool))
            .and_then(|(active, cursor)| cursor.paint_hit().filter(|hit| hit.terrain == active.definition.id).map(|hit| hit.point))
        // 按住移动只消费同按压新完成的真实作者点；不再要求它等于本帧严格hover，不拿显示保留点落笔。
    } else {
        ground.accepted_sculpt_hit(
            snapshot,
            &draft.scene_id,
            editor.tool,
            session.terrain_revision,
        ).filter(|world| cursor_hit.brush_cursor_world == Some(*world))
    };
    let Some(world_hit) = hit else {
        // 模式浮层和数值输入可在查询完成后撤销视口落点，雕刻必须继续尊重该输入屏障。
        return; // 通用光标即使带有Y=0位置也没有雕刻资格；迟到射线必须重新查询。
    };
    let local_hit = draft.terrain_point(world_hit);
    let kind = tool.expect("上方已验证稀疏高度工具");
    let scale = draft.terrain_documents.active.as_ref()
        .map_or(Vec3::ONE, |active| Vec3::from_array(active.definition.transform.scale));
    let footprint = [scale.x, scale.z];
    let input = SparseTerrainBrushInput {
        kind,
        center_xz: [f64::from(local_hit.x), f64::from(local_hit.z)],
        radius_meters: editor.brush_radius,
        strength: editor.brush_strength,
        speed_meters_per_second: editor.terrain_sculpt_speed / scale.y,
        delta_seconds: time.delta_secs().clamp(0.0, 0.05),
        flatten_target_meters: state
            .stroke
            .flatten_target_meters
            .or_else(|| (kind == SparseTerrainBrushKind::Flatten).then_some(local_hit.y)),
    }; // 压平首笔冻结基础作者三角面的Y，而非零平面或粗显示LOD高度。
    let spec = state
        .author
        .as_ref()
        .expect("上方已确认作者会话空闲")
        .spec();
    let padding = match input.smoothing_sample_steps(spec, footprint) {
        Ok(steps) => Vec2::new(
            (steps[0] as f64 * spec.actual_spacing_meters[0]) as f32,
            (steps[1] as f64 * spec.actual_spacing_meters[1]) as f32,
        ),
        Err(error) => {
            state.stroke.release_requested = true;
            finish_sparse_stroke_if_ready(&mut state, &mut session);
            editor.status = format!("地形雕刻参数无效：{error}");
            return;
        }
    }; // 与后台预取、冻结五点采样共用世界半径步长；平滑halo不能仍只检查一格。
    let extent = Vec2::splat(input.radius_meters) / Vec2::from_array(footprint) + padding;
    match snapshot.request_authoritative_rect(local_hit.xz() - extent, local_hit.xz() + extent) {
        Ok(true) => {
            #[cfg(any(test, feature = "validation"))]
            { state.stroke.pending_world_point = Some(world_hit); }
            start_brush_task(backend.tools().height, &mut state, input, footprint);
        }
        Ok(false) => {
            editor.status = "正在等待完整笔刷范围的基础高度页；地形雕刻暂停".into();
        }
        Err(error) => {
            state.stroke.release_requested = true;
            finish_sparse_stroke_if_ready(&mut state, &mut session);
            editor.status = format!("地形雕刻高度查询失败：{error}");
        } // 超出36页预算或坏页明确失败，不部分雕刻或静默退回平面。
    }
}

/// 顶部保存先发布稀疏块清单；成功后若还有其他作者文件，再恢复原保存请求。
pub(crate) fn start_sparse_terrain_save(
    backend: TerrainBackend,
    mut state: ResMut<SparseTerrainAuthoringState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut editor: ResMut<SceneEditorState>,
    gate: super::resources::SparseBuildingSaveGate,
    environment: crate::authoring::save::EnvironmentSaveInputs,
    documents: Option<Res<crate::ui::scene_documents::SceneDocuments>>,
    handoff: Option<Res<WaterFileHandoff>>,
    deletion: Option<Res<crate::resources::SceneDeletionTask>>,
    mut report: Option<ResMut<crate::authoring::save::SceneSaveReport>>,
) {
    use feathrise_editor_core::save_report::SaveState;
    // 由场景保存统一拒绝回收期间的请求，不能先发布高度首段。
    if editor.save_requested && deletion.as_deref().is_some_and(crate::resources::SceneDeletionTask::busy) { return; }
    // 检查失败时未发出高度任务，票据为零，不能沿用上次同一高度源的写入回执。
    let mut rejected = |session: &EditorAuthoringSession, state, detail: &str| {
        if let (Some(report), Some(draft)) = (report.as_deref_mut(), session.draft.as_ref()) {
            report.start_sparse(draft, documents.as_deref(), session.revision, 0);
            report.finish_sparse(0, state, detail.to_owned(), false);
        }
    };
    if editor.save_requested && state.stroke.active {
        state.stroke.release_requested = true;
        finish_sparse_stroke_if_ready(&mut state, &mut session);
        if state.stroke.active {
            // 保留原请求，让已发出的刷印归还作者源；尚未提交的光标输入随本笔结束。
            editor.status = "等待地形笔划完成后保存…".into();
            return;
        }
    }
    if editor.save_requested && environment.dragging() {
        editor.status = "环境滑块尚未松手；松手后自动继续保存".into();
        return; // 稀疏保存也不能先设置saving，避免下一帧误取消环境拖动。
    }
    if gate
        .building
        .as_deref()
        .is_some_and(|state| state.validation_pending())
        || gate
            .courtyard
            .as_deref()
            .is_some_and(|state| state.save_pending())
    {
        return; // 不抢先冻结仍在作者源借用、目录写入或原成员成组中的建筑/院落操作。
    }
    if editor.save_requested && session.sparse_terrain_dirty {
        // 高度与联合保存共用场景回执。正式交接仍在途时先保留原请求，不能冲掉上一笔待采用行。
        if handoff.as_deref().is_some_and(|gate| gate.blocks_new_save_for(session.draft.as_ref().map(|d| &d.scene_id))) {
            editor.status = WAIT_FOR_HANDOFF.into();
            return;
        }
        match crate::authoring::buildings::save_readiness(
            &session,
            gate.registry.as_deref(),
            gate.building.as_deref(),
            gate.surface.as_deref(),
        ) {
            crate::authoring::buildings::BuildingSaveReadiness::Ready => {}
            crate::authoring::buildings::BuildingSaveReadiness::Waiting(message) => {
                editor.status = message;
                return;
            }
            crate::authoring::buildings::BuildingSaveReadiness::Failed(message) => {
                editor.save_requested = false;
                editor.status = format!("保存未开始：{message}");
                rejected(&session, SaveState::Skipped, &editor.status);
                return;
            }
        }
    }
    if editor.save_requested && session.sparse_terrain_dirty {
        editor.save_requested = false; // 防止同帧旧GLB保存分支取得 SparseClipmap 草稿。
        state.pending_save = true;
        session.saving = true; // 等最后一个 dab 收口期间冻结其他作者输入。
    }
    if !state.pending_save || state.task.is_some() {
        return;
    }
    if state.stroke.active {
        state.stroke.release_requested = true;
        finish_sparse_stroke_if_ready(&mut state, &mut session); // 保存只等待已提交刷印，不补画尚未取得同修订地面的旧输入。
        if state.stroke.active {
            return;
        }
    }
    let Some(author) = state.author.take() else {
        if state.load_failed_for_ticket {
            state.pending_save = false;
            session.saving = false;
            editor.dirty = true;
            editor.status = "稀疏高度清单载入失败，无法安全保存；请修复资产后重新进入场景".into();
            rejected(&session, SaveState::Failed, &editor.status);
            return; // 不把未知磁盘版本当作空白清单覆盖。
        }
        editor.status = "稀疏高度清单尚未载入；就绪后自动继续保存".into();
        return;
    };
    let scene_id = author.scene_id().clone();
    if let (Some(report), Some(draft)) = (report.as_deref_mut(), session.draft.as_ref()) {
        report.start_sparse(draft, documents.as_deref(), session.revision, state.ticket);
    }
    state.begin(scene_id, SparseTerrainTaskContext::Save, (backend.tools().height)(HeightRequest::Save(author)));
    editor.status = "正在后台原子保存稀疏高度块和版本化清单".into();
}

fn start_brush_task(worker: HeightWorker, state: &mut SparseTerrainAuthoringState, input: SparseTerrainBrushInput, footprint: [f32; 2]) {
    let Some(author) = state.author.take() else {
        return; // 调用方只在空闲且整刷同修订基础页就绪时进入，不排队旧修订输入。
    };
    let scene_id = author.scene_id().clone();
    state.begin(scene_id, SparseTerrainTaskContext::Brush, worker(HeightRequest::Brush(author, input, footprint)));
}

fn merge_stroke_changes(
    stroke: &mut BTreeMap<(u64, u64), SparseTerrainHeightChange>,
    changes: Vec<SparseTerrainHeightChange>,
) {
    for change in changes {
        stroke
            .entry((change.x, change.z))
            .and_modify(|existing| existing.after = change.after) // 首次 before 保持不变。
            .or_insert(change);
    }
}

fn finish_sparse_stroke_if_ready(
    state: &mut SparseTerrainAuthoringState,
    session: &mut EditorAuthoringSession,
) {
    if !state.stroke.active || !state.stroke.release_requested || state.task.is_some() {
        return;
    }
    state.stroke.active = false;
    state.stroke.tool = None;
    let changes = std::mem::take(&mut state.stroke.changes)
        .into_values()
        .filter(|change| change.before != change.after)
        .collect::<Vec<_>>();
    if !changes.is_empty() {
        session
            .undo
            .push(EditorCommand::SparseTerrainChanged(Arc::new(changes))); // 一次鼠标按压只形成一条命令，不按刷印预算拆笔。
        session.redo.clear();
    }
    state.stroke.flatten_target_meters = None;
    state.stroke.release_requested = false;
}

#[cfg(test)]
#[path = "object_tests.rs"]
mod object_tests;

#[cfg(test)]
#[path = "input_tests.rs"]
mod input_tests; // 真实稀疏作者槽验证连续输入；不再期待退休有限Mesh的逐刷印文件事务。

#[cfg(test)]
mod tests {
    use super::*; // 直接验证F12生命周期系统对共享实时覆盖的所有权。
    use bevy::ecs::system::RunSystemOnce; // 最小World运行生产系统并应用资源写入。
    use feathrise_scene_content::{SparseHeightSpec, SparseHeightTile}; // 构造一块真实受检的未保存高度快照。

    use crate::authoring::terrain::tests::test_heightfield_draft; // 复用完整场景草稿夹具，仅切换地形类型。

    #[test]
    fn long_raise_stroke_undo_redo_keeps_one_command_and_publishes_complete_tiles() {
        use bevy::tasks::TaskPool;
        IoTaskPool::get_or_init(TaskPool::new);
        AsyncComputeTaskPool::get_or_init(TaskPool::new);
        let (mut world, root) = waiting_sculpt_world(EditorTool::Raise);
        let mut state = world
            .remove_resource::<SparseTerrainAuthoringState>()
            .unwrap();
        for center_xz in [[-16., -16.], [16., -16.], [-16., 16.], [16., 16.]] {
            let brush = state
                .author
                .as_mut()
                .unwrap()
                .apply_brush(SparseTerrainBrushInput {
                    kind: SparseTerrainBrushKind::Raise,
                    center_xz,
                    radius_meters: 24.,
                    strength: 1.,
                    speed_meters_per_second: 20.,
                    delta_seconds: 0.05,
                    flatten_target_meters: None,
                })
                .unwrap(); // 四个合法局部刷印组成同一次按下至松开的完整笔划。
            assert!(brush.changes.len() as u64 <= feathrise_scene_content::MAX_SPARSE_BRUSH_CANDIDATES);
            merge_stroke_changes(&mut state.stroke.changes, brush.changes);
        }
        assert!(state.stroke.changes.len() as u64 > feathrise_scene_content::MAX_SPARSE_BRUSH_CANDIDATES);
        let scene_id = state.author.as_ref().unwrap().scene_id().clone();
        let flat = state.author.as_ref().unwrap().spec().flat_height_code();
        state.stroke.active = true;
        state.stroke.release_requested = true;
        finish_sparse_stroke_if_ready(
            &mut state,
            &mut world.resource_mut::<EditorAuthoringSession>(),
        );
        assert_eq!(world.resource::<EditorAuthoringSession>().undo.len(), 1);
        let EditorCommand::SparseTerrainChanged(original) =
            &world.resource::<EditorAuthoringSession>().undo[0]
        else {
            panic!("整笔抬高应生成一条稀疏历史");
        };
        let original = original.clone(); // 启动与完成阶段都共享同一命令，不扫描差分比较栈顶。
        world.insert_resource(state);
        world.insert_resource(GlobalEnvironmentAuthoringState::default());
        let mut live = SparseHeightLiveOverride::default();
        live.retarget(Some(scene_id.clone()), 0);
        world.insert_resource(live);

        for undoing in [true, false] {
            world.resource_mut::<SceneEditorState>().undo_requested = undoing;
            world.resource_mut::<SceneEditorState>().redo_requested = !undoing;
            world
                .run_system_once(apply_sparse_terrain_undo_redo)
                .unwrap();
            assert!(world.resource::<EditorAuthoringSession>().saving);
            assert_eq!(
                world.resource::<EditorAuthoringSession>().undo.len(),
                usize::from(undoing)
            );
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while world
                .resource::<SparseTerrainAuthoringState>()
                .task
                .is_some()
            {
                world.run_system_once(poll_sparse_terrain_task).unwrap();
                assert!(
                    std::time::Instant::now() < deadline,
                    "整笔历史后台任务应完成"
                );
                std::thread::sleep(std::time::Duration::from_millis(1)); // 仅测试轮询，生产系统不阻塞等待。
            }
            let session = world.resource::<EditorAuthoringSession>();
            assert!(!session.saving);
            assert_eq!(session.undo.len(), usize::from(!undoing));
            assert_eq!(session.redo.len(), usize::from(undoing));
            let history = if undoing {
                session.redo.last()
            } else {
                session.undo.last()
            };
            let Some(EditorCommand::SparseTerrainChanged(changes)) = history else {
                panic!("撤销与重做必须保留同一条完整笔划");
            };
            assert!(Arc::ptr_eq(changes, &original));
            let author = world
                .resource::<SparseTerrainAuthoringState>()
                .author
                .as_ref()
                .unwrap();
            assert!(changes.iter().all(|change| {
                author.sample_grid_encoded(change.x, change.z).unwrap()
                    == Some(if undoing { flat } else { change.after })
            }));
            let live = world.resource::<SparseHeightLiveOverride>();
            assert_eq!(live.scene_id(), Some(&scene_id));
            assert_eq!(live.revision(), session.terrain_revision);
            assert_eq!(
                live.tile_count(),
                author.tile_snapshots_for_changes(changes).unwrap().len()
            );
        }
        drop(world);
        std::fs::remove_dir_all(root).unwrap(); // 只删除本测试创建的临时场景。
    }

    fn waiting_sculpt_world(tool: EditorTool) -> (World, std::path::PathBuf) {
        let (root, scene_id) = feathrise_editor_terrain::test_support::test_scene(); // 独占临时场景，不触碰作者资产。
        let author = SparseTerrainAuthorSession::load(&root, &scene_id).unwrap();
        let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
        draft.scene_id = scene_id.clone();
        draft.manifest.id = scene_id.clone();
        draft.manifest.terrain.kind = SceneTerrainKind::SparseClipmap;
        draft.manifest.terrain.glb_path.clear();
        draft.terrain_mesh = None;
        draft.terrain_editing_index = None;
        let mut editor = SceneEditorState::default();
        editor.open = true;
        editor.tool = tool;
        let mut mouse = ButtonInput::<MouseButton>::default();
        mouse.press(MouseButton::Left);
        let mut world = World::new();
        world.insert_resource(mouse);
        world.insert_resource(Time::<Real>::default());
        world.insert_resource(editor);
        world.insert_resource(SceneCursorHit { brush_cursor_world: Some(Vec3::ZERO), ..Default::default() }); // 模拟旧通用光标的零平面托底。
        world.insert_resource(VegetationGroundCursor::default());
        world.insert_resource(EditorAuthoringSession {
            draft: Some(draft),
            ..default()
        });
        world.insert_resource(SparseTerrainAuthoringState {
            desired_scene_id: Some(scene_id),
            author: Some(author),
            ..default()
        });
        world.spawn((
            SceneEditorViewport,
            RelativeCursorPosition {
                cursor_over: true,
                normalized: Some(Vec2::splat(0.5)),
            },
        ));
        (world, root)
    }

    fn first_brush_world(delta_seconds: f32) -> (World, std::path::PathBuf, SceneId) {
        use bevy::tasks::TaskPool;
        IoTaskPool::get_or_init(TaskPool::new);
        AsyncComputeTaskPool::get_or_init(TaskPool::new);
        let (mut world, root) = waiting_sculpt_world(EditorTool::Raise);
        let map = world.resource_scope(|world, mut session: Mut<EditorAuthoringSession>| {
            session.confirm_history_start(world.resource::<SceneEditorState>());
            assert!(session.undo.saved_start());
            session.draft.as_ref().unwrap().scene_id.clone()
        });
        let mut live = SparseHeightLiveOverride::default();
        live.retarget(Some(map.clone()), 0);
        world.insert_resource(live);
        world.run_system_once(apply_sparse_terrain_brush).unwrap();
        let mut state = world.resource_mut::<SparseTerrainAuthoringState>();
        assert!(state.stroke.active && state.task.is_none());
        // 用生产刷印后台任务固定首枚结果的采用时机，模拟按住左键时请求保存。
        start_brush_task(feathrise_editor_terrain::TERRAIN_TOOLS.height, &mut state, SparseTerrainBrushInput {
            kind: SparseTerrainBrushKind::Raise,
            center_xz: [0.0; 2],
            radius_meters: 0.5,
            strength: 1.0,
            speed_meters_per_second: 20.0,
            delta_seconds,
            flatten_target_meters: None,
        }, [1.0; 2]);
        assert!(!world.resource::<EditorAuthoringSession>().sparse_terrain_dirty);
        (world, root, map)
    }

    fn finish_task(world: &mut World) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while world.resource::<SparseTerrainAuthoringState>().task.is_some() {
            assert!(std::time::Instant::now() < deadline);
            world.run_system_once(poll_sparse_terrain_task).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn saving_during_the_first_legacy_brush_drains_it_before_publishing() {
        use crate::{
            authoring::{DraftSaveTask, GlobalEnvironmentSaveTask, start_global_environment_save},
            resources::SceneDeletionTask,
        };
        for (delta_seconds, expected_height, retry) in [(0.05, 1.0, false), (0.0, 0.0, false), (0.05, 1.0, true)] {
            let (mut world, root, map) = first_brush_world(delta_seconds);
            let height_path = root.join(feathrise_scene_content::sparse_height_manifest_asset_path(&map));
            let baseline = std::fs::read(&height_path).unwrap();
            let mut global = GlobalEnvironmentAuthoringState::default();
            global.dirty = true;
            global.draft.schema_version = 0; // 若旧入口抢走保存请求，也不会写入真实工程的全局环境。
            assert!(global.draft.validate().is_err());
            world.insert_resource(global);
            world.insert_resource(feathrise_editor_scene_io::SCENE_IO);
            world.init_resource::<DraftSaveTask>();
            world.init_resource::<GlobalEnvironmentSaveTask>();
            world.init_resource::<SceneDeletionTask>();

            world.resource_mut::<SceneEditorState>().save_requested = true;
            world.run_system_once(start_sparse_terrain_save).unwrap();
            world.run_system_once(start_global_environment_save).unwrap();
            assert!(world.resource::<SceneEditorState>().save_requested);
            assert!(world.resource::<SparseTerrainAuthoringState>().stroke.release_requested);
            assert_eq!(std::fs::read(&height_path).unwrap(), baseline);
            world.resource_mut::<GlobalEnvironmentAuthoringState>().dirty = false;
            finish_task(&mut world);
            if retry {
                let mut gate = WaterFileHandoff::default();
                gate.mark_placement_unresolved(map.clone(), "摆放采用失败".into());
                world.insert_resource(gate);
                world.init_resource::<crate::authoring::save::SceneSaveReport>();
                world.resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap().manifest.terrain.height_path =
                    Some(feathrise_scene_content::sparse_height_manifest_asset_path(&map));
            }
            world.run_system_once(start_sparse_terrain_save).unwrap();
            assert!(!world.resource::<SparseTerrainAuthoringState>().stroke.active);
            let session = world.resource::<EditorAuthoringSession>();
            if expected_height > 0.0 {
                assert!(!world.resource::<SceneEditorState>().save_requested);
                assert_eq!(session.undo.len(), 1);
                assert!(session.saving);
                finish_task(&mut world);
                let session = world.resource::<EditorAuthoringSession>();
                assert_eq!(session.successful_save_sequence, u64::from(!retry));
                assert_eq!(session.undo.saved_start(), !retry);
                if retry {
                    // 高度确已落盘，但正式摆放仍未采用。保留场景重试请求和历史，不能提前确认完整成功。
                    let editor = world.resource::<SceneEditorState>();
                    assert!(editor.save_requested && editor.dirty && !session.sparse_terrain_dirty);
                    assert_eq!(session.undo.len(), 1);
                    let (_, rows) = world.resource::<crate::authoring::save::SceneSaveReport>().scene_files().unwrap();
                    assert_eq!(rows[0].state, feathrise_editor_core::save_report::SaveState::Written);
                    assert!(rows[0].path.ends_with(feathrise_scene_content::sparse_height_manifest_asset_path(&map)));
                }
            } else {
                assert!(!session.saving && session.undo.is_empty());
                assert!(world.resource::<SceneEditorState>().save_requested);
                assert_eq!(std::fs::read(&height_path).unwrap(), baseline);
            }
            let mut reopened = SparseTerrainAuthorSession::load(&root, &map).unwrap();
            reopened.prefetch_world_sample_tiles(0.0, 0.0).unwrap();
            let persisted = reopened.sample_world_height(0.0, 0.0).unwrap().unwrap();
            assert!((persisted - expected_height).abs() < 0.002);
            drop(world);
            std::fs::remove_dir_all(root).unwrap(); // 只删除本测试独占创建的临时根。
        }
    }

    #[test]
    fn sparse_manifest_conflict_and_late_save_only_revoke_same_scene_history_start() {
        enum Case { Conflict, LateSame, LateOther }
        for case in [Case::Conflict, Case::LateSame, Case::LateOther] {
            let (mut world, root, map) = first_brush_world(0.05);
            world.init_resource::<GlobalEnvironmentAuthoringState>();
            finish_task(&mut world);
            let path = root.join(feathrise_scene_content::sparse_height_manifest_asset_path(&map));
            let mut baseline = std::fs::read(&path).unwrap();
            if matches!(case, Case::Conflict) {
                baseline.push(b'\n'); // 仍是有效清单，实际保存必须识别加载后的外改并保护原件。
                std::fs::write(&path, &baseline).unwrap();
            }
            world.resource_mut::<SceneEditorState>().save_requested = true;
            world.run_system_once(start_sparse_terrain_save).unwrap();
            let session = world.resource::<EditorAuthoringSession>();
            assert!(session.saving && session.undo.saved_start());
            assert_eq!(session.undo.len(), 1);
            if !matches!(case, Case::Conflict) {
                // 保留真实后台写盘，只让主线程在采用前换代。
                let mut state = world.resource_mut::<SparseTerrainAuthoringState>();
                state.ticket = state.ticket.wrapping_add(1);
                if matches!(case, Case::LateOther) {
                    let draft = test_heightfield_draft(Arc::new(vec![0; 121]));
                    assert_ne!(draft.scene_id, map);
                    state.desired_scene_id = Some(draft.scene_id.clone());
                    let mut other = EditorAuthoringSession { draft: Some(draft), ..default() };
                    let editor = SceneEditorState::default();
                    other.confirm_history_start(&editor);
                    assert!(other.undo.saved_start());
                    world.insert_resource(other);
                    world.insert_resource(editor);
                }
            }
            finish_task(&mut world);
            let session = world.resource::<EditorAuthoringSession>();
            let editor = world.resource::<SceneEditorState>();
            let other = matches!(case, Case::LateOther);
            assert_eq!(session.successful_save_sequence, 0);
            assert!(!session.saving);
            assert_eq!(session.undo.saved_start(), other);
            assert_eq!(session.undo.len(), if other { 0 } else { 1 });
            assert_eq!(session.sparse_terrain_dirty, !other);
            assert_eq!(editor.dirty, !other);
            let persisted = std::fs::read(&path).unwrap();
            if matches!(case, Case::Conflict) {
                assert!(editor.status.contains("版本冲突"), "{}", editor.status);
                assert_eq!(persisted, baseline);
                assert!(world.resource::<SparseTerrainAuthoringState>().author.is_some());
            } else {
                assert_ne!(persisted, baseline); // 迟到的成功结果已改旧图磁盘，但不能冒充当前保存回执。
            }
            drop(world);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn locked_or_hidden_legacy_sparse_canvas_does_not_begin_a_brush() {
        for hidden in [false, true] {
            let (mut world, root) = waiting_sculpt_world(EditorTool::Raise);
            {
                let mut editor = world.resource_mut::<SceneEditorState>();
                let id = feathrise_scene_content::TerrainId::legacy();
                if hidden {
                    Arc::make_mut(&mut editor.terrain_hidden).insert(id);
                } else {
                    editor.terrain_locked.insert(id);
                }
            }
            world.run_system_once(apply_sparse_terrain_brush).unwrap();
            let state = world.resource::<SparseTerrainAuthoringState>();
            assert!(!state.stroke.active);
            assert!(state.task.is_none());
            assert!(!state.author.as_ref().unwrap().is_dirty());
            drop(world);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn sculpt_waiting_for_display_never_uses_zero_plane_and_release_does_not_paint() {
        for tool in [
            EditorTool::Raise,
            EditorTool::Lower,
            EditorTool::Smooth,
            EditorTool::Flatten,
        ] {
            let (mut world, root) = waiting_sculpt_world(tool);
            world.run_system_once(apply_sparse_terrain_brush).unwrap();
            assert!(
                world
                    .resource::<SparseTerrainAuthoringState>()
                    .stroke
                    .active
            );
            world.resource_mut::<ButtonInput<MouseButton>>().clear();
            world.run_system_once(apply_sparse_terrain_brush).unwrap(); // 持续按住仍在等待，不启动刷印。
            let state = world.resource::<SparseTerrainAuthoringState>();
            assert!(state.task.is_none());
            assert!(!state.author.as_ref().unwrap().is_dirty());
            assert!(state.stroke.changes.is_empty());
            world
                .resource_mut::<ButtonInput<MouseButton>>()
                .release(MouseButton::Left);
            world.run_system_once(apply_sparse_terrain_brush).unwrap();
            assert!(
                !world
                    .resource::<SparseTerrainAuthoringState>()
                    .stroke
                    .active
            );
            assert!(world.resource::<EditorAuthoringSession>().undo.is_empty());
            assert_eq!(
                world.resource::<EditorAuthoringSession>().terrain_revision,
                0
            );
            drop(world);
            std::fs::remove_dir_all(root).unwrap(); // 只删除本测试独占创建的临时根。
        }
    }

    #[test]
    fn switching_sculpt_tool_cancels_the_waiting_stroke_and_requires_a_new_press() {
        let (mut world, root) = waiting_sculpt_world(EditorTool::Raise);
        world.run_system_once(apply_sparse_terrain_brush).unwrap();
        world.resource_mut::<ButtonInput<MouseButton>>().clear();
        world.resource_mut::<SceneEditorState>().tool = EditorTool::Lower;
        world.run_system_once(apply_sparse_terrain_brush).unwrap();
        assert!(
            !world
                .resource::<SparseTerrainAuthoringState>()
                .stroke
                .active
        );
        assert!(
            world
                .resource::<SparseTerrainAuthoringState>()
                .task
                .is_none()
        );
        world
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        world.resource_mut::<ButtonInput<MouseButton>>().clear();
        world
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        world.run_system_once(apply_sparse_terrain_brush).unwrap();
        assert_eq!(
            world.resource::<SparseTerrainAuthoringState>().stroke.tool,
            Some(EditorTool::Lower)
        );
        assert!(
            world
                .resource::<SparseTerrainAuthoringState>()
                .stroke
                .active
        );
        drop(world);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn closing_f12_keeps_sparse_height_override_until_the_draft_changes() {
        let scene_id = SceneId::parse("MAP-sparse-close-session").unwrap();
        let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
        draft.scene_id = scene_id.clone();
        draft.manifest.id = scene_id.clone();
        draft.manifest.terrain.kind = SceneTerrainKind::SparseClipmap;
        draft.manifest.terrain.glb_path.clear();
        draft.manifest.terrain.height_path = Some(
            "scenes/MAP-sparse-close-session/terrain/height_tiles.scene_height_manifest.json".into(),
        );
        let revision = 9;
        let spec =
            SparseHeightSpec::new([-32.0, -32.0], [32.0, 32.0], 0.125, -80.0, 160.0).unwrap();
        let tile =
            Arc::new(SparseHeightTile::blank(&spec, SparseHeightTileKey { x: 0, z: 0 }).unwrap());
        let retired_tile = Arc::downgrade(&tile);
        let mut live = SparseHeightLiveOverride::default();
        live.retarget(Some(scene_id.clone()), revision);
        live.publish_tiles(&scene_id, revision, [tile]).unwrap();
        let state = SparseTerrainAuthoringState {
            desired_scene_id: Some(scene_id.clone()),
            load_failed_for_ticket: true, // 测试只核对生命周期，不启动文件IO任务。
            ..default()
        };
        let mut editor = SceneEditorState::default();
        editor.open = false; // 复现用户从编辑器返回玩法、但没有保存的状态。
        let session = EditorAuthoringSession {
            draft: Some(draft),
            terrain_revision: revision,
            sparse_terrain_dirty: true,
            ..default()
        };
        let mut world = World::new();
        world.insert_resource(state);
        world.insert_resource(editor);
        world.insert_resource(session);
        world.insert_resource(live);
        world.init_resource::<crate::authoring::AuthoringRetirement>();

        world
            .run_system_once(sync_sparse_terrain_authoring)
            .expect("关闭F12后的作者生命周期同步应成功");

        let live = world.resource::<SparseHeightLiveOverride>();
        assert_eq!(live.scene_id(), Some(&scene_id));
        assert_eq!(live.revision(), revision);
        assert_eq!(live.tile_count(), 1); // 游戏继续取得同一未保存块，画面和碰撞不会回退磁盘版。

        world.resource_mut::<EditorAuthoringSession>().draft = None; // 模拟切换场景或草稿真正失效。
        world
            .run_system_once(sync_sparse_terrain_authoring)
            .expect("草稿失效后的覆盖清理应成功");
        let live = world.resource::<SparseHeightLiveOverride>();
        assert!(live.scene_id().is_none());
        assert_eq!(live.tile_count(), 0); // 旧图强引用不能跨场景残留。
        assert!(retired_tile.upgrade().is_some(), "旧覆盖及完整持久索引交给既有后台回收槽，不在清图帧析构");
    }
}
