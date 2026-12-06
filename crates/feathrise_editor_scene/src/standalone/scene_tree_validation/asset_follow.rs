//! 在原生编辑器中验证普通 GLB 画布与场景共用的跟随按钮和虚拟树。

use super::{
    ASSET_PATH, DIALOG, FIELD, MESH, RESULT, SEARCH, TOGGLE, click_control, enabled, named,
    pointer_click, request_screenshot, screenshot_ready, ui_visible, window, window_event,
};
use crate::{
    authoring::EditorAuthoringSession,
    resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState},
    ui::{
        asset_preview::{
            AssetPreviewState, AssetPreviewWorkspace, AssetTreeEyes, AssetViewportTreeSelection, DocumentState, OpenAssetPreview,
            gltf_tree::{Branch, Slot, TreeView, validation_file_index},
            project_browser_validation::{asset_row, project_row},
            rigging::RigAction,
            types::{AssetPreviewCamera, AssetPreviewCanvas, AssetPreviewModelViewport},
            validation_item_fields,
        },
        gltf_browser::{EditorGltfBrowserEntryKind, EditorGltfBrowserState, SceneTreeContents, SceneTreeRootRow, content::Kind},
        project_browser::ProjectBrowserState,
        scene_sidebar::{TreeRowToggle, TreeToggleControl},
        sidebars::{EditorNavigatorTab, EditorRightSidebarTab, EditorSidebarTab, SceneEditorSidebarState,
            SceneEditorSidebarTabButton, SceneEditorSidebarTabText},
    },
};
use bevy::{ecs::system::In, gltf::GltfMeshName, input_focus::InputFocus, math::DVec2,
    prelude::*, ui::InteractionDisabled, window::Ime};
use feathrise_editor_animation::workflow_validation::{AnimationCommand, original_button_state};
use serde_json::{Value, json};

const SCREENSHOT: &str = "scene-tree-asset-follow.png";
const FILE_SIDEBAR_SCREENSHOT: &str = "scene-tree-file-glb-sidebar.png";
const MAIN_SIDEBAR_SCREENSHOT: &str = "scene-tree-main-glb-sidebar.png";
const SEARCH_NODE: &str = "CoordinateParent";
const METADATA_NODE: &str = "Feathrise";
const SCENE_TREE_LABEL: &str = "场景树";
const GLB_TREE_LABEL: &str = "GLB树";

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
    Navigator { files: bool, frame: u8 },
    EnterAssets(u8),
    FileRow { folder: bool, frame: u8 },
    VerifyFileSidebar,
    CaptureFileSidebar,
    SelectMain(u8),
    VerifyMainSidebar,
    ExpandMain(u8),
    CaptureMainSidebar,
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
    VerifyReturned(usize),
}

