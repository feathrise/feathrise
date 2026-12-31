//! 完整摆放实例的高度模式、结构动作和运行时根定向同步。

use feathrise_editor_ui::EditorButtonClick;
use bevy::prelude::*; // Commands、输入、Transform、Visibility与资源系统参数。
use feathrise_scene_content::{ScenePlacementHeightMode, ScenePlacementRecord};
use feathrise_scene::{DynamicClipmapGroundSurface, ScenePlacementInstance}; // Clipmap高度模式读取已采用曲面；活动正式根和作者预览共享稳定身份。

use super::{
    SceneEditorPlacementTransformActionButton, PlacementTransformAction,
    PlacementTransformInputState, selected_target,
}; // 当前功能域按钮、模式和O(1)作者目标。
use crate::authoring::buildings::BuildingEditRequest; // 建筑旋转只提交意图，不直接绕过后台规则。
use crate::authoring::{
    EditorAuthoringSession, EditorCommand, PlacementTerrainSampler,
    is_builtin_mesh, set_height_mode_preserving_world_y, spawn_placement_preview,
}; // 高度设置与地形形态切换沿用统一草稿、预览与历史链路。
use crate::resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState}; // 数值手势占用、工具与状态栏。
use crate::types::EditorTool; // 吸附模式切到Inspect避免同时触发笔刷或新资产放置。
use crate::ui::gltf_browser::EditorGltfBrowserState; // 完整实例选择和结构O(1)索引。
use crate::ui::placement_instances::{PlacementInstanceIndex, PlacementRoots, for_each_active_root}; // 稳定ID只命中少量活动、候选和预览根。

/// 把一条已经写入草稿的完整记录定向应用到独立作者预览，正式批次只承担显隐遮蔽。
///
/// `spawn_when_missing`只用于仍应可见的编辑结果；删除动作绝不为缺失正式根反向生成模型。
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_placement_record_world(
    commands: &mut Commands,    // 延迟写Transform、Visibility或新WorldAsset根。
    asset_server: &AssetServer, // 根尚未生成时按正式Scene0路径建立作者预览。
    session: &mut EditorAuthoringSession, // 精确预览所有权表避免扫描全部作者根。
    root_index: &PlacementInstanceIndex, // 正式根按稳定ID定向查找。
    roots: &PlacementRoots, // 每个候选仍复核SceneId、ID和活动门。
    record: &ScenePlacementRecord, // 当前草稿中的完整权威记录。
    world_bounds: Rect,         // 公共校验使用当前清单XZ边界。
    visible: bool,              // 撤销删除恢复Inherited，删除本身写Hidden。
    spawn_when_missing: bool,   // 变换时允许补预览，删除时禁止。
) -> Result<usize, String> {
    sync_placement_record_world_impl(commands, asset_server, session, root_index, roots,
        record, world_bounds, visible, spawn_when_missing, None, false)
}

/// 允许静态补丁的路径必须提供真实地形查询；源父尚未采用时不能退回世界根显示。
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_placement_record_world_with_terrain(
    commands: &mut Commands, asset_server: &AssetServer, session: &mut EditorAuthoringSession,
    root_index: &PlacementInstanceIndex, roots: &PlacementRoots,
    record: &ScenePlacementRecord, world_bounds: Rect, visible: bool, spawn_when_missing: bool,
    terrain_queries: &feathrise_scene::TerrainQuerySources,
) -> Result<usize, String> {
    sync_placement_record_world_impl(commands, asset_server, session, root_index, roots,
        record, world_bounds, visible, spawn_when_missing, Some(terrain_queries), false)
}

