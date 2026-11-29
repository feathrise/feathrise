//! 复用原场景树文件选择后的作者记录、可见树行和实际网格，核对新进程恢复同一个 GLB。

use super::{
    ASSET_PATH, EditorGltfBrowserEntryKind, EditorGltfBrowserState, GLB_ICON, MESH,
    branch_collapsed, click_control, creation::ROOT_FOLDER, folder_row, open_scene_tree, preflight,
    row_has_icon, row_name, scene_row, tree_branch_arrow,
};
use crate::authoring::EditorAuthoringSession;
use crate::components::SceneEditorSelectedPlacementHighlight;
use bevy::{gltf::GltfMeshName, mesh::skinning::SkinnedMesh, prelude::*};
use feathrise_scene::ScenePlacementInstance;
use feathrise_scene_content::{SceneId, ScenePlacementRecord};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Check {
    folder_click: u8,
    placement_click: u8,
}

fn skinned() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("skinned-glb")
}

pub(super) fn asset_path() -> &'static str {
    if skinned() { "scene/skinned_animated_rig.glb" } else { ASSET_PATH }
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
        // 通过生产树行进入选中态，使透明覆盖走实际 PBR 绘制。
        check.placement_click = click_control(world, name, check.placement_click)?.unwrap_or(3);
        return Ok(None);
    }
    if skinned && world.resource::<EditorGltfBrowserState>().selected_placement_id.as_deref() != Some(id.as_str()) {
        return Ok(None);
    }

    // 读取实际生成的活动实例及原 GLB 的网格资产，避免将已读入的作者记录当成视口采用。
    let mut instances = world.query::<(Entity, &ScenePlacementInstance)>();
    let mut children = world.query::<&Children>();
    let mut highlights = world.query_filtered::<
        (&Mesh3d, &SkinnedMesh, &InheritedVisibility, &ChildOf),
        With<SceneEditorSelectedPlacementHighlight>,
    >();
    let meshes = world.resource::<Assets<Mesh>>();
    if !instances.iter(world).any(|(root, instance)| {
        instance.scene_id().as_str() == "M1-SAMPLE"
            && instance.id() == id
            && instance.asset_path() == asset_path()
            && instance.asset_target().is_scene0()
            && instance.is_active()
            && children.query(world).iter_descendants(root).any(|entity| {
                if world.get::<SceneEditorSelectedPlacementHighlight>(entity).is_some() {
                    return false;
                }
                let Some(mesh) = world.get::<Mesh3d>(entity).filter(|mesh| meshes.contains(mesh.0.id())) else {
                    return false;
                };
                if !skinned {
                    return world.get::<GltfMeshName>(entity).is_some_and(|name| name.0 == MESH);
                }
                let Some(skin) = world.get::<SkinnedMesh>(entity).filter(|skin| !skin.joints.is_empty()) else {
                    return false;
                };
                highlights.iter(world).any(|(overlay, binding, visibility, parent)| {
                    visibility.get() && overlay.0 == mesh.0
                        && world.get::<ChildOf>(entity).is_some_and(|source| source.parent() == parent.parent())
                        && binding.joints == skin.joints && binding.inverse_bindposes == skin.inverse_bindposes
                })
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
        proof["skinned_highlight"] = Value::Bool(true);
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
