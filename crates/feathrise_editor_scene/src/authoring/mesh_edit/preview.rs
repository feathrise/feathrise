//! 独立的有界可视预览；元素与拓扑手势过程中不写作者配方、不重建物理碰撞。

use super::{
    resources::MeshEditState,
    types::{SceneTarget, HiddenRoot},
};
use crate::{
    authoring::{EditorAuthoringSession, EditorCommand,
        placement_deletion::{self, PlacementDeletionSuppression},
        placement_preview_ownership::components::PlacementPreviewSuppression},
    resources::SceneEditorState,
    ui::{
        placement_transform::sync_placement_record_world, placement_water::PlacementInstanceIndex,
        scene_objects::ObjectVisibilityState,
    },
};
use bevy::{camera::visibility::RenderLayers, ecs::system::SystemParam, prelude::*};
use feathrise_scene_content::{SceneId, ScenePlacementRecord};
use feathrise_scene::ScenePlacementInstance;

#[derive(SystemParam)]
pub(in crate::authoring) struct EditWorld<'w, 's> {
    pub commands: Commands<'w, 's>,
    assets: Res<'w, AssetServer>,
    index: Res<'w, PlacementInstanceIndex>,
    roots: Query<'w, 's, (Entity, &'static ScenePlacementInstance)>,
    visibility: Query<'w, 's, &'static Visibility>,
    visibility_state: Option<Res<'w, ObjectVisibilityState>>, // 小型旧夹具可缺资源，生产有资源却无根票据时必须拒绝隐藏。
    meshes: Option<ResMut<'w, Assets<Mesh>>>,
    materials: Option<ResMut<'w, Assets<StandardMaterial>>>,
}

impl EditWorld<'_, '_> {
    /// 会话中的Entity只是地址；场景、稳定ID、活动门和现存显隐共同证明当前仍拥有此根。
    fn owned_root_visibility(
        &self,
        entity: Entity,
        scene_id: &SceneId,
        placement_id: &str,
    ) -> Option<Visibility> {
        let (_, instance) = self.roots.get(entity).ok()?;
        if instance.scene_id() != scene_id || instance.id() != placement_id || !instance.is_active() {
            return None;
        }
        self.visibility.get(entity).copied().ok()
    }

    #[cfg(test)]
    pub fn show(
        &mut self,
        state: &mut MeshEditState,
        session: &EditorAuthoringSession,
        record: &ScenePlacementRecord,
    ) -> Result<(), String> {
        let mesh = if self.meshes.is_some() && self.materials.is_some() {
            Some(make_preview_mesh(record)?)
        } else {
            None
        };
        self.show_prepared(state, session, record, mesh)
    }

