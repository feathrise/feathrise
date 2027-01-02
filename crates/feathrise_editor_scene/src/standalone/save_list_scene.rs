//! F1 只驱动自有样例的原作者操作。清单、请求、磁盘回执和保存后采用仍由正式队列负责。

use super::{author_workflow_validation::blender_mesh, embedded_validation, validation_fixture};
use crate::{
    authoring::EditorAuthoringSession,
    ui::scene_context_menu::{SceneMenuAction, SceneObjectKey, queue_visible_scene_action},
};
use bevy::prelude::*;
use feathrise_scene::ScenePlacementInstance;
use feathrise_scene_content::{ScenePlacementAssetTarget, ScenePlacementRecord};
use serde_json::{Value, json};
use std::path::Path;

pub const SOURCE: &str = "scenes/M1-SAMPLE/models/f1-linked.glb";
const ID: &str = "f1-linked";
const MAIN: &str = "scenes/M1-SAMPLE/scene.glb";
const POSITION: [f32; 3] = [-4., 1., 0.];

pub(super) fn save_button_binding(world: &mut World) -> Option<(Entity, bool)> {
    let button = super::scene_format_validation::action_button(world, crate::types::EditorAction::Save)?;
    Some((button, crate::ui::asset_preview::documents::validation::bound_to_scene(world, button)))
}

pub fn save_button(world: &mut World) -> Result<Option<Entity>, String> {
    let Some((button, bound)) = save_button_binding(world) else { return Ok(None) };
    if !bound {
        return Err("保存清单指向场景，但顶栏保存按钮没有绑定该场景的当前修订".into());
    }
    Ok(Some(button))
}

/// 宿主核验工程归属后，在后台装入一份具有单个网格的原标准 GLB。
pub fn fixture() -> Result<(ScenePlacementRecord, Vec<u8>), String> {
    let (mut record, bytes) = blender_mesh::blender_source_fixture()?;
    record.id = ID.into();
    record.asset_path = SOURCE.into();
    Ok((record, bytes))
}

#[derive(Resource)]
struct Edit {
    undo: usize,
    added: Option<String>,
}

fn linked(records: &[ScenePlacementRecord]) -> Result<&ScenePlacementRecord, String> {
    records.iter().find(|r| r.id == ID && r.asset_path == SOURCE && r.asset_target.is_scene0())
        .ok_or_else(|| "本轮样例未挂接 F1 联动 GLB".into())
}

fn added(records: &[ScenePlacementRecord]) -> Result<&ScenePlacementRecord, String> {
    let mut matches = records.iter().filter(|r| r.translation == POSITION
        && matches!(r.asset_target, ScenePlacementAssetTarget::Cuboid { .. }));
    let record = matches.next().ok_or("场景缺少本轮添加的立方体")?;
    if matches.next().is_some() { return Err("样例立方体被重复添加".into()); }
    Ok(record)
}

