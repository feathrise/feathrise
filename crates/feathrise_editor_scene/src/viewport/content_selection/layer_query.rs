//! 在共享不可变作者数据上计算跨类型命中；大场景角色搜索不进入点击帧。

use super::layers::*; // 完整请求与结果身份。
use super::subscenes::Progress;
use feathrise_editor_surface_model::vegetation::VegetationCompiler;
use crate::authoring::{EditorAuthoringSession, layer_categories};
use crate::game_authoring::scene_interaction::SceneInteractionState; // 外部作者层选择端口。
use crate::resources::SceneEditorState; // 全局编辑生命周期门。
use crate::ui::scene_layers::LayerCategoryVisibility;
use crate::viewport::modes::{SelectionFilter, ViewportModeState}; // 唯一模式及筛选。
use bevy::{
    prelude::*,
    tasks::futures::check_ready,
}; // 有界后台与非阻塞轮询。
use feathrise_editor_scene_queries::layer_query::{LayerQuery, PickBatch, PickGround, PickTicket};
use feathrise_scene::ClipmapGroundHit;

/// 排队、画布续接、结果发布与正式确认复用整次点击的凭据，空命中也不能跳过。
pub(super) fn current_pick(identity: &Identity, ticket: &PickTicket, session: &EditorAuthoringSession,
    editor: &SceneEditorState, ground: &PickGround, placements: &super::placement::PickPlacements) -> bool {
    let Some(draft) = session.draft.as_ref() else { return false; };
    draft.scene_id == identity.scene_id && draft.manifest.id == draft.scene_id
        && ticket.placements.as_ref().is_none_or(|stamp| *stamp == placements.stamp())
        && ground.current(ticket, &draft.manifest,
            draft.terrain_ground.as_deref().filter(|snapshot| snapshot.revision == session.terrain_revision),
            &editor.terrain_hidden)
}

fn identity(
    session: &EditorAuthoringSession,
    domain: &SceneInteractionState,
    ticket: u64,
    filter: SelectionFilter,
) -> Option<Identity> {
    // 快照仅含常数元数据。
    let draft = session.draft.as_ref()?; // 无草稿不能选择。
    Some(Identity {
        scene_id: draft.scene_id.clone(),
        revision: session.revision,
        placement_derived_pose_revision: session.placement_derived_pose_revision,
        domain_hash: draft.adopted_domain_hash().to_owned(),
        generation: domain.observed_generation,
        ticket,
        filter,
    }) // 同图重新进入仍换代。
}

