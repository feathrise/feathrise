//! 复用原场景树文件选择后的作者记录、可见树行和实际网格，核对新进程恢复同一个 GLB。

use super::{
    ASSET_PATH, EditorGltfBrowserEntryKind, EditorGltfBrowserState, GLB_ICON, MESH,
    branch_collapsed, click_control, creation::ROOT_FOLDER, folder_row, open_scene_tree, preflight,
    row_has_icon, row_name, scene_row, tree_branch_arrow,
};
use crate::authoring::EditorAuthoringSession;
use crate::viewport::tool_preview::AuthorToolFrame;
use bevy::{gltf::GltfMeshName, mesh::skinning::SkinnedMesh, prelude::*};
use feathrise_author_tools::AuthorTool;
use feathrise_scene::ScenePlacementInstance;
use feathrise_scene_content::{SceneId, ScenePlacementRecord};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Check {
    folder_click: u8,
    placement_click: u8,
}

pub(super) fn skinned() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("skinned-glb")
}

pub(super) fn humanoid() -> bool {
    std::env::var("FEATHRISE_SCENE_RIG_VALIDATION").as_deref() == Ok("1")
}

pub(super) fn asset_path() -> &'static str {
    if skinned() { "scene/skinned_animated_rig.glb" }
    else if humanoid() { "scene/actor.glb" }
    else { ASSET_PATH }
}

pub(in crate::standalone) fn record(world: &World) -> Option<&ScenePlacementRecord> {
    let draft = world
        .get_resource::<EditorAuthoringSession>()?
        .draft
        .as_ref()?;
    if draft.scene_id.as_str() != "M1-SAMPLE"
        || !draft.object_folders.contains(ROOT_FOLDER)
        || draft.object_folders.parent(ROOT_FOLDER).is_some()
    {
        return None;
    }
    let mut members = draft
        .placements
        .placements
        .iter()
        .filter(|record| record.editor.group == ROOT_FOLDER);
    let record = members.next()?;
    (members.next().is_none() && record.asset_path == asset_path() && record.asset_target.is_scene0())
        .then_some(record)
}

pub(super) fn visible_proof(world: &mut World, check: &mut Check) -> Result<Option<Value>, String> {
    let Some(folder) = folder_row(world, ROOT_FOLDER) else {
        return Ok(None);
    };
    // 新进程可能默认收起文件夹。经真实展开箭头发送鼠标移动、按下和释放，等布局发布再取证。
    if check.folder_click < 3 && (check.folder_click > 0 || branch_collapsed(world, ROOT_FOLDER)?) {
        let Some(arrow) = tree_branch_arrow(world, folder) else {
            return Ok(None);
        };
        check.folder_click = click_control(world, arrow, check.folder_click)?.unwrap_or(3);
        return Ok(None);
    }

    let Some(record) = record(world) else {
        return Ok(None);
    };
    let id = record.id.clone();
    let nested = world.resource::<EditorGltfBrowserState>().entries.windows(2).any(|rows| {
        rows[0].depth == 0 && rows[1].depth == 1
            && matches!(&rows[0].kind, EditorGltfBrowserEntryKind::Group { name, count: 1, collapsed: false, .. }
                if name == ROOT_FOLDER)
            && matches!(&rows[1].kind, EditorGltfBrowserEntryKind::Placement { placement_id, glb: true, .. }
                if placement_id == &id)
    });
    let Some(row) = scene_row(world, &id, false).filter(|&row| row_has_icon(world, row, GLB_ICON)) else {
        return Ok(None);
    };
    if !nested {
        return Ok(None);
    }
    let skinned = skinned();
    if skinned && check.placement_click < 3 {
        let Some(name) = row_name(world, row) else { return Ok(None) };
        // 通过生产树行进入选中态，等待作者视口发布真实范围框。
        check.placement_click = click_control(world, name, check.placement_click)?.unwrap_or(3);
        return Ok(None);
    }
    if skinned {
        let target = format!("placement:M1-SAMPLE/{id}//");
        if world.resource::<EditorGltfBrowserState>().selected_placement_id.as_deref() != Some(id.as_str())
            || !world.resource::<AuthorToolFrame>().preview.items.iter().any(|item| {
                matches!(item, AuthorTool::Selection(border) if border.target == target)
            })
        {
            return Ok(None);
        }
    }

    // 读取实际生成的活动实例及原 GLB 的网格资产，避免将已读入的作者记录当成视口采用。
    let mut instances = world.query::<(Entity, &ScenePlacementInstance)>();
    let mut children = world.query::<&Children>();
    let meshes = world.resource::<Assets<Mesh>>();
    if !instances.iter(world).any(|(root, instance)| {
        instance.scene_id().as_str() == "M1-SAMPLE"
            && instance.id() == id
            && instance.asset_path() == asset_path()
            && instance.asset_target().is_scene0()
            && instance.is_active()
            && children.query(world).iter_descendants(root).any(|entity| {
                if !world.get::<Mesh3d>(entity).is_some_and(|mesh| meshes.contains(mesh.0.id())) {
                    return false;
                }
                if humanoid() { return true; } // 已核对本轮独占文件路径、摆放标识和真实 Mesh3d。
                if !skinned {
                    return world.get::<GltfMeshName>(entity).is_some_and(|name| name.0 == MESH);
                }
                world.get::<SkinnedMesh>(entity).is_some_and(|skin| !skin.joints.is_empty())
                    && world.get::<InheritedVisibility>(entity).is_some_and(|visibility| visibility.get())
            })
    }) {
        return Ok(None);
    }

    let mut proof = json!({
        "chosen_glb": {"id": id, "asset_path": asset_path(), "group": ROOT_FOLDER},
        "visible_tree_row": true,
        "rendered_instance": true
    });
    if skinned {
        proof["skinned_selection_border"] = Value::Bool(true);
        let Some(positions) = super::native_mesh::instance_positions_at(world, &id, asset_path()) else { return Ok(None); };
        proof["skinned_positions"] = json!(positions);
    }
    Ok(Some(proof))
}

pub(super) fn reopened(world: &mut World, project: &Path, scene: &SceneId) -> Option<Value> {
    if !world.contains_resource::<Check>() {
        preflight(project, scene).ok()?;
        world.init_resource::<Check>();
    }
    if !open_scene_tree(world).ok()? {
        return None;
    }
    world.resource_scope(|world, mut check: Mut<Check>| {
        visible_proof(world, &mut check).ok().flatten()
    })
}
