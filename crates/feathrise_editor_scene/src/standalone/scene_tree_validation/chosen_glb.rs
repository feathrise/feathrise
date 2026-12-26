//! 复用原场景树文件选择后的作者记录、可见树行和实际网格，核对新进程恢复同一个 GLB。

use super::{
    ASSET_PATH, EditorGltfBrowserEntryKind, EditorGltfBrowserState, GLB_ICON, MESH,
    ButtonState, branch_collapsed, control_pointer, creation::ROOT_FOLDER, folder_row, mouse,
    move_cursor, open_scene_tree, preflight, row_has_icon, row_name, scene_row, tree_branch_arrow,
    tree_pointer_at,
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
    pressed_in: Option<Entity>,
    placement_clicked: bool,
    waiting: &'static str,
}

impl Check {
    fn wait(&mut self, reason: &'static str) -> Result<Option<Value>, String> {
        if self.waiting != reason {
            eprintln!("场景树 GLB 验收等待{reason}");
            self.waiting = reason;
        }
        Ok(None)
    }

    /// 树的虚拟行可能在移入后重新绑定。只在本帧布局、窗口指针和真实悬停一致时按下。
    fn press(&mut self, world: &mut World, button: Entity, hit: Entity) -> Result<(), String> {
        let (window, point) = control_pointer(world, hit)?;
        if tree_pointer_at(world, window, Some(button), point) {
            mouse(world, window, ButtonState::Pressed);
            self.pressed_in = Some(window);
        } else {
            move_cursor(world, window, point);
        }
        Ok(())
    }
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
    // 即使按下后原行已经消失，也要向原窗口释放。下一帧只认业务回执，失效的点击可重新命中。
    if let Some(window) = check.pressed_in.take() {
        mouse(world, window, ButtonState::Released);
        return Ok(None);
    }
    let Some(folder) = folder_row(world, ROOT_FOLDER) else {
        return check.wait("根目录行进入视区");
    };
    // 旧目录在异步重建时仍可见，但生产系统会禁用箭头，不能对旧的折叠状态重复操作。
    let Some(arrow) = tree_branch_arrow(world, folder) else {
        return check.wait("根目录展开按钮绑定当前树");
    };
    if branch_collapsed(world, ROOT_FOLDER)? {
        check.press(world, arrow, arrow)?;
        return check.wait("根目录展开回执");
    }

    let Some(record) = record(world) else {
        return check.wait("根目录下唯一的完整场景摆放记录");
    };
    let id = record.id.clone();
    let nested = world.resource::<EditorGltfBrowserState>().entries.windows(2).any(|rows| {
        rows[0].depth == 0 && rows[1].depth == 1
            && matches!(&rows[0].kind, EditorGltfBrowserEntryKind::Group { name, count: 1, collapsed: false, .. }
                if name == ROOT_FOLDER)
            && matches!(&rows[1].kind, EditorGltfBrowserEntryKind::Placement { placement_id, glb: true, .. }
                if placement_id == &id)
    });
    if !nested {
        return check.wait("根目录和 GLB 子行按层级发布");
    }
    let Some(row) = scene_row(world, &id, false).filter(|&row| row_has_icon(world, row, GLB_ICON)) else {
        return check.wait("GLB 子行及图标进入视区");
    };
    let skinned = skinned();
    if skinned {
        let selected = world.resource::<EditorGltfBrowserState>().selected_placement_id.as_deref() == Some(id.as_str());
        if !check.placement_clicked || !selected {
            let Some(name) = row_name(world, row) else { return check.wait("蒙皮模型名称布局"); };
            check.press(world, row, name)?;
            check.placement_clicked = check.pressed_in.is_some();
            return check.wait("蒙皮模型树行选中回执");
        }
        let target = format!("placement:M1-SAMPLE/{id}//");
        if !world.resource::<AuthorToolFrame>().preview.items.iter().any(|item| {
            matches!(item, AuthorTool::Selection(border) if border.target == target)
        }) {
            return check.wait("作者视口发布蒙皮模型选框");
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
        return check.wait(if skinned { "活动实例的可见蒙皮网格及关节" } else { "活动实例的源网格" });
    }

    let mut proof = json!({
        "chosen_glb": {"id": id, "asset_path": asset_path(), "group": ROOT_FOLDER},
        "visible_tree_row": true,
        "rendered_instance": true
    });
    if skinned {
        proof["skinned_selection_border"] = Value::Bool(true);
        let Some(positions) = super::native_mesh::instance_positions_at(world, &id, asset_path()) else {
            return check.wait("蒙皮实例的可见源顶点");
        };
        proof["skinned_positions"] = json!(positions);
    }
    Ok(Some(proof))
}

pub(super) fn reopened(world: &mut World, project: &Path, scene: &SceneId) -> Option<Value> {
    if !world.contains_resource::<Check>() {
        preflight(project, scene).ok()?;
        world.init_resource::<Check>();
    }
    world.resource_scope(|world, mut check: Mut<Check>| {
        let result = open_scene_tree(world).and_then(|open| {
            if open || check.pressed_in.is_some() { visible_proof(world, &mut check) }
            else { check.wait("打开场景树页签") }
        });
        result.unwrap_or_else(|error| {
            if check.waiting != "重开控件" {
                eprintln!("场景树 GLB 重开等待控件：{error}");
                check.waiting = "重开控件";
            }
            None
        })
    })
}

#[test]
fn lost_press_releases_without_original_row_and_retargets_the_new_layout() {
    use bevy::{input::mouse::MouseButtonInput, ui::RelativeCursorPosition, window::{PrimaryWindow, WindowEvent}};
    use feathrise_editor_ui::UiInteraction;

    let mut world = World::new();
    world.init_resource::<Messages<MouseButtonInput>>();
    world.init_resource::<Messages<WindowEvent>>();
    world.init_resource::<Messages<CursorMoved>>();
    let window = world.spawn((Window::default(), PrimaryWindow)).id();
    let button = |x| (
        UiGlobalTransform::from(bevy::math::Affine2::from_translation(Vec2::new(x, 20.0))),
        UiInteraction::Hovered,
        RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) },
    );
    let mut check = Check::default();
    for x in [20.0, 80.0] {
        let row = world.spawn(button(x)).id();
        check.press(&mut world, row, row).unwrap();
        assert_eq!(check.pressed_in, None, "必须先移动到当前布局");
        check.press(&mut world, row, row).unwrap();
        assert_eq!(check.pressed_in, Some(window));
        world.despawn(row);
        assert_eq!(visible_proof(&mut world, &mut check).unwrap(), None);
        let states: Vec<_> = world.resource_mut::<Messages<MouseButtonInput>>().drain().map(|e| e.state).collect();
        assert_eq!(states, [ButtonState::Pressed, ButtonState::Released]);
    }
}