/// 逐帧推进。两个作者命令分别采用后才交给宿主触发原保存入口。
pub fn edit(world: &mut World) -> Result<Option<Value>, String> {
    if !super::preview_ready_for(world, "M1-SAMPLE") { return Ok(None); }
    let probe = embedded_validation::probe(world)?;
    let session = world.resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().ok_or("作者场景尚未就绪")?;
    let records = &draft.placements.placements;
    linked(records)?;
    let Some(edit) = world.get_resource::<Edit>() else {
        // 首次载入可补齐旧版样例的字段。只接受原会话确认的纯迁移，不预存或清除脏位。
        if probe.undo_len != 0 || probe.redo_len != 0
            || probe.dirty && !session.current_draft_is_unedited_load_migration()
            || records.iter().any(|r| r.translation == POSITION)
            || !draft.source_glb_edits.is_empty()
        {
            return Err(format!("F1 需要未编辑的样例，场景修订 {}，脏位 {}，历史 {}/{}",
                probe.revision, probe.dirty, probe.undo_len, probe.redo_len));
        }
        embedded_validation::request_cuboid(world, POSITION)?;
        world.insert_resource(Edit { undo: probe.undo_len, added: None });
        return Ok(None);
    };
    let Some(id) = &edit.added else {
        if probe.undo_len == edit.undo { return Ok(None); }
        let id = added(records)?.id.clone();
        if probe.undo_len != edit.undo + 1 || probe.last_added_id.as_ref() != Some(&id) {
            return Err("作者历史未命中 F1 主场景创建".into());
        }
        if validation_fixture::open_scene_tree(world)?
            && blender_mesh::placement_row_in_view(world, ID)
            && queue_visible_scene_action(world, SceneMenuAction::NewGlbCuboid, |key| {
                matches!(key, SceneObjectKey::Placement { id, mesh: None, .. } if id == ID)
            })?
        {
            world.resource_mut::<Edit>().added = Some(id);
        }
        return Ok(None);
    };
    let Some(source) = draft.source_glb_edits.version(SOURCE) else { return Ok(None); };
    let meshes = source.file.meshes.iter().filter(|mesh| mesh.mesh_index.is_some()).count();
    if !probe.dirty || probe.undo_len != edit.undo + 2 || &added(records)?.id != id || meshes != 2 {
        return Err("F1 需要一次主场景创建和一次联动 GLB 网格创建".into());
    }
    Ok(Some(json!({"source":SOURCE, "added_id":id, "meshes":meshes, "revision":probe.revision,
        "save_sequence":probe.save_sequence, "undo_len":probe.undo_len, "dirty":probe.dirty})))
}

/// 保存后独立从两个文件核对主场景摆放与真实外部网格。只能由宿主后台任务调用。
pub fn disk(assets: &Path) -> Result<Value, String> {
    let read = |file: &str| std::fs::read(assets.join(file)).map_err(|e| format!("{file}：{e}"));
    let scene = feathrise_scene_glb::read_scene_placements(&read(MAIN)?, MAIN)?;
    linked(&scene.placements)?;
    let id = &added(&scene.placements)?.id;
    let glb = bevy::gltf::gltf::Gltf::from_slice(&read(SOURCE)?).map_err(|e| e.to_string())?;
    let meshes = glb.scenes().next().ok_or("联动 GLB 缺少 Scene0")?.nodes()
        .filter(|node| node.mesh().is_some()).count();
    if meshes != 2 { return Err("磁盘联动 GLB 缺少保存的网格".into()); }
    Ok(json!({"main":MAIN, "source":SOURCE, "added_id":id, "meshes":meshes}))
}

/// 新进程只读本轮加载出的干净作者文档和当前摆放实例，不借助上次的草稿或文件快照。
pub fn reopened(world: &mut World) -> Result<Option<Value>, String> {
    if !super::preview_ready_for(world, "M1-SAMPLE") { return Ok(None); }
    let probe = embedded_validation::probe(world)?;
    let mut instances = world.query::<(Entity, &ScenePlacementInstance)>();
    let session = world.resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().ok_or("作者场景尚未就绪")?;
    if probe.dirty || probe.undo_len != 0 || probe.redo_len != 0 || !draft.source_glb_edits.is_empty() {
        return Err("F1 重开后仍有未保存修改或旧历史".into());
    }
    // 重开没有旧作者预览根。正式活动实例须与本次加载记录的场景、ID、资产和姿态吻合。
    let source = linked(&draft.placements.placements)?;
    let cube = added(&draft.placements.placements)?;
    let mut active = |record| instances.iter(world).find_map(|(entity, instance)|
        (instance.is_active() && instance.matches_record(&draft.scene_id, record)).then_some(entity));
    let Some(root) = active(source) else { return Ok(None); };
    if !active(cube).is_some_and(|entity| feathrise_scene::builtin_placement_visual_ready(world, entity)) {
        return Ok(None);
    }
    let id = cube.id.clone();
    let meshes = world.query::<&Children>().query(world).iter_descendants(root)
        .filter(|&entity| world.get::<Mesh3d>(entity).is_some()).count();
    if meshes != 2 { return Ok(None); }
    Ok(Some(json!({"source":SOURCE, "added_id":id, "meshes":meshes, "dirty":probe.dirty,
        "undo_len":probe.undo_len, "redo_len":probe.redo_len})))
}