pub(super) fn advance(world: &mut World, step: &mut Step) -> Result<Option<Value>, String> {
    *step = match *step {
        Step::Navigator { files, frame } => {
            let tab = if files { EditorNavigatorTab::Assets } else { EditorNavigatorTab::SceneTree };
            let Some(button) = world.query::<(Entity, &SceneEditorSidebarTabButton)>().iter(world)
                .find_map(|(entity, button)| (button.0 == EditorSidebarTab::Navigator(tab)
                    && ui_visible(world, entity)).then_some(entity)) else { return Ok(None); };
            click_control(world, button, frame)?.map_or(
                if files { Step::EnterAssets(0) } else { Step::SelectMain(0) },
                |frame| Step::Navigator { files, frame },
            )
        }
        Step::EnterAssets(frame) => {
            if world.resource::<ProjectBrowserState>().assets_visible() {
                Step::FileRow { folder: true, frame: 0 }
            } else {
                let Some(row) = project_row(world, "assets").filter(|&row| ui_visible(world, row)) else { return Ok(None); };
                click_control(world, row, frame)?.map_or(Step::EnterAssets(0), Step::EnterAssets)
            }
        }
        Step::FileRow { folder, frame } => {
            let path = if folder { "scene" } else { ASSET_PATH };
            let Some(row) = asset_row(world, path).filter(|&row| ui_visible(world, row)) else { return Ok(None); };
            click_control(world, row, frame)?;
            // 松手后等目标目录的真实行，原文件夹行此时可能已退出布局。
            match frame {
                2 if folder => Step::FileRow { folder: false, frame: 0 },
                2 => Step::VerifyFileSidebar,
                _ => Step::FileRow { folder, frame: frame + 1 },
            }
        }
        Step::VerifyFileSidebar => {
            if world.resource::<AssetPreviewWorkspace>().central_active {
                return Err("单击文件行不应打开中央 GLB 标签".into());
            }
            if !file_properties_visible(world, ASSET_PATH) || !sidebar_model_visible(world) || !asset_camera_active(world) {
                return Ok(None);
            }
            // 先确认夹具网格进入相机可见集合，再请求截图。
            if !source_mesh(world).and_then(|mesh| world.get::<ViewVisibility>(mesh)).is_some_and(|visible| visible.get()) {
                return Ok(None);
            }
            // 检查隐藏布局中的编辑入口，不把滚动区裁掉的按钮当作已经收起。
            let rigging = world.query::<(&RigAction, &ComputedNode)>().iter(world)
                .any(|(action, node)| matches!(action, RigAction::Launch | RigAction::ChooseProjectMotion) && !node.is_empty());
            if rigging || [AnimationCommand::CreateClip, AnimationCommand::ToggleEditing]
                .into_iter().any(|action| original_button_state(world, action).is_some())
            {
                return Err("文件列表的 GLB 小预览仍显示绑骨或动画编辑控件".into());
            }
            request_screenshot(world, FILE_SIDEBAR_SCREENSHOT)?;
            Step::CaptureFileSidebar
        }
        Step::CaptureFileSidebar => {
            if !screenshot_ready(world)? { return Ok(None); }
            Step::Navigator { files: false, frame: 0 }
        }
        Step::SelectMain(frame) => {
            let Some(root) = named(world, "主场景根") else { return Ok(None); };
            click_control(world, root, frame)?.map_or(Step::VerifyMainSidebar, Step::SelectMain)
        }
        Step::VerifyMainSidebar => {
            let Some(main) = world.resource::<EditorAuthoringSession>().draft.as_ref().map(|draft| draft.placements_path())
                else { return Ok(None); };
            if !file_properties_visible(world, &main) || !tree_tab_has_label(world, SCENE_TREE_LABEL) {
                return Ok(None);
            }
            // 先见到主场景的新属性，再检查被替换的文件预览，防止将未处理的点击误算通过。
            if sidebar_model_visible(world) || asset_camera_active(world) { return Ok(None); }
            let Ok(contents) = world.query_filtered::<&Node, With<SceneTreeContents>>().single(world)
                else { return Ok(None); };
            if contents.display == Display::None {
                Step::ExpandMain(0)
            } else {
                if !verify_main_metadata_hidden(world, &main)? { return Ok(None); }
                request_screenshot(world, MAIN_SIDEBAR_SCREENSHOT)?;
                Step::CaptureMainSidebar
            }
        }
        Step::ExpandMain(frame) => {
            let Some(root) = named(world, "主场景根") else { return Ok(None); };
            let arrow = super::super::row_arrow(world, root)?;
            click_control(world, arrow, frame)?.map_or(Step::VerifyMainSidebar, Step::ExpandMain)
        }
        Step::CaptureMainSidebar => {
            if !screenshot_ready(world)? { return Ok(None); }
            Step::Open
        }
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
            if !tree_tab_has_label(world, GLB_TREE_LABEL) || !visible_source_metadata(world, revision) {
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
            Step::VerifyReturned(raw)
        }
        Step::VerifyReturned(raw) => {
            if !tree_tab_has_label(world, SCENE_TREE_LABEL) { return Ok(None); }
            return Ok(Some(json!({"disabled_kept_collapsed":true, "mesh_selected":MESH,
                "raw":raw, "screenshot":SCREENSHOT, "scene0_eye":true, "search_selected_node":SEARCH_NODE,
                "tree_document_scope": {"scene_label":SCENE_TREE_LABEL, "glb_label":GLB_TREE_LABEL,
                    "returned_scene_label":SCENE_TREE_LABEL, "main_metadata_hidden":true, "source_metadata_visible":true},
                "sidebar": {"file_glb_preview": true, "file_glb_tools_hidden": true, "main_glb_preview_hidden": true}})));
        }
    };
    Ok(None)
}