    pub fn show_prepared(
        &mut self,
        state: &mut MeshEditState,
        session: &EditorAuthoringSession,
        record: &ScenePlacementRecord,
        mesh: Option<Mesh>,
    ) -> Result<(), String> {
        let target = state.target.as_ref().and_then(|target| target.scene()).ok_or("场景编辑目标失效")?;
        let bounds = session
            .draft
            .as_ref()
            .and_then(|draft| draft.manifest.world_bounds())
            .ok_or("场景世界范围无效")?;
        let transform = record.validated_transform(&target.scene_id, bounds)?;
        let id = &target.record.id;
        let boundary = target.boundary.is_some();
        let mut hidden_roots = Vec::new();
        if !boundary && state.hidden_roots.is_empty() {
            let preview = session.placement_previews.get(id).copied().filter(|&entity|
                self.owned_root_visibility(entity, &target.scene_id, id).is_some());
            let mut candidates = Vec::new();
            if let Some(preview) = preview {
                candidates.push(preview);
            } else {
                // 旧地址失效或已被外部接管时，仍须隐藏当前正式根，不能让原壳与幽灵重叠。
                self.index.for_each_active_root(&target.scene_id, id, &self.roots,
                    |entity| candidates.push(entity));
            }
            for entity in candidates {
                let Some(visibility) = self.owned_root_visibility(entity, &target.scene_id, id) else { continue; };
                let visibility_intent = match self.visibility_state.as_deref() {
                    Some(state) => Some(state.visibility_intent(entity).ok_or("对象显示状态尚未就绪，请稍后重试元素编辑")?),
                    None => None,
                };
                hidden_roots.push(HiddenRoot { entity, visibility, visibility_intent });
            } // 在生成幽灵前完整预检；缺生产票据不能冒充仍拥有根的临时隐藏责任。
        }
        let (Some(meshes), Some(materials)) =
            (self.meshes.as_deref_mut(), self.materials.as_deref_mut())
        else {
            return Ok(()); // 纯ECS测试可验证事务；正式渲染器始终提供这两种资产。
        };
        let mesh = mesh.ok_or("当前候选缺少可显示网格")?;
        if let Some(handle) = &state.ghost_mesh {
            meshes
                .insert(handle.id(), mesh)
                .map_err(|error| error.to_string())?;
        } else {
            state.ghost_mesh = Some(meshes.add(mesh));
        }
        let color = match &record.asset_target {
            feathrise_scene_content::ScenePlacementAssetTarget::Cuboid { color_srgb, .. }
            | feathrise_scene_content::ScenePlacementAssetTarget::EditableCuboid { color_srgb, .. }
            | feathrise_scene_content::ScenePlacementAssetTarget::EditableMesh { color_srgb, .. } => {
                *color_srgb
            }
            _ => return Err("当前对象不是内置网格".into()),
        };
        let open_surface = matches!(&record.asset_target, feathrise_scene_content::ScenePlacementAssetTarget::EditableMesh { geometry, .. } if geometry.is_open());
        let cull_mode = if open_surface { None } else { Some(bevy::render::render_resource::Face::Back) };
        let base_color = if boundary {
            crate::authoring::boundary::SURFACE_COLOR
        } else {
            Color::srgb_u8(color[0], color[1], color[2])
        };
        let alpha_mode = if boundary { AlphaMode::Blend } else { AlphaMode::Opaque };
        if state.ghost_material.is_none() {
            state.ghost_material = Some(materials.add(StandardMaterial {
                base_color,
                alpha_mode,
                unlit: true,
                double_sided: open_surface, cull_mode,
                ..default()
            }));
        } else if let Some(mut material) = state
            .ghost_material
            .as_ref()
            .and_then(|handle| materials.get_mut(handle))
        {
            material.base_color = base_color;
            material.alpha_mode = alpha_mode;
            material.double_sided = open_surface;
            material.cull_mode = cull_mode; // 幽灵跨对象复用时必须同时更新开口来源的双面显示。
        }
        let mesh = state
            .ghost_mesh
            .as_ref()
            .expect("已建立固定预览资产")
            .clone();
        let material = state
            .ghost_material
            .as_ref()
            .expect("已建立固定预览材质")
            .clone();
        if let Some(entity) = state.ghost {
            self.commands.entity(entity).insert((
                Mesh3d(mesh),
                MeshMaterial3d(material),
                transform,
                Visibility::Inherited,
            ));
            self.commands
                .entity(entity)
                .remove::<bevy::camera::primitives::Aabb>();
        } else {
            state.ghost = Some(
                self.commands
                    .spawn((
                        Name::new("编辑器点边面实时预览"),
                        Mesh3d(mesh),
                        MeshMaterial3d(material),
                        transform,
                        Visibility::Inherited,
                        RenderLayers::layer(crate::viewport::SCENE_EDITOR_BRUSH_RENDER_LAYER),
                        bevy::light::NotShadowCaster,
                        bevy::light::NotShadowReceiver,
                    ))
                    .id(),
            ); // 一份有界网格资产和一个无碰撞幽灵；整次手势原根物理完全保留。
        }
        if state.hidden_roots.is_empty() {
            for hidden in &hidden_roots {
                let (hidden, scene_id, id, index) = (hidden.clone(), target.scene_id.clone(), id.clone(), target.index);
                self.commands.queue(move |world: &mut World| {
                    hide_root(world, hidden, &scene_id, &id, index);
                }); // 自身遮蔽直接改值，不发布外部Insert意图，也不改变原根物理。
            }
            state.hidden_roots = hidden_roots;
        }
        if boundary || target.source.is_some() {
            // 空气墙由边界文档同步。原生网格只交接 GLB 草稿，不能再把旧的创建参数发布为预览。
            return Ok(());
        }
        let projected = feathrise_scene_content::embedded_author_preview::MeshPreview {
            placement_id: id.clone(), target: record.asset_target.clone(),
            local: transform.to_matrix().to_cols_array(),
        };
        if state.embedded_preview.as_ref() != Some(&projected) {
            state.embedded_scene = Some(target.scene_id.clone());
            state.embedded_committed = false;
            state.embedded_preview = Some(projected);
            state.embedded_revision = state.embedded_revision.wrapping_add(1);
        } // 只投影已被原show真实采用的几何；无效试算不越过原工具的接受门。
        Ok(())
    }

