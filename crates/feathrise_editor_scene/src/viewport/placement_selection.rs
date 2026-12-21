//! 中央视口已摆放Scene0网格的精确高亮、状态反馈与显式定位。
//!
//! 【功能设计】场景树选择以`SceneId + placement_id + node_path + mesh_name`作为稳定身份；
//! 视口点选只更新当前活动World实例的F12覆盖，场景树双击、右键菜单和快捷键共用定位请求。
//! 层级解析按固定操作预算跨帧推进，稳定帧只验证缓存根和有限primitive，不扫描全世界或Mesh顶点。

#[cfg(test)]
use bevy::camera::primitives::Aabb; // glTF加载器已经为每个primitive提供局部包围盒。
use bevy::prelude::*; // Resource、Handle、GlobalTransform与三维数学类型。
#[cfg(test)]
use feathrise_scene_content::SceneId; // 同名摆放ID只能在所属场景内构成同一选择。

use super::camera_math::{MAX_EXTENT_METERS, MIN_EXTENT_METERS};
use super::content_selection::{LayerCandidateState, LayerTarget}; // 统一候选悬停只覆盖表现，不改场景树选择。
use crate::authoring::{EditorAuthoringSession, is_builtin_mesh}; // 当前草稿场景身份和精确摆放预览根属于作者权威。
use crate::resources::SceneEditorState; // 关闭F12时选择表现必须完整隐藏。
use crate::types::EditorTool; // 编辑模式继续使用场景树正式网格选择。
use crate::ui::gltf_browser::{EditorGltfBrowserState, EditorGltfMeshSelection}; // Outliner公开完整稳定网格选择。
pub(crate) use feathrise_editor_scene_model::placement::selection::{
    LOOKUP_OPERATIONS_PER_FRAME, MAX_SELECTED_PRIMITIVES, PlacementMeshResolution,
    SelectedPlacementMeshIdentity, SelectedPlacementViewportState, primitive_source_node,
};

mod systems; // 活动根选择、固定预算层级解析、覆盖实体同步与相机定位。

pub(crate) use systems::{resolve_selected_placement_mesh, sync_selected_placement_viewport};
pub(crate) use systems::resolve_active_root;

const FOCUS_PADDING_SCALE: f32 = 1.25; // 三维物体定位后四周保留空间关系。
const FOCUS_PADDING_METERS: f32 = 2.0; // 小道具也至少保留两米观察边距。

/// 当前Outliner选择用于状态栏与运行时解析的小型快照。
#[derive(Clone, Debug)]
pub(super) struct SelectedPlacementMeshInfo {
    pub(super) identity: SelectedPlacementMeshIdentity, // 世界根、primitive和双击共用稳定身份。
    pub(super) valid: bool,                             // false时只显示诊断，不解析或伪造覆盖。
}

pub(super) use feathrise_editor_scene_model::selection::projection::{PlacementSelectionFrame, PlacementWorldBounds, transformed_placement_bounds};

/// 显式定位使用已确认选择；候选悬停只是视觉预览，不能成为导航目标。
pub(super) fn request_selected_focus(state: &mut SelectedPlacementViewportState, editor: &SceneEditorState, browser: &EditorGltfBrowserState,
    session: &EditorAuthoringSession, candidates: &LayerCandidateState) -> bool {
    let Some(info) = selected_placement_mesh_info(editor, browser, session, candidates, true) else { return false; };
    if !info.valid { return false; }
    state.focus_request = Some(info.identity);
    true
}