fn tree_tab_has_label(world: &mut World, expected: &str) -> bool {
    world.query_filtered::<(Entity, &ChildOf, &Text), With<SceneEditorSidebarTabText>>().iter(world)
        .any(|(entity, parent, text)| text.as_str() == expected && ui_visible(world, entity)
            && world.get::<SceneEditorSidebarTabButton>(parent.parent()).is_some_and(|tab|
                tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree)))
}

fn verify_main_metadata_hidden(world: &World, path: &str) -> Result<bool, String> {
    let path = world.resource::<DocumentState>().asset_root().join(path);
    let entries = &world.resource::<EditorGltfBrowserState>().entries;
    if entries.is_empty() || crate::ui::gltf_browser::validation_file_index(world, &path).is_none() {
        return Ok(false);
    }
    // 在独占夹具中先检查真实写入的空节点，再检查已发布行，避免把未加载或滚出视区算作隐藏。
    let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
    let glb = bevy::gltf::gltf::Glb::from_slice(&bytes).map_err(|error| error.to_string())?;
    let document: Value = serde_json::from_slice(&glb.json).map_err(|error| error.to_string())?;
    let present = document["scenes"][0]["nodes"].as_array().into_iter().flatten()
        .filter_map(|root| document["nodes"].get(root.as_u64()? as usize))
        .any(|node| node["name"] == METADATA_NODE && node["mesh"].is_null()
            && node["extras"]["feathrise_scene_id"].is_string()
            && node["extras"]["feathrise_scene_version"].is_number());
    if !present {
        return Err("主场景 GLB 夹具缺少 Feathrise 元数据根节点".into());
    }
    if entries.iter().any(|row|
        row.depth == 0 && row.display_name == METADATA_NODE
            && matches!(row.kind, EditorGltfBrowserEntryKind::FileContent(_)))
    {
        return Err("主场景 GLB 树仍发布 Feathrise 元数据根节点".into());
    }
    Ok(true)
}

fn visible_source_metadata(world: &mut World, revision: u64) -> bool {
    let path = world.resource::<DocumentState>().asset_root().join(ASSET_PATH);
    world.query::<(Entity, &Slot)>().iter(world).any(|(entity, slot)| {
        let Some((current, raw, _, _)) = slot.bound else { return false; };
        current == revision && ui_visible(world, entity)
            && super::super::row_name(world, entity).and_then(|label| world.get::<Text>(label))
                .is_some_and(|text| text.as_str() == METADATA_NODE)
            && validation_file_index(world, &path).and_then(|index| index.get(raw)).is_some_and(|row|
                row.kind == Kind::Node && row.name == METADATA_NODE)
    })
}

fn file_properties_visible(world: &mut World, path: &str) -> bool {
    if world.resource::<SceneEditorSidebarState>().right != EditorRightSidebarTab::Assets
        || world.resource::<SceneEditorState>().selected_asset.as_deref() != Some(path)
    { return false; }
    let fields = validation_item_fields(world);
    let name = path.rsplit('/').next().unwrap_or(path);
    fields.iter().any(|field| field == name) && fields.contains(&format!("assets/{path}"))
}

fn sidebar_model_visible(world: &mut World) -> bool {
    world.query_filtered::<Entity, With<AssetPreviewModelViewport>>().iter(world)
        .any(|entity| ui_visible(world, entity))
}

fn asset_camera_active(world: &mut World) -> bool {
    world.query_filtered::<&Camera, With<AssetPreviewCamera>>().iter(world).any(|camera| camera.is_active)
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