pub(crate) fn poll_layer_candidates(
    mut editor: ResMut<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    domain: Res<SceneInteractionState>,
    modes: Res<ViewportModeState>,
    mesh_edit: Option<Res<crate::authoring::mesh_edit::MeshEditState>>,
    mut state: ResMut<LayerCandidateState>,
    mut selection_locked: Local<bool>, // 停用视口拾取时淘汰旧票据，场景树仍可发布正式选择。
    mut locked_scene: Local<Option<feathrise_scene_content::SceneId>>, // confirm_terrain没有候选身份时，也不能把primary选中项带到另一场景。
    mut vegetation_visibility_revision: Local<u64>,
    category_visibility: Option<Res<LayerCategoryVisibility>>,
    mut previous_category_visibility: Local<Option<([bool; 2], [u64; 2], bool)>>,
    multi_selection: Option<Res<crate::viewport::multi_select::PlacementSelectionSet>>,
    subscenes: super::subscenes::PickInputs,
    mut terrains: Option<ResMut<crate::ui::terrain_objects::TerrainObjectsEditorState>>,
    documents: Option<Res<crate::authoring::terrain_documents::TerrainDocumentTask>>,
    (compiler, query, ground, placements): (Option<Res<VegetationCompiler>>, Res<LayerQuery>, PickGround, super::placement::PickPlacements),
) {
    // 唯一single-flight调度出口。
    let filter = modes.selection_filter(&editor); // 保留选择时使用的类别身份。
    let visible_revision = editor.vegetation_visibility.revision();
    let visible_categories = session.draft.as_ref().map_or([true; 2], |draft| {
        [false, true].map(|vegetation| layer_categories::preview_visible(draft, category_visibility.as_deref(), vegetation))
    });
    let subscenes_hidden = session.draft.as_ref().is_some_and(|draft|
        category_visibility.as_deref().is_some_and(|eyes| eyes.subscenes_hidden(&draft.scene_id)));
    let eye_revisions = category_visibility.as_deref().map_or([0; 2], |eyes| [eyes.water_revision(), eyes.surface_revision()]);
    let visible_state = (visible_categories, eye_revisions, subscenes_hidden);
    let category_changed = previous_category_visibility.replace(visible_state).is_some_and(|old| old != visible_state);
    if *vegetation_visibility_revision != visible_revision || category_changed {
        *vegetation_visibility_revision = visible_revision;
        state.freeze_selection();
        state.discard_candidates();
    } // 眼睛变化立即撤销尚未确认的命中，保留正式的场景树选择。
    let ready = state.task.as_mut().and_then(check_ready).or_else(|| {
        // 复核和新输入共用唯一请求槽。新点击直接覆盖旧结果，无需额外的等待队列。
        let candidates = state.request.as_mut()?.subscenes.deferred.take()?;
        let request = state.request.take()?;
        Some((request.identity.clone(), request, candidates))
    }); // 关闭也回收完成任务。
    let ready_identity = ready.as_ref().and_then(|_| state.task_identity.take());
    if ready.is_some() {
        state.task = None;
    } // 只在任务真实完成后释放槽。
    let available = editor.open
        && !editor.close_requested
        && !editor.new_scene_dialog_open
        && session.draft.is_some();
    let editing_terrain = modes.mode == crate::viewport::modes::ViewportMode::Edit
        && matches!(state.selected, Some(LayerTarget::TerrainObject(_)));
    if available && (!modes.selection_allowed(&editor) || mesh_edit.as_ref().is_some_and(|state| state.active())) {
        if !*selection_locked {
            state.freeze_selection();
            *locked_scene = session.draft.as_ref().map(|draft| draft.scene_id.clone());
        }
        *selection_locked = true;
        let terrain_removed = editing_terrain && !session.draft.as_ref().is_some_and(|draft| {
            if let Some(objects) = &draft.manifest.terrains {
                state.selected_author_index.and_then(|index| objects.get(index))
                    .is_some_and(|object| matches!(state.selected.as_ref(), Some(LayerTarget::TerrainObject(id)) if id == object.id.as_str()))
            } else {
                state.selected_author_index == Some(0) && !draft.manifest.terrain.is_empty()
                    && matches!(state.selected.as_ref(), Some(LayerTarget::TerrainObject(id)) if id == feathrise_scene_content::TerrainId::legacy().as_str())
            }
        });
        let scene_changed = session.draft.as_ref().is_none_or(|draft| locked_scene.as_ref() != Some(&draft.scene_id));
        if scene_changed {
            *locked_scene = session.draft.as_ref().map(|draft| draft.scene_id.clone());
        }
        if terrain_removed || scene_changed || state.identity.as_ref().is_some_and(|old| {
            session.draft.as_ref().is_none_or(|draft| old.scene_id != draft.scene_id)
                || editor.selected_scene_id.as_ref() != Some(&old.scene_id)
                || old.generation != domain.observed_generation
        }) {
            state.clear(); // 切换场景或角色会话换代仍淘汰旧身份，不能把选择锁延续到另一个场景。
        } else {
            if editing_terrain && let Some(old) = state.identity.as_mut() {
                old.revision = session.revision; // 只更新已确认网格的版本；回到选择模式后也不因连续雕刻丢失属性目标。
            }
            state.invalidate_derived_pose(&session, domain.observed_generation, filter);
        }
        return; // 停用拾取仍保留有效的正式选择，迟到的视口查询不得抢回场景树目标。
    }
    *selection_locked = false;
    *locked_scene = None;
    if multi_selection.as_ref().is_some_and(|selection| selection.box_busy()) {
        state.freeze_selection(); return; // 拖框期间旧单击（含空命中）不得改变现有选集。
    }
    if !available {
        if state.identity.is_some() || state.request.is_some() || state.waiting_canvas.is_some() || state.selected.is_some() {
            state.clear();
        }
        return;
    } // 保留在途句柄但淘汰资格。
    state.invalidate_derived_pose(&session, domain.observed_generation, filter);
    let waiting_identity = state.waiting_canvas.as_ref().and_then(|_| identity(&session, &domain, state.ticket, filter));
    if let Some(wait) = state.waiting_canvas.as_mut() {
        let valid = waiting_identity.as_ref() == Some(&wait.request.identity)
            && wait.request.hit_terrain.as_ref().is_some_and(|(id, index)| terrains.as_ref().is_some_and(|terrain|
                terrain.selected.as_ref() == Some(id) && terrain.selected_index == Some(*index)))
            && current_pick(&wait.request.identity, &wait.request.pick_ticket(), &session, &editor, &ground, &placements);
        let loading = documents.as_ref().is_some_and(|documents|
            wait.request.hit_terrain.as_ref().is_some_and(|(id, index)| documents.loading_for(
                &wait.request.identity.scene_id, id, *index, wait.request.identity.revision)));
        if !valid || (wait.observed_loading && !loading) {
            state.waiting_canvas = None; // 切换场景、换目标、失败或作者换代永久取消，不能在未来载入时复活。
        } else { wait.observed_loading |= loading; }
    }
    if state.identity.as_ref().is_some_and(|old| {
        identity(&session, &domain, old.ticket, filter).as_ref() != Some(old)
    }) {
        let pending = state.request.take().filter(|request| {
            identity(&session, &domain, request.ticket, filter).as_ref()
                == Some(&request.identity)
        }); // 保留切换后刚点下的有效请求。
        state.clear();
        if let Some(mut request) = pending {
            request.ticket = state.ticket;
            request.identity.ticket = state.ticket;
            state.request = Some(request);
        } // 新取消票据仍保证唯一性。
    } // 切换场景、修订、筛选变化清理旧候选。
    if let Some((mut key, mut request, candidates)) = ready {
        if let Some(rebound) = ready_identity {
            let mut comparable = key.clone(); comparable.revision = rebound.revision;
            if comparable == rebound { key = rebound; request.identity = key.clone(); }
        } // 只有正式画布采用的显式修订转接可以继续；旧worker仍必须真实完成才归还槽位。
        // 只发布完整结果。
        let ticket = request.pick_ticket();
        if identity(&session, &domain, state.ticket, filter).as_ref() == Some(&key)
            && current_pick(&key, &ticket, &session, &editor, &ground, &placements) {
            // 空命中同样可能来自已退役批次，完整复核前不能清除原选择或触发切换画布。
            match subscenes.review(&key.scene_id, &mut request.subscenes) {
                Progress::Stale => return,
                Progress::More => {
                    request.subscenes.deferred = Some(candidates);
                    state.request = Some(request);
                    return;
                }
                Progress::Current => {}
            }
            if let Some(reason) = request.incomplete {
                // 冷页或失败不能公布半套候选，也不能对冻结的旧页无限重试。
                editor.status = match reason {
                    ClipmapGroundHit::WaitingForHeight => "地面高度尚未就绪，请稍后重新点选",
                    _ => "地面查询失败，已保留当前选择",
                }.into();
                return;
            }
            let active = session.draft.as_ref().and_then(|draft| draft.terrain_documents.active.as_ref())
                .map(|active| &active.definition.id);
            if super::layer_canvas::needs_author_canvas(filter)
                && let Some((id, index)) = request.hit_terrain.as_ref()
                && (request.canvas_terrain.as_ref() != Some(id) || active != Some(id)) {
                if active == Some(id) && !session.draft.as_ref().unwrap().terrain_documents.loading {
                    state.request = Some(request); // 旧画布完成期间的新点击，用刚完成的画布重采样同一射线。
                } else if let Some(terrains) = terrains.as_mut() {
                    terrains.selected = Some(id.clone()); terrains.selected_index = Some(*index);
                    state.waiting_canvas = Some(CanvasWait { request, observed_loading: false });
                    editor.status = "正在载入所点网格作者画布，完成后继续选择最上层".into();
                }
                return; // 不提前公布只有网格的半套候选，整次点击只确认最终最上层一次。
            }
            if super::layer_canvas::needs_author_canvas(filter) && request.canvas_terrain.as_ref() != active {
                state.request = Some(request); return;
            }
            // 所有身份与最新点击一致才采用。
            let repeat = !request.additive && state
                .pixel
                .is_some_and(|p| p.distance_squared(request.pixel) <= 36.0)
                && state.candidate_canvas.as_deref() == request.canvas_definition.as_deref()
                && state.candidate_water_canvas.as_deref() == request.water_canvas_definition.as_deref()
                && state
                    .candidates
                    .iter()
                    .map(|c| &c.target)
                    .eq(candidates.iter().map(|c| &c.target)); // 同点稳定候选顺序才能轮选。
            let index = if repeat && !candidates.is_empty() {
                (state.index + 1) % candidates.len()
            } else {
                0
            }; // 新点默认第一项。
            if let Some(LayerTarget::Placement(id)) = candidates.get(index).map(|item| &item.target)
                && !placements.current(&key.scene_id, id, request.placement_hits.get(id)) {
                return; // 后台期间同 ID 的 World 已换代，不能发布旧网格或抢走原选择。
            }
            state.pixel = Some(request.pixel); // 下一次同点检测。
            state.identity = Some(key); // 与结果原子采用。
            state.candidate_ticket = Some(ticket);
            state.candidate_canvas = request.canvas_definition;
            state.candidate_water_canvas = request.water_canvas_definition;
            state.candidates = candidates; // UI下一次只构建八行。
            state.placement_hits = request.placement_hits; // 采用相同票据的场景树网格身份。
            state.additive = request.additive;
            state.page = index / 8; // 卡片直接显示待确认项所在页，正式行仅在成功后发布。
            state.hover = None; // 清除旧菜单悬停。
            state.hover_author_index = None;
            state.apply_candidate_index = state.candidates.get(index).map(|_| index);
            state.apply = state.candidates.get(index).map(|c| c.target.clone()); // 正式选择交给唯一应用系统。
            if state.apply.is_none() {
                state.clear_objects = true; // 空落点也在完整结果采用后统一清除旧对象覆盖。
            } // 确认目标留给apply原子清理；两条Tasks链之间若先贴地，旧空命中仍可安全取消。
            state.ui_revision = state.ui_revision.wrapping_add(1); // 列表完整变化后再更新显示。
        }
    }
    if state.task.is_some() {
        return;
    } // 不通过drop假装取消CPU任务。
    let Some(mut request) = state.request.take() else {
        return;
    }; // 没有新输入就不做计算。
    let Some(key) = identity(&session, &domain, request.ticket, filter) else {
        return;
    }; // 冻结实际草稿身份。
    if key != request.identity || !current_pick(&key, &request.pick_ticket(), &session, &editor, &ground, &placements) {
        return;
    } // 等待期间切换场景/换代的点击失败关闭。
    // Clipmap 后台命中不走 Bevy 的可见性过滤，隐藏时不采集子场景来源。
    if !subscenes_hidden && matches!(filter, SelectionFilter::All | SelectionFilter::Placements) {
        match subscenes.capture(&key.scene_id, &mut request.subscenes) {
            Progress::Stale => return,
            Progress::More => { state.request = Some(request); return; }
            Progress::Current => {}
        }
    }
    let draft = session.draft.as_ref().expect("身份已校验草稿"); // 与key来自同一借用。
    if matches!(
        filter,
        SelectionFilter::All | SelectionFilter::Gameplay
    ) && !request.gameplay.capture_batch(&draft.portals.portals, draft.boundaries.as_ref())
    {
        state.request = Some(request); // 每帧有界捕获，身份变化会整批丢弃；等待时不发布半套结果。
        return;
    }
    let canvas = super::layer_canvas::capture(draft, visible_categories[1], category_visibility.as_deref());
    let hidden_vegetation = editor.vegetation_visibility.hidden_in(&key.scene_id, canvas.terrain.as_ref()).cloned();
    request.canvas_terrain = canvas.terrain.clone();
    request.canvas_definition = draft.terrain_documents.active.as_ref().map(|active| active.definition.clone());
    let asset = domain.snapshot_for(draft).cloned(); // 文档和空间索引均为Arc，并与当前场景完整身份一致。
    if draft.domain.is_some() && asset.is_none() {
        state.request = Some(request);
        return; // 新文档尚未发布交互快照时等待，不能把旧域内容绑定到新请求身份。
    }
    state.task_identity = Some(key.clone());
    let compiler = compiler.as_deref().copied(); // 只把地形画布的计算契约随当前拾取票据交给后台。
    state.task = Some((query.0)(PickBatch { key, request, canvas, hidden_vegetation, asset, compiler }));
}

#[cfg(test)]
#[path = "subscene_pick_tests.rs"]
mod subscene_pick_tests;