/// 从当前草稿和Outliner建立选择快照；纯读取不修改dirty、撤销或作者修订。
pub(super) fn selected_placement_mesh_info(
    editor: &SceneEditorState,
    browser: &EditorGltfBrowserState,
    session: &EditorAuthoringSession,
    candidates: &LayerCandidateState, // 只借用当前候选身份，避免克隆整个浏览器或场景。
    ignore_hover: bool, // 显式取景期间优先恢复已确认选择，不导航到临时悬停对象。
) -> Option<SelectedPlacementMeshInfo> {
    if !editor.open {
        return None; // 关闭F12时不保留可见网格选择表现。
    }
    let draft = session.draft.as_ref()?; // 没有当前草稿时不能把旧选择映射到玩法世界。
    // 重叠候选按摆放去重，但视口确认的源节点和树行选择共用下方的精确图元解析。
    // 悬停只预览整件，不能借用正式选区的节点；显式取景始终忽略悬停。
    let previewing = !ignore_hover && editor.tool == EditorTool::Inspect && candidates.hover.is_some();
    let whole = if ignore_hover {
        if editor.tool == EditorTool::Inspect && candidates.has_viewport_selection() {
            match candidates.selected.as_ref() { Some(LayerTarget::Placement(id)) => Some(id.as_str()), _ => return None }
        } else {
            // 此处只用于显式取景。树冻结的整实例要跨水域等工具解析完毕，普通覆盖继续按工具筛选。
            browser.selection.is_none().then_some(browser.selected_placement_id.as_deref()).flatten()
        }
    } else { displayed_whole_placement(editor.tool, browser, candidates) };
    if let Some(id) = whole
        && (previewing || !browser.transform_source_node().is_some_and(|mesh|
            mesh.placement_id == id && (mesh.valid || browser.unnamed_mesh(mesh).is_some())))
    {
        // 无网格的内置对象使用视口辅助线，跳过网格描边和来源查找。
        if browser.placement_record_index(id, session.placement_structure_revision)
            .and_then(|index| draft.placements.placements.get(index))
            .is_some_and(|record| record.id == id && record.asset_target.is_builtin() && !is_builtin_mesh(&record.asset_target)) {
            return None;
        }
        return Some(SelectedPlacementMeshInfo {
            identity: SelectedPlacementMeshIdentity {
                scene_id: draft.scene_id.clone(), // 不跨场景复用实例。
                placement_id: id.to_owned(),  // 冻结唯一活动实例ID。
                whole_instance: true,         // 与精确网格缓存隔离。
                unnamed_mesh: None,
                node_path: Vec::new(),        // 整实例不伪造路径。
                mesh_name: String::new(),     // 不限制部件名称。
            },
            valid: true,     // 后续活动根继续验证。
        });
    }
    let selection = if ignore_hover { browser.selection.as_ref() }
        else { displayed_mesh_selection(editor.tool, browser.selection.as_ref(), candidates) }?;
    if selection.is_source_folder() {
        return None; // 文件夹仅作为源层级的父节点，没有独立的网格高亮或取景目标。
    }
    let unnamed_mesh = browser.unnamed_mesh(selection);
    Some(SelectedPlacementMeshInfo {
        identity: SelectedPlacementMeshIdentity::from_selection(&draft.scene_id, selection, unnamed_mesh),
        valid: selection.valid || unnamed_mesh.is_some(),
    })
}

/// 场景树重复点根会清空候选，但整实例选择仍由浏览器稳定ID保留。
fn displayed_whole_placement<'a>(
    tool: EditorTool,                    // 仅选择模式使用统一候选。
    browser: &'a EditorGltfBrowserState, // 根选择不要求伪造mesh绑定。
    candidates: &'a LayerCandidateState, // 悬停只临时接管视觉。
) -> Option<&'a str> {
    if tool != EditorTool::Inspect {
        return (tool == EditorTool::PlaceAsset && browser.selection.is_none())
            .then_some(browser.selected_placement_id.as_deref()).flatten(); // 摆放工具的根选择也能按整实例聚焦。
    }
    if let Some(target) = candidates.hover.as_ref() {
        return match target {
            LayerTarget::Placement(id) => Some(id), // 临时整实例。
            _ => None,                              // 跨类型悬停不回退旧资产根。
        };
    }
    if candidates.has_viewport_selection()
        && let Some(LayerTarget::Placement(id)) = candidates.selected.as_ref()
    {
        return Some(id); // 候选记录所属摆放，具体源节点由浏览器的正式选择决定。
    }
    browser
        .selection
        .is_none()
        .then_some(browser.selected_placement_id.as_deref())
        .flatten() // 明确子网格才退出整实例。
}
/// 悬停其他类别时隐藏旧资产覆盖，悬停资产时只读取其真实命中网格。
fn displayed_mesh_selection<'a>(
    tool: EditorTool,                              // 只在选择模式采用统一候选预览。
    selected: Option<&'a EditorGltfMeshSelection>, // 正式场景树选择始终保持只读。
    candidates: &'a LayerCandidateState,           // 候选命中缓存提供受限的小型网格身份。
) -> Option<&'a EditorGltfMeshSelection> {
    if tool == EditorTool::Inspect
        && let Some(target) = candidates.hover.as_ref()
    {
        // 跨类别悬停不回退旧高亮。
        return match target {
            // 不改写正式选择和作者状态。
            LayerTarget::Placement(id) => candidates.placement_mesh_selection(id), // 缺失或直接primitive不冒充Scene0网格。
            _ => None, // 当前正在预览地表、植被、角色或水体。
        }; // 离开候选后自然重新使用正式选择。
    }
    selected // 普通场景树和编辑模式沿用原身份与双击行为。
}

