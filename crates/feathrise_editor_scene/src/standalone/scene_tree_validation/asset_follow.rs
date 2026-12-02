//! 在原生编辑器中验证普通 GLB 画布与场景共用的跟随按钮和虚拟树。

use super::{
    ASSET_PATH, DIALOG, FIELD, MESH, RESULT, SEARCH, TOGGLE, click_control, enabled, named,
    pointer_click, request_screenshot, screenshot_ready, ui_visible, window, window_event,
};
use crate::{
    resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState},
    ui::{
        asset_preview::{
            AssetPreviewState, AssetTreeEyes, AssetViewportTreeSelection, DocumentState, OpenAssetPreview,
            gltf_tree::{Branch, Slot, TreeView, validation_file_index},
            types::{AssetPreviewCamera, AssetPreviewCanvas},
        },
        gltf_browser::{SceneTreeRootRow, content::Kind},
        scene_sidebar::{TreeRowToggle, TreeToggleControl},
        sidebars::SceneEditorSidebarState,
    },
};
use bevy::{ecs::system::In, gltf::GltfMeshName, input_focus::InputFocus, math::DVec2,
    prelude::*, ui::InteractionDisabled, window::Ime};
use serde_json::{Value, json};

const SCREENSHOT: &str = "scene-tree-asset-follow.png";
const SEARCH_NODE: &str = "CoordinateParent";

// 根全隐后允许点亮真实网格，部分显示时再点根恢复全显。
const EYES: [(bool, MouseButton, (bool, bool), bool); 7] = [
    (true, MouseButton::Left, (false, false), false),
    (false, MouseButton::Left, (false, true), true),
    (true, MouseButton::Left, (true, false), true),
    (false, MouseButton::Left, (true, true), false),
    (false, MouseButton::Left, (true, false), true),
    (false, MouseButton::Right, (false, true), true),
    (true, MouseButton::Left, (true, false), true),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::standalone::validation_fixture) enum Step {
    Open,
    Collapse { search: bool, frame: u8 },
    Pick { following: bool, frame: u8 },
    VerifyDisabled,
    Toggle { enable: bool, frame: u8 },
    VerifySelected,
    EyeAction { case: usize, frame: u8 },
    EyeVerify(usize),
    Screenshot,
    OpenSearch(u8),
    TypeSearch,
    ChooseResult(u8),
    Return,
}