/// 校验和父级预检必须先于隐藏旧根、回收作者根或更新所有权表，失败只返回错误。
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_placement_record_world_impl(
    commands: &mut Commands, asset_server: &AssetServer, session: &mut EditorAuthoringSession,
    root_index: &PlacementInstanceIndex, roots: &PlacementRoots,
    record: &ScenePlacementRecord, world_bounds: Rect, visible: bool, spawn_when_missing: bool,
    terrain_queries: Option<&feathrise_scene::TerrainQuerySources>,
    refresh_surface: bool, // UV 改动可能保留同一 mesh 和材质编号，仍须重建该实例的可见表面。
) -> Result<usize, String> {
    if visible && !crate::authoring::placement_participation::participates(&record.editor) {
        return Ok(0); // 作者位置已经更新，停用期间不恢复旧根或创建新预览。
    }
    let draft_scene_id = session
        .draft
        .as_ref()
        .map(|draft| draft.scene_id.clone())
        .ok_or_else(|| "场景作者草稿尚未就绪".to_owned())?; // 不能把记录应用到未知场景根。
    // 文件写完到正式采用及预览清理结束之间，建筑不能另起刚体，也不能改写待回收根的版本。
    if roots.building_handoff_pending(&draft_scene_id, record) {
        return Err("建筑模型正在交接，请在就绪后重试".into());
    }
    let draft = session.draft.as_ref().ok_or("场景作者草稿尚未就绪")?;
    let bounds = if record.terrain_patch.is_some() {
        crate::authoring::placement_pose::placement_record_frame(draft, record)?;
        crate::authoring::placement_record_bounds(draft, record)?
    } else { world_bounds };
    let transform = record.validated_transform(&draft_scene_id, bounds)?;
    let patch_parent = if visible && record.terrain_patch.is_some() {
        let parent = if let Some(queries) = terrain_queries {
            crate::authoring::patch_preview_parent(draft, queries, record)?
        } else if draft.manifest.terrains.is_some() {
            return Err("三维地形预览需要真实源父上下文".into());
        } else { None };
        parent.map(|parent| (parent, feathrise_scene_content::SceneInstancePath::root(draft_scene_id.clone())
            .terrain(record.terrain_patch.as_ref().and_then(|patch| patch.terrain_id.clone())
                .unwrap_or_else(feathrise_scene_content::TerrainId::legacy))))
    } else { None };
    let attach_preview = |commands: &mut Commands, entity: Entity| {
        if let Some((parent, path)) = &patch_parent {
            commands.entity(entity).insert((ChildOf(*parent), feathrise_scene::TerrainVolumeAuthorPreviewRoot(path.clone())));
        } else if visible && record.terrain_patch.is_some() {
            // 补丁回到旧主地形时脱离旧源；普通同类更新必须保留既有物理/显隐公共父。
            commands.entity(entity).remove::<(ChildOf, feathrise_scene::TerrainVolumeAuthorPreviewRoot)>();
        }
    };
    let visibility = if visible {
        Visibility::Inherited // 恢复时继续服从父层级和正式批次门。
    } else {
        Visibility::Hidden // 删除后立即从作者视口消失但正式根仍可由撤销恢复。
    };
    use crate::authoring::placement_preview_ownership::{claim_preview, retained};
    use feathrise_scene_content::ScenePlacementAssetTarget::{Mesh, Primitive};
    let direct = matches!(record.asset_target, Primitive { .. } | Mesh { .. });
    let install = |commands: &mut Commands, session: &mut EditorAuthoringSession, previous: Option<Entity>| {
        let entity = spawn_placement_preview(commands, asset_server, &draft_scene_id, record);
        commands.entity(entity).insert((transform, visibility));
        attach_preview(commands, entity);
        session.placement_previews.insert(record.id.clone(), entity);
        if let Some(old) = previous {
            if direct {
                retained::replace(commands, old, entity, &draft_scene_id, &record.id);
            } else {
                retained::retire_replaced(commands, old, &draft_scene_id, &record.id);
            }
        }
        claim_preview(commands, &draft_scene_id, &record.id, entity);
    };
    let author_preview = session.placement_previews.get(&record.id).copied()
        .filter(|entity| roots.is_active(*entity, &draft_scene_id, &record.id));
    if let Some(entity) = author_preview {
        let (_, instance) = roots.get(entity).expect("已核对作者预览归属");
        let previous_target = instance.asset_target();
        let target_changed = previous_target != record.asset_target;
        // 内置灯光与风区在根上安装组件，网格使用带碰撞的子实体。跨种类时须重建根。
        let builtin_changed = target_changed && previous_target.is_builtin() && record.asset_target.is_builtin()
            && (is_builtin_mesh(&previous_target) && is_builtin_mesh(&record.asset_target)
                || std::mem::discriminant(&previous_target) == std::mem::discriminant(&record.asset_target));
        // 【需求设计】GLB换源和跨来源撤销必须重建实际网格或WorldAsset根，并接过同ID的正式根遮蔽。
        let same_scene_model = previous_target.is_scene0() && record.asset_target.is_scene0();
        if refresh_surface || instance.asset_path() != record.asset_path.as_str()
            || (target_changed && !builtin_changed && !same_scene_model)
            || (visible && instance.is_terrain_patch() != record.terrain_patch.is_some())
        {
            let previous = if direct || matches!(previous_target, Primitive { .. } | Mesh { .. }) {
                Some(entity)
            } else {
                commands.entity(entity).try_despawn();
                None
            };
            install(commands, session, previous);
            return Ok(1);
        }
        attach_preview(commands, entity);
        commands.entity(entity).insert((
            transform,  // 作者预览同帧采用完整位置、旋转和缩放。
            visibility, // 删除/恢复不销毁可撤销预览身份。
            ScenePlacementInstance::new(&draft_scene_id, record),
        ));
        crate::authoring::placement_preview_ownership::retained::sync(commands, entity, &draft_scene_id, &record.id);
        if is_builtin_mesh(&previous_target) && instance.collision_layer() != record.collision_layer {
            feathrise_scene::set_builtin_collision_layer(commands, entity, record.collision_layer);
        }
        if builtin_changed {
            feathrise_scene::spawn_builtin_placement_visual(commands, entity, record.asset_target.clone());
        }
        if record.asset_target.is_builtin() {
            feathrise_scene::set_builtin_placement_collision_enabled(commands, entity, visible);
        }
        claim_preview(commands, &draft_scene_id, &record.id, entity);
        return Ok(1); // 精确作者预览优先于任何正式旧根。
    }
    // 建筑的模型和碰撞共用正式根，普通预览不能遮蔽它。先核对该 ID 的全部活动实例，
    // 任何来源失配都拒绝整笔，不排队写旧根、不移除预览地址，也不退回补生第二个刚体。
    let mut buildings = Vec::new();
    if record.building_preset_id.is_some() {
        for &entity in root_index.roots_for(&draft_scene_id, &record.id) {
            let Some(instance) = roots.active_instance(entity, &draft_scene_id, &record.id) else { continue };
            let update = if instance.matches_record(&draft_scene_id, record) {
                None // 姿态和策略没变时不重新登记实例，不让索引版本空转。
            } else {
                Some(instance.with_author_preview_mesh_lod_policy(record.mesh_lod)?
                    .with_author_preview_transform_record(&draft_scene_id, record)
                    .ok_or("建筑来源或碰撞结构已经变化，请等待正式模型就绪")?)
            };
            buildings.push((entity, update));
        }
    }
    // 同帧连续修改时，上次创建的根可能还在命令队列中。只交接这个预留地址，忽略已删除或另有归属的根。
    let queued = session.placement_previews.remove(&record.id).filter(|entity|
        matches!(commands.get_spawned_entity(*entity), Err(bevy::ecs::entity::EntityNotSpawnedError::ValidButNotSpawned(_))));
    let mut updated = buildings.len();
    for (entity, update) in buildings {
        let mut root = commands.entity(entity);
        root.insert((transform, visibility));
        if let Some(instance) = update { root.insert(instance); }
    }
    if updated == 0 && visible && spawn_when_missing {
        // 首次编辑也要取得独立作者根，不能把修改写入随时会退役的正式批次。
        install(commands, session, queued);
        return Ok(1);
    }
    if let Some(old) = queued { retained::retire_replaced(commands, old, &draft_scene_id, &record.id); }
    if updated > 0 { return Ok(updated); }
    for_each_active_root(root_index, &draft_scene_id, &record.id, roots, |entity| {
        commands.entity(entity).insert(visibility); // 删除或无自有预览的取消只改显隐，不取得正式姿态/记录写权限。
        if record.asset_target.is_builtin() {
            feathrise_scene::set_builtin_placement_collision_enabled(commands, entity, visible);
        }
        updated = updated.saturating_add(1); // 小集合计数只用于决定是否补作者预览。
    });
    Ok(updated) // 零表示删除时世界里本来就没有可见根，并非作者数据失败。
}