/// 根据三维联合范围计算当前透视或正交视图共用的安全量程。
pub(super) fn placement_focus_extent(frame: PlacementSelectionFrame) -> f32 {
    let longest_axis = frame.size.max_element().max(0.1); // 退化薄片仍保持可用最小尺度。
    (longest_axis * FOCUS_PADDING_SCALE + FOCUS_PADDING_METERS)
        .clamp(MIN_EXTENT_METERS, MAX_EXTENT_METERS) // 仅用于双击定位的初始距离。
}

#[cfg(test)]
mod tests {
    use super::*; // 双击与仿射边界纯逻辑无需启动渲染器。

    #[test]
    fn direct_primitive_ticket_rejects_stale_or_ambiguous_selection() {
        let scene = SceneId::parse("TEST").unwrap();
        let mut world = World::new();
        let root = world.spawn_empty().id();
        let primitive = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let identity = SelectedPlacementMeshIdentity {
            scene_id: scene.clone(), placement_id: "main".into(), whole_instance: true,
            unnamed_mesh: None,
            node_path: vec![], mesh_name: String::new(),
        };
        let mut state = SelectedPlacementViewportState {
            resolved_identity: Some(identity), root_entity: Some(root), source_entities: vec![primitive],
            resolution: PlacementMeshResolution::Ready, ..default()
        };
        assert_eq!(state.exact_direct_primitive(&scene, "main"), Some((root, primitive)));
        assert_eq!(state.exact_direct_primitive(&scene, "other"), None);
        assert_eq!(state.exact_direct_primitive(&SceneId::parse("OTHER").unwrap(), "main"), None);
        state.previewing = true;
        assert_eq!(state.exact_direct_primitive(&scene, "main"), None);
        state.previewing = false;
        state.source_entities.push(other);
        assert_eq!(state.exact_direct_primitive(&scene, "main"), None);
        assert_eq!(state.direct_mesh_witness(&scene, "main"), Some((root, primitive)));
        assert_eq!(state.direct_mesh_witness(&scene, "other"), None);
        state.source_entities.pop();
        state.resolution = PlacementMeshResolution::Resolving;
        assert_eq!(state.exact_direct_primitive(&scene, "main"), None);
        assert_eq!(state.direct_mesh_witness(&scene, "main"), None);
    }

    fn selection(placement_id: &str, mesh_name: &str) -> EditorGltfMeshSelection {
        EditorGltfMeshSelection {
            placement_id: placement_id.to_owned(), // 测试稳定实例ID。
            node_path: vec!["场景根".to_owned(), "对象".to_owned()], // 完整显式对象路径。
            mesh_name: mesh_name.to_owned(),       // 同路径不同网格必须隔离双击。
            mesh_index: Some(0),                   // 诊断索引不参与身份比较。
            node_index: None,
            valid: true,                           // 测试目标允许世界解析。
            empty_source_folder: false,
        }
    }