    pub fn restore(&mut self, state: &mut MeshEditState, session: &EditorAuthoringSession) {
        if let Some(preview) = state.embedded_preview.take() {
            state.embedded_committed = state.target.as_ref().and_then(|target| target.scene()).is_some_and(|target| session.revision != target.author_revision)
                && session.draft.as_ref().filter(|draft| Some(&draft.scene_id) == state.embedded_scene.as_ref())
                .and_then(|draft| state.target.as_ref().and_then(|target| target.scene()).and_then(|target| draft.placements.placements.get(target.index)))
                .is_some_and(|record| record.id == preview.placement_id && record.asset_target == preview.target);
            state.embedded_revision = state.embedded_revision.wrapping_add(1);
        }
        if let Some(ghost) = state.ghost {
            self.commands.entity(ghost).try_insert(Visibility::Hidden);
        }
        let current = state.target.as_ref().and_then(|target| target.scene()).filter(|target|
            session.draft.as_ref().is_some_and(|draft| draft.scene_id == target.scene_id))
            .map(|target| (&target.scene_id, target.index, &target.record.id));
        // 删除可能已撤走记录；保留精确目标给执行时的删除票据转交基线，普通恢复仍逐项重验可见记录。
        for hidden in state.hidden_roots.drain(..) {
            // 外部删除、隐藏或切换场景已接管旧根时不能反向显示；既有根仍由正式父层级控制可见性。
            if let Some((scene_id, index, id)) = current
                && self
                    .owned_root_visibility(hidden.entity, scene_id, id)
                    .is_some_and(|visibility| visibility == Visibility::Hidden)
            {
                let (scene_id, id) = (scene_id.clone(), id.clone());
                // commit补生的作者根和遮蔽也在同一队列，必须等它们落地后再判定归还责任。
                // 会话中的陈旧地址不阻断真实正式根恢复；实际suppression才证明新预览已经接管。
                self.commands.queue(move |world: &mut World| {
                    restore_hidden_root(world, hidden, &scene_id, &id, index);
                });
            }
        }
    }

    pub(super) fn commit(
        &mut self,
        target: &SceneTarget,
        after: &ScenePlacementRecord,
        session: &mut EditorAuthoringSession,
        editor: &mut SceneEditorState,
    ) -> Result<bool, String> {
        let before = &target.record;
        if let Some(path) = &target.boundary {
            if session.revision != target.author_revision {
                return Err("作者修订已经变化".into());
            }
            if before == after { return Ok(false); }
            crate::authoring::boundary::commit_mesh_record(session, editor, target.index, path, after)?;
            return Ok(true);
        }
        let draft = session
            .draft
            .as_ref()
            .filter(|draft| draft.scene_id == target.scene_id)
            .ok_or("场景已经变化")?;
        let current = draft
            .placements
            .placements
            .get(target.index)
            .filter(|record| *record == before)
            .ok_or("对象已经由其他操作修改")?;
        if current == after {
            return Ok(false);
        }
        if session.revision != target.author_revision
            || session.placement_structure_revision != target.structure_revision
        {
            return Err("作者修订已经变化".into());
        }
        self.commit_record(target.index, before, after, session, editor)?;
        Ok(true)
    }

    /// 表面草稿、目录、摆放及其可见版本组成一次提交。空操作和失败都不转换对象。
    pub(super) fn commit_surface(&mut self, session: &mut EditorAuthoringSession, editor: &mut SceneEditorState,
        change: crate::authoring::source_glbs::surface::SurfaceCommit) -> Result<usize, String> {
        let delta = change.after.surface_change_since(&change.before).ok_or("缺少场景表面改动")?;
        let draft = session.draft.as_ref().ok_or("原场景已关闭")?;
        if session.saving || session.revision != change.revision
            || !draft.source_glb_edits.same_working_copy(&change.before)
            || draft.placements.placements.get(delta.index) != Some(&delta.before) {
            return Err("场景或对象已变化，请重新编辑".into());
        }
        let bounds = draft.manifest.world_bounds().ok_or("场景世界范围无效")?;
        crate::ui::placement_transform::sync_placement_record_world_impl(&mut self.commands,
            &self.assets, session, &self.index, &self.roots, &delta.after, bounds, true, true, None, true)?;
        let draft = session.draft.as_mut().expect("已校验场景");
        let index = delta.index;
        draft.placements.placements[index] = delta.after.clone();
        draft.motion.set_main_file(Some(delta.after_file.clone()));
        draft.source_glb_edits = change.after.clone();
        session.push_bounded_water_history(EditorCommand::SourceGlbsChanged {
            before: change.before, after: change.after, bytes: change.bytes, coupled: None,
        });
        session.mark_placement_structure_changed(editor);
        Ok(index)
    }