pub(super) fn advance(world: &mut World, step: &mut Step) -> Result<Option<Value>, String> {
    *step = match *step {
        Step::Open => {
            if world.resource::<SceneEditorNumericScrubMouseGuard>().blocked() { return Ok(None); }
            world.resource_mut::<SceneEditorState>().selected_asset = Some(ASSET_PATH.into());
            world.resource_mut::<SceneEditorSidebarState>().reveal_asset_properties();
            world.write_message(OpenAssetPreview { path: ASSET_PATH.into() });
            Step::Collapse { search: false, frame: 0 }
        }
        Step::Collapse { search, frame } => {
            let Some((collapsed, revision)) = world.run_system_cached(current_tree).ok().flatten() else { return Ok(None); };
            if collapsed {
                if search { Step::OpenSearch(0) } else { Step::Pick { following: false, frame: 0 } }
            } else {
                let Some(arrow) = world.query::<(Entity, &Branch)>().iter(world).find_map(|(entity, branch)|
                    (branch.bound == Some((revision, usize::MAX)) && ui_visible(world, entity)).then_some(entity))
                    else { return Ok(None); };
                Step::Collapse { search, frame: click_control(world, arrow, frame)?.unwrap_or(0) }
            }
        }
        Step::Pick { following, frame } => {
            if enabled(world) != following { return Err("普通 GLB 共用跟随按钮未切换到期待状态".into()); }
            let Some(point) = mesh_pixel(world) else { return Ok(None); };
            let mut pointer = Some((point, frame));
            let window = window(world)?;
            if pointer_click(world, &mut pointer, window, point, MouseButton::Left) {
                if following { Step::VerifySelected } else { Step::VerifyDisabled }
            } else { Step::Pick { following, frame: pointer.expect("点击仍有后续帧").1 } }
        }
        Step::VerifyDisabled => {
            if !world.run_system_cached(current_tree).ok().flatten().is_some_and(|(collapsed, _)| collapsed)
                || world.resource::<AssetViewportTreeSelection>().revision != 0
            {
                return Err("普通 GLB 关闭跟随时，画布点击展开了原树或发出了定位".into());
            }
            Step::Toggle { enable: true, frame: 0 }
        }
        Step::Toggle { enable, frame } => {
            let Some(button) = named(world, TOGGLE) else { return Ok(None); };
            let next = click_control(world, button, frame)?;
            next.map_or(if enable { Step::Pick { following: true, frame: 0 } }
                else { Step::Collapse { search: true, frame: 0 } }, |frame| Step::Toggle { enable, frame })
        }
        Step::VerifySelected => {
            let pick = world.resource::<AssetViewportTreeSelection>();
            if pick.path != ASSET_PATH { return Ok(None); }
            let raw = pick.raw;
            let Some((false, revision)) = world.run_system_cached(current_tree).ok().flatten() else { return Ok(None); };
            let visible = world.query::<(Entity, &Slot)>().iter(world).find_map(|(entity, slot)| {
                let (live, index, offset, _) = slot.bound?;
                (live == revision && raw == index && ui_visible(world, entity)).then_some(offset)
            });
            if !matches!(source_kind(world, raw), Some(Kind::Mesh(_)))
                || !visible.is_some_and(|offset| world.run_system_cached_with(selected_row, (raw, offset, MESH)).unwrap_or(false)) {
                return Ok(None);
            }
            Step::EyeAction { case: 0, frame: 0 }
        }
        Step::EyeAction { case, frame } => {
            let (root, button, _, _) = EYES[case];
            let raw = world.resource::<AssetViewportTreeSelection>().raw;
            let Some(eye) = eye_control(world, root, raw) else { return Ok(None); };
            let (window, point) = super::pointer_context(world, eye)?;
            let mut pointer = Some((point, frame));
            if pointer_click(world, &mut pointer, window, point, button) {
                Step::EyeVerify(case)
            } else {
                Step::EyeAction { case, frame: pointer.expect("眼睛点击仍有后续帧").1 }
            }
        }
        Step::EyeVerify(case) => {
            let (_, _, expected, visible) = EYES[case];
            if world.run_system_cached(root_eye_state).ok().flatten() != Some(expected)
                || source_mesh(world).and_then(|entity| world.get::<InheritedVisibility>(entity))
                    .map(|visibility| visibility.get()) != Some(visible)
            {
                return Ok(None);
            }
            if case + 1 < EYES.len() {
                Step::EyeAction { case: case + 1, frame: 0 }
            } else {
                request_screenshot(world, SCREENSHOT)?;
                Step::Screenshot
            }
        }
        Step::Screenshot => {
            if !screenshot_ready(world)? { return Ok(None); }
            Step::Toggle { enable: false, frame: 0 }
        }
        Step::OpenSearch(frame) => {
            let Some(button) = named(world, SEARCH) else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::TypeSearch, Step::OpenSearch)
        }
        Step::TypeSearch => {
            let Some(field) = named(world, FIELD) else { return Ok(None); };
            if world.resource::<InputFocus>().get() != Some(field) { return Ok(None); }
            let window = window(world)?;
            window_event(world, Ime::Commit { window, value: SEARCH_NODE.to_owned() });
            Step::ChooseResult(0)
        }
        Step::ChooseResult(frame) => {
            let Some(result) = named(world, RESULT) else { return Ok(None); };
            if !world.get::<Children>(result).and_then(|children| children.first())
                .and_then(|&label| world.get::<Text>(label)).is_some_and(|label| label.0.contains(SEARCH_NODE))
            { return Err("普通 GLB 查找未给出夹具父节点".into()); }
            click_control(world, result, frame)?;
            if frame == 2 { Step::Return } else { Step::ChooseResult(frame + 1) }
        }
        Step::Return => {
            if enabled(world) { return Err("独立 GLB 未关闭共用跟随开关".into()); }
            if named(world, DIALOG).is_some() { return Ok(None); }
            let Some((false, revision)) = world.run_system_cached(current_tree).ok().flatten() else { return Ok(None); };
            // 先折叠根，再通过搜索结果选中另一节点。既验证重新展开，也避免复用之前的视口选中。
            let rows: Vec<_> = world.query::<(Entity, &Slot)>().iter(world).filter_map(|(entity, slot)| {
                let (current, raw, offset, _) = slot.bound?;
                (current == revision && ui_visible(world, entity)).then_some((raw, offset))
            }).collect();
            if !rows.into_iter().any(|(raw, offset)| source_kind(world, raw) == Some(Kind::Node)
                && world.run_system_cached_with(selected_row, (raw, offset, SEARCH_NODE)).unwrap_or(false)) { return Ok(None); }
            let raw = world.resource::<AssetViewportTreeSelection>().raw;
            // 恢复原场景标签，后续保存仍使用场景作者入口。
            crate::standalone::viewport_projection::return_from_central_glb(world);
            world.resource_mut::<SceneEditorSidebarState>().reveal_scene_properties();
            return Ok(Some(json!({"disabled_kept_collapsed":true, "mesh_selected":MESH,
                "raw":raw, "screenshot":SCREENSHOT, "scene0_eye":true, "search_selected_node":SEARCH_NODE})));
        }
    };
    Ok(None)
}