    #[test] // 跨类型悬停只遮蔽资产表现，离开后恢复同一个正式网格引用。
    fn candidate_hover_preserves_formal_mesh_selection() {
        let selected = selection("tree-1", "leaves"); // 场景树当前正式目标。
        let mut candidates = LayerCandidateState::default(); // 无需加载场景或复制浏览器。
        candidates.hover = Some(LayerTarget::Surface("ground-1".to_owned())); // 预览其他类别。
        assert!(
            displayed_mesh_selection(EditorTool::Inspect, Some(&selected), &candidates).is_none()
        ); // 不残留原资产高亮。
        assert!(std::ptr::eq(
            displayed_mesh_selection(EditorTool::Raise, Some(&selected), &candidates).unwrap(),
            &selected
        )); // 编辑模式不消费旧候选预览。
        candidates.hover = None; // 鼠标离开列表恢复已确认目标。
        assert!(std::ptr::eq(
            displayed_mesh_selection(EditorTool::Inspect, Some(&selected), &candidates).unwrap(),
            &selected
        )); // 恢复原引用，没有正式状态写入。
    }

    #[test] // 临时解析不能更换正式待定位身份。
    fn hover_resolution_keeps_formal_focus_request() {
        let scene_id = SceneId::parse("MAP-placement-hover").expect("测试场景ID合法"); // 当前场景。
        let expected = Some(SelectedPlacementMeshIdentity::from_selection(&scene_id, &selection("tree-1", "leaves"), None));
        let mut state = SelectedPlacementViewportState { previewing: true, focus_request: expected.clone(), ..default() };
        state.reset_resolution(None, PlacementMeshResolution::WaitingForRoot);
        assert_eq!(state.focus_request, expected); // 暂停定位而不更换正式目标。
        state.previewing = false; // 离开恢复正式选择。
        state.reset_resolution(expected.clone(), PlacementMeshResolution::WaitingForRoot); // 正式身份仍相符。
        assert_eq!(state.focus_request, expected); // 原定位可在完整解析后继续。
    }

    #[test] // 完整GlobalTransform的旋转与非均匀缩放必须进入相机联合范围。
    fn transformed_bounds_use_all_eight_world_affine_corners() {
        let transform = Transform::from_translation(Vec3::new(10.0, 3.0, -4.0))
            .with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2))
            .with_scale(Vec3::new(2.0, 3.0, 4.0)); // X/Z旋转后交换世界跨度。
        let global = GlobalTransform::from(transform); // 使用生产函数相同的世界仿射接口。
        let aabb = Aabb::from_min_max(Vec3::new(-1.0, -1.0, -2.0), Vec3::new(1.0, 1.0, 2.0)); // 局部尺寸2×2×4。
        let frame = transformed_placement_bounds(&global, &aabb).frame(); // 固定八角重新汇总。
        assert!((frame.center - Vec3::new(10.0, 3.0, -4.0)).length() < 0.001); // 中心只受平移影响。
        assert!((frame.size - Vec3::new(16.0, 6.0, 4.0)).length() < 0.001); // 旋转后局部Z跨度落到世界X。
    }
    #[test] // 清空候选或重复点根不取消整实例，显式子网格与跨类悬停仍优先。
    fn scene_root_selection_survives_cleared_candidates() {
        let mut browser = EditorGltfBrowserState::default(); // 场景树明确选根。
        browser.selected_placement_id = Some("tree-1".to_owned()); // 无精确网格绑定。
        let mut candidates = LayerCandidateState::default(); // 重复点根之后的空候选。
        assert_eq!(
            displayed_whole_placement(EditorTool::Inspect, &browser, &candidates),
            Some("tree-1")
        ); // 稳定根ID仍高亮。
        candidates.hover = Some(LayerTarget::Surface("ground".to_owned())); // 其他类别临时接管。
        assert_eq!(
            displayed_whole_placement(EditorTool::Inspect, &browser, &candidates),
            None
        ); // 不残留资产覆盖。
        candidates.hover = None; // 离开恢复根。
        assert_eq!(
            displayed_whole_placement(EditorTool::Inspect, &browser, &candidates),
            Some("tree-1")
        ); // 正式根未修改。
        browser.selection = Some(selection("tree-1", "leaves")); // 用户明确点子网格。
        assert_eq!(
            displayed_whole_placement(EditorTool::Inspect, &browser, &candidates),
            None
        ); // 精确查看不被整实例夺回。
    }
}