#[cfg(test)]
#[path = "preview_recovery_tests.rs"]
mod preview_recovery_tests;

/// 取得当前选择的完整记录快照并复核所有作者身份。
fn selected_record(
    browser: &EditorGltfBrowserState, // 当前场景树选择。
    session: &EditorAuthoringSession, // 当前草稿与结构修订。
) -> Result<(super::PlacementTransformTarget, ScenePlacementRecord), String> {
    let target = selected_target(browser, session)
        .ok_or_else(|| "当前没有可编辑的稳定资产选择".to_owned())?; // 重复ID或在途结构明确拒绝。
    let record = session
        .draft
        .as_ref()
        .and_then(|draft| draft.placements.placements.get(target.record_index))
        .filter(|record| record.id == target.placement_id)
        .cloned()
        .ok_or_else(|| "选中资产记录已经失效".to_owned())?; // 边沿只克隆一条小型完整记录。
    Ok((target, record)) // 调用方可安全结束只读借用后修改会话。
}

/// 处理高度、吸附、碰撞和 LOD 等完整摆放属性动作。
#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_placement_transform_actions(
    mut commands: Commands, // 定向更新已确认的摆放预览。
    buttons: Query<(&EditorButtonClick, &SceneEditorPlacementTransformActionButton), Changed<EditorButtonClick>>,
    numeric_mouse: Res<SceneEditorNumericScrubMouseGuard>, // 数值拖动和弦期间拒绝按钮穿透。
    asset_server: Res<AssetServer>,
    root_index: Res<PlacementInstanceIndex>,
    roots: PlacementRoots,       // 根索引返回后复核活动身份。
    browser: Res<EditorGltfBrowserState>,
    mut transform_state: ResMut<PlacementTransformInputState>, // 吸附模式与旧焦点统一收口。
    mut editor: ResMut<SceneEditorState>,                  // 生命周期、工具、dirty和用户状态。
    mut session: ResMut<EditorAuthoringSession>,         // 完整草稿、历史与作者预览所有权。
    mut building_edits: MessageWriter<BuildingEditRequest>, // 建筑动作由专用single-flight校验域采用。
    clipmap_surface: Option<Res<DynamicClipmapGroundSurface>>, // 普通Clipmap资产切换跟随时读取正式三角面。
    batch: Option<Res<crate::authoring::placement_batch::PlacementBatchState>>,
    (sources, mut courtyard, modals): (super::multi::Sources, Option<ResMut<crate::authoring::courtyards::CourtyardAuthoringState>>,
        crate::ui::input_ownership::EditorModals),
    mesh_edit: Option<Res<crate::authoring::mesh_edit::MeshEditState>>,
    terrain_context: (feathrise_scene::TerrainQuerySources, Option<Res<crate::ui::terrain_objects::TerrainObjectsEditorState>>, feathrise_editor_preset_workspace::collision::LayerSelection, Option<Res<crate::ui::file_manager::FileWriteReservations>>),
) {
    if mesh_edit.as_ref().is_some_and(|state| state.active()) { return; } // 点边面会话冻结完整对象，不接收其他配方操作。
    let Some(action) = buttons.iter().find_map(|(interaction, button)| {
        (interaction.is_clicked()).then_some(button.0)
    }) else {
        return; // hover样式由Presentation负责，稳定帧不写资源。
    };
    if batch.as_ref().is_some_and(|batch| batch.busy()) {
        return; // 批量事务冻结的是此前完整记录，待其收口后再修改单对象属性。
    }
    if !editor.open || session.saving || numeric_mouse.blocked() {
        editor.status = "当前正在保存或编辑数值，暂不能执行资产结构操作".to_owned();
        return; // 保存快照和公共鼠标手势期间失败关闭。
    }
    if transform_state.multi.bound() || sources.multiple() {
        if super::lod::is_action(action) && !modals.blocks_scene_edit(&editor)
            && !transform_state.transaction_active() && !transform_state.relocation_armed() {
            sources.commit(&transform_state.multi, super::batch::Edit::Mode(action), &mut commands,
                &mut editor, &browser, &mut session, courtyard.as_deref_mut());
        }
        return; // 换选和多选状态下都不能退回到首件。
    }
    let (target, record) = match selected_record(&browser, &session) {
        Ok(value) => value, // 取得唯一稳定实例。
        Err(error) => {
            editor.status = error; // 结构在途或选择失效时明确提示。
            return;
        }
    };
    let is_building = record.building_preset_id.is_some(); // 建筑禁用普通任意变换路径。
    match action {
        PlacementTransformAction::ToggleLodPreview
        | PlacementTransformAction::ToggleLodTriangles
        | PlacementTransformAction::CompareLodOriginal => {
            if editor.tool == EditorTool::Inspect && record.terrain_patch.is_none()
                && !transform_state.relocation_armed()
            {
                super::lod_preview::handle(action, &target, &mut transform_state.lod_preview);
            }
        }
        _ if terrain_context.3.as_ref().is_some_and(|files| session.placement_file_locked(files)) => {
            editor.status = crate::ui::file_manager::BLENDER_FILE_BLOCKER.into();
        }
        PlacementTransformAction::DisplayLodInherit | PlacementTransformAction::DisplayLodOriginal
        | PlacementTransformAction::DisplayLodCustom | PlacementTransformAction::CollisionLodInherit
        | PlacementTransformAction::CollisionLodOriginal | PlacementTransformAction::CollisionLodCustom => {
            if let Err(error) = super::lod::apply(action, &target, record, &mut commands, &asset_server,
                &mut session, &root_index, &roots, &mut editor, &terrain_context.0) {
                editor.status = format!("网格LOD设置失败：{error}");
            }
            transform_state.focus = None;
            transform_state.relocation_target = None;
        }
        PlacementTransformAction::ToggleCuboidCollision | PlacementTransformAction::ChooseCollisionLayer(_) => {
            let layer = if let PlacementTransformAction::ChooseCollisionLayer(id) = action {
                if !terrain_context.2.available(id) { editor.status = "该碰撞层已删除或正在删除，请重新选择".into(); return; }
                Some(id)
            } else { None };
            if let Err(error) = super::cuboid::edit_collision(
                layer,
                &target, record, &mut commands, &asset_server, &mut session,
                &root_index, &roots, &mut editor,
            ) {
                editor.status = format!("碰撞设置失败：{error}");
            }
            transform_state.focus = None;
            transform_state.relocation_target = None;
        }
        PlacementTransformAction::ToggleTerrainPatch
        | PlacementTransformAction::ToggleTerrainCutout => {
            if let Err(error) = super::terrain::apply(
                action,
                &target,
                record,
                &mut commands,
                &asset_server,
                &mut session,
                &root_index,
                &roots,
                &mut editor,
                &terrain_context.0,
                terrain_context.1.as_ref().filter(|state| state.scene_id.as_ref() == Some(&target.scene_id))
                    .and_then(|state| state.selected.as_ref()),
            ) {
                editor.status = format!("三维地形设置失败：{error}");
            }
            transform_state.focus = None;
            transform_state.relocation_target = None;
        }
        PlacementTransformAction::Relocate => {
            transform_state.relocation_target = Some(target); // 冻结按钮按下时的场景、下标、ID与结构修订。
            transform_state.focus = None; // 旧字符焦点不能跨吸附模式继续提交。
            editor.tool = EditorTool::Inspect; // 禁止同次点击触发笔刷、传送或新资产放置。
            editor.status = if is_building {
                format!(
                    "移动建筑 {}：请在中央视口单击新位置，随后后台检查占地、门口与五点地基",
                    record.id,
                )
            } else {
                format!("吸附地面 {}：请在中央视口单击新的真实地形落点", record.id)
            }; // 建筑点击只提交候选；普通资产继续直接采用真实三角命中。
        }
        PlacementTransformAction::FollowTerrain | PlacementTransformAction::FixedHeight => {
            if record.terrain_patch.is_some() && action == PlacementTransformAction::FollowTerrain {
                editor.status = "三维地形固定在所属源坐标，不能改为跟随地形".into();
                return;
            }
            if is_building {
                editor.status = "建筑固定使用五点地基高度，不能切换普通资产高度模式".to_owned();
                return;
            }
            let mode = if action == PlacementTransformAction::FollowTerrain {
                ScenePlacementHeightMode::FollowTerrain // 按钮身份直接映射正式数据枚举。
            } else {
                ScenePlacementHeightMode::FixedHeight // 固定按钮不依赖内存高度场是否存在。
            };
            let (after, bounds) = {
                let Some(draft) = session.draft.as_ref() else {
                    editor.status = "场景作者草稿尚未就绪".to_owned();
                    return;
                };
                let bounds = match crate::authoring::placement_record_bounds(draft, &record) {
                    Ok(bounds) => bounds,
                    Err(error) => { editor.status = error; return; }
                };
                let sampler = if mode.follows_terrain() {
                    match PlacementTerrainSampler::from_sources(
                        draft,
                        clipmap_surface.as_deref(),
                        session.terrain_revision,
                    ) {
                        Ok(value) => Some(value), // 切入跟随时冻结当前地形采样身份。
                        Err(error) => {
                            editor.status = format!("不能启用跟随地形：{error}");
                            return; // 旧GLTF地形继续保留固定世界Y。
                        }
                    }
                } else {
                    None // 切回固定高度完全不访问内存高度场。
                };
                let mut after = record.clone(); // 候选先局部修改，失败不污染草稿。
                match set_height_mode_preserving_world_y(&mut after, mode, sampler.as_ref()) {
                    Ok(true) => {} // 当前世界Y保持不动，仅切换模式与偏移元数据。
                    Ok(false) => {
                        editor.status = match mode {
                            ScenePlacementHeightMode::FollowTerrain => {
                                "当前资产已经跟随地形".to_owned()
                            }
                            ScenePlacementHeightMode::FixedHeight => {
                                "当前资产已经使用固定高度".to_owned()
                            }
                        };
                        return; // 重复点击不制造历史或dirty。
                    }
                    Err(error) => {
                        editor.status = format!("切换资产高度模式失败：{error}");
                        return;
                    }
                }
                if let Err(error) = after.validated_transform(&draft.scene_id, bounds) {
                    editor.status = format!("切换资产高度模式失败：{error}");
                    return; // 公共运行时校验先于草稿写入。
                }
                (after, bounds) // 借用结束后按冻结O(1)槽写回。
            };
            let Some(current) = session
                .draft
                .as_mut()
                .and_then(|draft| draft.placements.placements.get_mut(target.record_index))
                .filter(|current| current.id == target.placement_id)
            else {
                editor.status = "切换高度模式前资产记录已经失效".to_owned();
                return;
            };
            *current = after.clone(); // 模式、偏移和保持不动的世界Y作为完整记录原子采用。
            if let Err(error) = sync_placement_record_world_with_terrain(
                &mut commands, // 重施完整Transform并补缺失预览。
                &asset_server, // Scene0来源保持不变。
                &mut session,  // 维护作者预览所有权。
                &root_index,   // 稳定ID定向当前活动根。
                &roots,        // 复核批次活动身份。
                &after,        // 新高度语义的完整记录。
                bounds,        // 当前场景正式XZ范围。
                true,          // 模式切换不隐藏实例。
                true,          // 缺根时保持作者结果可见。
                &terrain_context.0,
            ) {
                if let Some(current) = session
                    .draft
                    .as_mut()
                    .and_then(|draft| draft.placements.placements.get_mut(target.record_index))
                    .filter(|current| current.id == record.id)
                {
                    *current = record; // ECS同步失败时恢复完整起点。
                }
                editor.status = format!("切换资产高度模式预览失败：{error}");
                return;
            }
            let session_history = &mut *session; // 拆借ResMut内部两个独立历史字段。
            session_history.push_bounded_water_history(EditorCommand::PlacementChanged {
                record_index: target.record_index, // 冻结的O(1)记录槽。
                before: record,                    // 切换前完整记录。
                after: after.clone(),              // 切换后完整记录。
            });
            transform_state.focus = None; // 旧字符焦点不能跨模式语义继续提交。
            transform_state.relocation_target = None; // 显式按钮动作结束旧落点意图。
            session.mark_placement_structure_changed(&mut editor); // 高度模式改变承托归属，撤销与跟随采样游标同时换代。
            editor.status = match after.height_mode {
                ScenePlacementHeightMode::FollowTerrain => format!(
                    "资产 {} 已改为跟随地形，当前离地偏移 {:.3} m",
                    after.id, after.terrain_offset,
                ),
                ScenePlacementHeightMode::FixedHeight => {
                    format!(
                        "资产 {} 已改为固定高度 {:.3} m",
                        after.id, after.translation[1]
                    )
                }
            };
        }
        PlacementTransformAction::RotateQuarterTurn => {
            if !is_building {
                editor.status = "90°受检旋转仅用于建筑预设实例".to_owned();
                return;
            }
            building_edits.write(BuildingEditRequest::RotateQuarterTurn {
                target: target.building_edit_target(),
            });
            transform_state.focus = None;
            transform_state.scrub = None;
            transform_state.relocation_target = None;
            editor.status = format!("已提交建筑 {} 的90°旋转后台校验", record.id);
        }
    }
}