/// 同名的节点、网格或图元沿用公共行池；用当前文件的目录确认实际选中类型。
fn source_kind(world: &World, raw: usize) -> Option<Kind> {
    let path = world.resource::<DocumentState>().asset_root().join(ASSET_PATH);
    Some(validation_file_index(world, &path)?.get(raw)?.kind)
}

fn current_tree(tree: TreeView) -> Option<(bool, u64)> {
    (tree.path() == Some(ASSET_PATH) && tree.len() > 0).then_some((tree.collapsed(), tree.revision()))
}

fn selected_row(In((raw, offset, name)): In<(usize, usize, &'static str)>, tree: TreeView) -> bool {
    tree.row(offset).is_some_and(|row| row.raw == raw && row.selected)
        && tree.label(raw, Default::default()).is_some_and(|(label, _)| label.contains(name))
}

fn root_eye_state(tree: TreeView, preview: Res<AssetPreviewState>, eyes: Res<AssetTreeEyes>) -> Option<(bool, bool)> {
    eyes.root_state(&tree, &preview)
}

fn eye_control(world: &mut World, root: bool, raw: usize) -> Option<Entity> {
    world.query_filtered::<(Entity, &TreeToggleControl, &ChildOf), Without<InteractionDisabled>>()
        .iter(world).find_map(|(entity, toggle, parent)| {
            if toggle.0 != TreeRowToggle::Visibility || !ui_visible(world, entity) { return None; }
            let row = parent.parent();
            (world.get::<SceneTreeRootRow>(row).is_some() == root
                && world.get::<Slot>(row)?.bound.is_some_and(|(_, index, ..)| root || index == raw))
                .then_some(entity)
        })
}

fn source_mesh(world: &mut World) -> Option<Entity> {
    let root = world.resource::<AssetPreviewState>().scene_root()?;
    let mut hierarchy = world.query::<&Children>();
    hierarchy.query(world).iter_descendants(root)
        .find(|&entity| world.get::<GltfMeshName>(entity).is_some_and(|name| name.0 == MESH))
}

fn mesh_pixel(world: &mut World) -> Option<DVec2> {
    let entity = source_mesh(world)?;
    world.get::<InheritedVisibility>(entity)?.get().then_some(())?;
    // 使用独占夹具原网格内一点并避开两三角形的共享对角线。
    let point = world.get::<GlobalTransform>(entity)?.transform_point(Vec3::new(0.37, 1.19, 0.0));
    let (camera, pose) = world.query_filtered::<(&Camera, &GlobalTransform), With<AssetPreviewCamera>>().single(world).ok()?;
    if !camera.is_active { return None; }
    let normalized = camera.world_to_viewport(pose, point).ok()? / camera.logical_viewport_size()?;
    if normalized.min_element() <= 0.0 || normalized.max_element() >= 1.0 { return None; }
    let (node, transform) = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<AssetPreviewCanvas>>().single(world).ok()?;
    (node.size().min_element() > 0.0).then(|| (transform.translation + (normalized - 0.5) * node.size()).as_dvec2())
}