    /// Blender 与内置工具都提交单条完整记录，复用作者预览和撤销。
    /// 调用方已核对场景、对象和确实发生的几何改变。
    pub(in crate::authoring) fn commit_record(
        &mut self,
        index: usize,
        before: &ScenePlacementRecord,
        after: &ScenePlacementRecord,
        session: &mut EditorAuthoringSession,
        editor: &mut SceneEditorState,
    ) -> Result<(), String> {
        let bounds = session.draft.as_ref().and_then(|draft| draft.manifest.world_bounds())
            .ok_or("场景世界范围无效")?;
        sync_placement_record_world(
            &mut self.commands,
            &self.assets,
            session,
            &self.index,
            &self.roots,
            after,
            bounds,
            true,
            true,
        )?;
        session
            .draft
            .as_mut()
            .expect("已核对场景")
            .placements
            .placements[index] = after.clone();
        session.push_bounded_water_history(EditorCommand::PlacementChanged {
            record_index: index,
            before: before.clone(),
            after: after.clone(),
        });
        if crate::authoring::placement_structure_differs(before, after) {
            session.mark_placement_structure_changed(editor);
        } else {
            session.mark_changed(editor);
        }
        Ok(())
    }
}

/// 密集网格完整编码进后台任务；主世界只登记已计算的网格与固定材质。
pub(super) fn make_preview_mesh(record: &ScenePlacementRecord) -> Result<Mesh, String> {
    let geometry = record.asset_target.editable_geometry().ok_or("当前对象不支持点边面预览")?;
    Ok(shaded_preview(feathrise_scene::editable_mesh_mesh(geometry)))
}

/// 形成通孔后结果不再是无柄配方。用已核对的实际图元生成同一网格预览所需的局部几何。
pub(super) fn converted_mesh(draft: &super::types::MeshDraft) -> Result<Mesh, String> {
    use super::types::{MeshDraft, NativeChange};
    let MeshDraft::Native { source, change } = draft else { return Err("缺少浮点网格".into()); };
    // 直接使用即将写入的局部位置和三角形。预览不经世界坐标反变换或半毫米取整。
    let positions: Vec<[f32; 3]> = match change {
        Some(NativeChange::Topology(parts)) => parts.iter().flat_map(|part|
            part.indices.iter().map(|&i| part.positions[i as usize].to_array())).collect(),
        Some(NativeChange::Positions(parts)) => parts.iter().flat_map(|part|
            part.expected_indices.iter().map(|&i| part.positions[i as usize].to_array())).collect(),
        None => source.primitives.iter().flat_map(|(points, indices)|
            indices.iter().map(|&i| points[i as usize].to_array())).collect(),
    };
    let mut mesh = Mesh::new(bevy::mesh::PrimitiveTopology::TriangleList, Default::default());
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.compute_flat_normals();
    Ok(shaded_preview(mesh))
}

fn shaded_preview(mut mesh: Mesh) -> Mesh {
    if let Some(bevy::mesh::VertexAttributeValues::Float32x3(normals)) =
        mesh.attribute(Mesh::ATTRIBUTE_NORMAL)
    {
        let colors = normals.iter().map(|normal| {
            let shade = (0.70 + 0.20 * normal[1] - 0.10 * normal[0].abs()).clamp(0.40, 1.0);
            [shade, shade, shade, 1.0]
        }).collect::<Vec<_>>();
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    } // 夜间仍能辨认非平面四边形的正式三角化与体积。
    mesh
}

/// 未装显隐资源的旧夹具可验证原事务；生产票据缺失、移除或换代一律撤销信用。
fn visibility_intent_current(world: &World, hidden: &HiddenRoot) -> bool {
    match (world.get_resource::<ObjectVisibilityState>(), hidden.visibility_intent.as_ref()) {
        (Some(state), Some(frozen)) => state.visibility_intent_matches(hidden.entity, frozen),
        (None, None) => true,
        _ => false,
    }
}

fn current_record_visible(world: &World, scene_id: &SceneId, id: &str, index: usize) -> bool {
    let Some(session) = world.get_resource::<EditorAuthoringSession>() else { return false; };
    let objects = world.get_resource::<crate::ui::scene_objects::SceneObjectState>();
    session.draft.as_ref()
        .filter(|draft| &draft.scene_id == scene_id)
        .and_then(|draft| draft.placements.placements.get(index))
        .is_some_and(|record| record.id == id
            && !crate::ui::scene_objects::effective_metadata(objects, session, record).hidden)
}

/// Query采样与Commands执行之间仍可发生外部显隐；旧票据不能把稍后的Visible再次藏住。
fn hide_root(world: &mut World, hidden: HiddenRoot, scene_id: &SceneId, id: &str, index: usize) {
    if !current_record_visible(world, scene_id, id, index)
        || !visibility_intent_current(world, &hidden)
        || !world.get::<ScenePlacementInstance>(hidden.entity).is_some_and(|instance|
            instance.scene_id() == scene_id && instance.id() == id && instance.is_active())
        || world.get::<Visibility>(hidden.entity) != Some(&hidden.visibility) {
        return;
    }
    *world.get_mut::<Visibility>(hidden.entity).unwrap() = Visibility::Hidden;
}

/// 延迟归还再次核对真实身份和显隐；排队期间发生的外部接管不能被旧手势覆盖。
fn restore_hidden_root(world: &mut World, hidden: HiddenRoot, scene_id: &SceneId, id: &str, index: usize) {
    if !visibility_intent_current(world, &hidden) { return; }
    if !world.get::<ScenePlacementInstance>(hidden.entity).is_some_and(|instance|
        instance.scene_id() == scene_id && instance.id() == id && instance.is_active())
        || world.get::<Visibility>(hidden.entity) != Some(&Visibility::Hidden) {
        return; // 不补组件，也不覆盖外部已经改写的Visibility或已退役/切换场景/换ID根。
    }
    if world.get::<PlacementDeletionSuppression>(hidden.entity).is_some() {
        if placement_deletion::suppression_is_current(world, hidden.entity)
            && world.get::<PlacementDeletionSuppression>(hidden.entity).unwrap().original_visibility == Visibility::Hidden {
            // 删除可先移除草稿记录；先把幽灵临时Hidden的基线交给精确删除票据，仍不复显正式旧壳。
            world.get_mut::<PlacementDeletionSuppression>(hidden.entity).unwrap().original_visibility = hidden.visibility;
            if let Some(mut preview) = world.get_mut::<PlacementPreviewSuppression>(hidden.entity) {
                preview.original_visibility = hidden.visibility;
            }
            crate::ui::scene_objects::restore_placement_base_visibility(world, hidden.entity, hidden.visibility);
        }
        return; // 过期删除覆盖也由原定向归还入口处理，元素手势不能越权移除另一领域的marker。
    }
    if !current_record_visible(world, scene_id, id, index) {
        return; // 当前记录已删除、换槽或被场景树隐藏时，不归还旧画面。
    }
    let preview = world.resource::<EditorAuthoringSession>().placement_previews.get(id).copied();
    if let Some(suppression) = world.get::<PlacementPreviewSuppression>(hidden.entity).copied() {
        let owns_base = preview == Some(suppression.owner)
            && world.get::<crate::components::EditorPlacedAsset>(suppression.owner).is_some()
            && world.get::<Visibility>(suppression.owner).is_some()
            && world.get::<feathrise_scene::StreamedVolumeResident>(suppression.owner).is_none()
            && world.get::<ScenePlacementInstance>(suppression.owner).is_some_and(|instance|
                instance.scene_id() == scene_id && instance.id() == id && instance.is_active());
        if owns_base && suppression.original_visibility == Visibility::Hidden {
            // 新预览读到的是幽灵的临时Hidden；转交原基线，冷撤回才可恢复原画面。
            // 相同票据证明期间没有外部Insert；即使外部同值Hidden也会换票并在上方拒绝。
            world.get_mut::<PlacementPreviewSuppression>(hidden.entity).unwrap().original_visibility = hidden.visibility;
            crate::ui::scene_objects::restore_placement_base_visibility(world, hidden.entity, hidden.visibility);
            *world.get_mut::<Visibility>(hidden.entity).unwrap() = Visibility::Hidden;
            // helper同时修正场景树覆盖的底层基线；直接改值不触发外部Insert，也不提前打开碰撞。
        }
        return; // 独立作者预览已拥有该正式根的遮蔽，元素restore只交接基线、不复显旧壳。
    }
    crate::ui::scene_objects::restore_placement_base_visibility(world, hidden.entity, hidden.visibility);
    // 自身归还也直接改值；不把手势结束伪装成新的外部Insert意图。
}
