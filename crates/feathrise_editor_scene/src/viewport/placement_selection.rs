//! 中央视口已摆放Scene0网格的精确高亮、状态反馈与显式定位。
//!
//! 【功能设计】场景树选择以`SceneId + placement_id + node_path + mesh_name`作为稳定身份；
//! 视口点选只更新当前活动World实例的F12覆盖，场景树双击、右键菜单和快捷键共用定位请求。
//! 层级解析按固定操作预算跨帧推进，稳定帧只验证缓存根和有限primitive，不扫描全世界或Mesh顶点。

use std::collections::HashSet;

use bevy::camera::primitives::Aabb; // glTF加载器已经为每个primitive提供局部包围盒。
use bevy::prelude::*; // Resource、Handle、GlobalTransform与三维数学类型。
use bevy::world_serialization::InstanceId; // World热重载通过不可伪造实例票据精确失效旧解析。
use feathrise_scene_content::SceneId; // 同名摆放ID只能在所属场景内构成同一选择。

use super::camera_math::{MAX_EXTENT_METERS, MIN_EXTENT_METERS};
use super::content_selection::{LayerCandidateState, LayerTarget}; // 统一候选悬停只覆盖表现，不改场景树选择。
use crate::authoring::{EditorAuthoringSession, is_builtin_mesh}; // 当前草稿场景身份和精确摆放预览根属于作者权威。
use crate::resources::SceneEditorState; // 关闭F12时选择表现必须完整隐藏。
use crate::types::EditorTool; // 编辑模式继续使用场景树正式网格选择。
use crate::ui::gltf_browser::{EditorGltfBrowserState, EditorGltfMeshSelection}; // Outliner公开完整稳定网格选择。
use crate::ui::asset_preview::surface_projection::NodeSurfaceGroup;

mod systems; // 活动根选择、固定预算层级解析、覆盖实体同步与相机定位。

pub(crate) use systems::{resolve_selected_placement_mesh, sync_selected_placement_viewport};
pub(crate) use systems::resolve_active_root;

/// 原始图元可能被公共表面投影放入恒等组；标记和真实父级必须同时指向同一源节点。
pub(crate) fn primitive_source_node(
    parent: Entity, groups: &Query<(&NodeSurfaceGroup, Option<&ChildOf>)>,
) -> Option<Entity> {
    match groups.get(parent) {
        Ok((group, parent)) => (parent?.parent() == group.node).then_some(group.node),
        Err(_) => Some(parent),
    }
}

const FOCUS_PADDING_SCALE: f32 = 1.25; // 三维物体定位后四周保留空间关系。
const FOCUS_PADDING_METERS: f32 = 2.0; // 小道具也至少保留两米观察边距。
pub(super) const LOOKUP_OPERATIONS_PER_FRAME: usize = 256; // DFS节点或父链路径段都占一次固定操作。
pub(super) const MAX_SELECTED_PRIMITIVES: usize = 64; // 单次精确覆盖限制材质primitive数量，超额不发布半套高亮。

/// 场景、摆放实例与Blender网格稳定路径共同构成点击、解析和定位身份。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SelectedPlacementMeshIdentity {
    pub(super) scene_id: SceneId,        // 切换场景后同名实例不得继承旧双击或实体缓存。
    pub(super) placement_id: String, // 当前placements记录的稳定实例ID。
    pub(super) whole_instance: bool, // 摆放根和临时预览使用整件范围，确认的源网格按节点解析。
    pub(super) unnamed_mesh: Option<(usize, u32)>, // 无名网格须同时核对本次挂载的节点号和网格号。
    pub(super) node_path: Vec<String>, // Scene0根之后的显式Blender对象路径。
    pub(super) mesh_name: String,    // GltfMeshName与路径共同消除共享网格歧义。
}

impl SelectedPlacementMeshIdentity {
    /// 从当前草稿与Outliner选择冻结一份稳定世界解析身份。
    fn from_selection(scene_id: &SceneId, selection: &EditorGltfMeshSelection, unnamed_mesh: Option<(usize, u32)>) -> Self {
        Self {
            unnamed_mesh,
            whole_instance: false,                        // 场景树明确选择只覆盖该网格。
            scene_id: scene_id.clone(),                       // SceneId参与跨场景失败关闭。
            placement_id: selection.placement_id.clone(), // 行池换页后仍保留完整实例身份。
            node_path: selection.node_path.clone(),       // 热更索引漂移不影响显式路径。
            mesh_name: selection.mesh_name.clone(),       // 不使用诊断性质的mesh_index。
        }
    }
}

/// 当前Outliner选择用于状态栏与运行时解析的小型快照。
#[derive(Clone, Debug)]
pub(super) struct SelectedPlacementMeshInfo {
    pub(super) identity: SelectedPlacementMeshIdentity, // 世界根、primitive和双击共用稳定身份。
    pub(super) valid: bool,                             // false时只显示诊断，不解析或伪造覆盖。
}

/// 当前网格解析在用户可见层面的有限阶段。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum PlacementMeshResolution {
    #[default]
    WaitingForRoot, // 当前作者活动摆放根尚未出现。
    WaitingForWorld, // 根已存在但World实例仍在加载或换代。
    Resolving,       // 按固定预算遍历当前实例层级。
    Ready,           // 全部匹配primitive已经原子发布到缓存。
    ReadyWithoutOutline(Entity), // 超出轮廓缓存时仍保留一个已核验图元供编辑复查。
    Missing,         // 当前完整实例中没有稳定身份对应的primitive。
    Invalid,         // Outliner明确判定歧义或缺名。
    Failed(String),  // 层级损坏或实例不唯一。
}

/// 固定预算DFS的一层父节点游标。
#[derive(Clone, Copy, Debug)]
pub(super) struct PlacementHierarchyFrame {
    pub(super) parent: Entity,    // 下一次读取Children的父实体。
    pub(super) next_child: usize, // 已完成前缀，后续帧不会重复访问。
}

/// 命中同名GltfMesh后逐段向根恢复对象路径的跨帧游标。
#[derive(Debug)]
pub(super) struct PendingPlacementCandidatePath {
    pub(super) entity: Entity,        // 最终可能成为精确覆盖源的primitive。
    pub(super) object_node: Entity,   // 同一对象的多primitive允许共同命中。
    pub(super) current: Entity,       // 下一次读取Name与ChildOf的对象祖先。
    pub(super) remaining: usize,      // 从末段向上逐段核对，下一步只需保留未匹配的前缀长度。
}

/// 一次当前World实例内的有界网格身份解析。
#[derive(Debug)]
pub(super) struct PlacementMeshLookup {
    pub(super) identity: SelectedPlacementMeshIdentity, // 完成时必须仍等于公开选择。
    pub(super) root: Entity,                            // 当前活动placement根。
    pub(super) instance_id: Option<InstanceId>,         // 热重载换票立即拒收旧游标。
    pub(super) author_preview: bool,                    // 徽标区分未保存精确预览和正式实例。
    pub(super) frames: Vec<PlacementHierarchyFrame>,    // 保留尚未遍历完成的父链。
    pub(super) pending_path: Option<PendingPlacementCandidatePath>, // 同名primitive父链逐段恢复。
    pub(super) matches: Vec<Entity>,                    // 完成前只写私有草稿，不发布半套覆盖。
    pub(super) matched_object_node: Option<Entity>,     // 同路径不同对象视为运行时歧义。
    pub(super) presentation_overflow: bool,            // 视觉覆盖超预算不阻止继续核验精确节点。
    pub(super) visited: HashSet<Entity>,                // 记实际访问过的实体，防止异常关系重复绕行。
}

impl PlacementMeshLookup {
    /// 为一个已经Ready的当前World实例建立固定预算DFS游标。
    pub(super) fn new(
        identity: SelectedPlacementMeshIdentity,
        root: Entity,
        instance_id: Option<InstanceId>,
        author_preview: bool,
    ) -> Self {
        Self {
            identity,       // 冻结本次完整稳定选择。
            root,           // DFS从实际WorldAssetRoot开始。
            instance_id,    // 根原地热更也会创建新票据。
            author_preview, // 最终Ready缓存继承该来源语义。
            frames: vec![PlacementHierarchyFrame {
                parent: root,  // 第一预算操作读取World根直接子节点。
                next_child: 0, // 尚未访问任何子项。
            }],
            pending_path: None,        // 尚未遇到同名primitive。
            matches: Vec::new(),       // 全部完成前不发布源实体。
            matched_object_node: None, // 第一项完整匹配后再冻结对象身份。
            presentation_overflow: false,
            visited: HashSet::from([root]), // 发现重新指向根的关系也会跳过。
        }
    }
}

/// 一组局部Aabb经过完整GlobalTransform后的世界轴对齐范围。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PlacementSelectionFrame {
    pub(super) center: Vec3, // 全部匹配primitive联合世界中心。
    pub(super) size: Vec3,   // 联合世界轴对齐完整尺寸。
}

/// 一个primitive的世界轴对齐极值。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PlacementWorldBounds {
    minimum: Vec3, // 经过包含潜在剪切的Affine3A后逐轴最小值。
    maximum: Vec3, // 经过包含潜在剪切的Affine3A后逐轴最大值。
}

impl PlacementWorldBounds {
    /// 合并另一个primitive范围，生成完整选中网格联合边界。
    pub(super) fn merge(self, other: Self) -> Self {
        Self {
            minimum: self.minimum.min(other.minimum), // 每轴保留更小世界极值。
            maximum: self.maximum.max(other.maximum), // 每轴保留更大世界极值。
        }
    }

    /// 转为相机和Gizmo共用的中心与完整尺寸。
    pub(super) fn frame(self) -> PlacementSelectionFrame {
        PlacementSelectionFrame {
            center: (self.minimum + self.maximum) * 0.5, // 联合范围几何中心。
            size: self.maximum - self.minimum,           // 不伪造局部旋转或缩放。
        }
    }
}

/// 当前Scene0网格选择在中央视口中的有限缓存与交互请求。
#[derive(Resource, Default)]
pub(crate) struct SelectedPlacementViewportState {
    pub(super) previewing: bool, // 候选悬停只切换临时高亮。
    pub(super) focus_request: Option<SelectedPlacementMeshIdentity>, // 显式定位等待完整世界范围。
    pub(super) resolved_identity: Option<SelectedPlacementMeshIdentity>, // 当前缓存对应的稳定选择。
    pub(super) root_entity: Option<Entity>, // 稳定帧O(1)复核当前活动摆放根。
    pub(super) instance_id: Option<InstanceId>, // World换票立即失效primitive缓存。
    pub(super) source_is_author_preview: bool, // 文案明确区分未保存实例。
    pub(super) lookup: Option<PlacementMeshLookup>, // 每帧只推进固定层级操作数。
    pub(super) source_entities: Vec<Entity>, // 最多64个完整匹配primitive。
    pub(super) exact_object_node: Option<Entity>, // 完整扫描确认的唯一源节点，独立于视觉覆盖预算。
    pub(super) resolution: PlacementMeshResolution, // 状态栏和定位请求共享同一完成结论。
    pub(super) frame: Option<PlacementSelectionFrame>, // 范围提示和双击定位读取同一联合范围。
    pub(crate) outline_sources: Vec<Entity>,
    pub(crate) feedback: Option<String>, // 状态栏显示当前高亮和定位反馈，完整路径留给检查器。
}

impl SelectedPlacementViewportState {
    /// 可编辑性取决于真实图元仍然有效，轮廓缓存上限只决定复核全部图元还是单个见证。
    fn resolved_primitives(&self) -> Option<&[Entity]> {
        match &self.resolution {
            PlacementMeshResolution::Ready => Some(&self.source_entities),
            PlacementMeshResolution::ReadyWithoutOutline(entity) => Some(std::slice::from_ref(entity)),
            _ => None,
        }
    }

    /// 多图元摆放用任一已解析的真实图元见证根身份；完整图元清单由后续分帧认领。
    pub(crate) fn direct_mesh_witness(&self, scene: &SceneId, id: &str) -> Option<(Entity, Entity)> {
        let identity = self.resolved_identity.as_ref()?;
        if self.previewing || !identity.whole_instance || &identity.scene_id != scene
            || identity.placement_id != id { return None; }
        Some((self.root_entity?, *self.resolved_primitives()?.first()?))
    }

    /// 只有本次目标的最终解析失败才结束等待。临时悬停及仅超出高亮缓存预算不影响建模。
    pub(crate) fn mesh_entry_error(&self, scene: &SceneId, id: &str, mesh: Option<&EditorGltfMeshSelection>) -> Option<&str> {
        let current = self.resolved_identity.as_ref()?;
        if self.previewing || &current.scene_id != scene || current.placement_id != id
            || current.whole_instance != mesh.is_none() || mesh.is_some_and(|selected|
                current.node_path != selected.node_path || current.mesh_name != selected.mesh_name
                || current.unnamed_mesh.is_some_and(|address| selected.node_index.zip(selected.mesh_index) != Some(address)))
        { return None; }
        match &self.resolution {
            PlacementMeshResolution::Failed(reason) => Some(reason),
            PlacementMeshResolution::Missing => Some("当前实例缺少选中的网格图元"),
            _ => None,
        }
    }

    /// 完整解析的直接图元属于唯一活动摆放根；调用方还须核对实体标记及来源版本。
    pub(crate) fn exact_direct_primitive(&self, scene: &SceneId, id: &str) -> Option<(Entity, Entity)> {
        if self.source_entities.len() != 1 { return None; }
        self.direct_mesh_witness(scene, id)
    }

    pub(crate) fn exact_primitive(&self, scene: &SceneId, selection: &EditorGltfMeshSelection) -> Option<Entity> {
        let identity = self.resolved_identity.as_ref()?;
        if self.previewing
            || identity.whole_instance || &identity.scene_id != scene
            || match identity.unnamed_mesh {
                Some(address) => selection.node_index.zip(selection.mesh_index) != Some(address),
                None => !selection.valid,
            }
            || identity.placement_id != selection.placement_id
            || identity.node_path != selection.node_path || identity.mesh_name != selection.mesh_name
        {
            return None;
        }
        self.exact_object_node?;
        self.resolved_primitives()?.first().copied()
    }

    /// 节点票据与高亮分离；调用方仍需核对见证图元父节点和节点索引。
    pub(crate) fn exact_node(&self, scene: &SceneId, selection: &EditorGltfMeshSelection) -> Option<Entity> {
        self.exact_primitive(scene, selection)?;
        self.exact_object_node
    }

    /// 与精确图元属于同一已采用实例的根，供草稿版本核对复用。
    pub(crate) fn exact_root(&self, scene: &SceneId, selection: &EditorGltfMeshSelection) -> Option<Entity> {
        self.exact_primitive(scene, selection)?;
        self.root_entity
    }

    /// 场景轨迹使用已有全实例范围，临时悬停和子网格都不能定义碰撞。
    pub(crate) fn whole_instance_bounds(&self, scene: &SceneId, id: &str) -> Option<(Vec3, Vec3)> {
        let identity = self.resolved_identity.as_ref()?;
        let frame = self.frame?;
        (!self.previewing && identity.whole_instance && &identity.scene_id == scene && identity.placement_id == id)
            .then_some((frame.center, frame.size))
    }

    /// 显式定位使用已确认选择；候选悬停只是视觉预览，不能成为导航目标。
    pub(crate) fn request_selected_focus(&mut self, editor: &SceneEditorState, browser: &EditorGltfBrowserState,
        session: &EditorAuthoringSession, candidates: &LayerCandidateState) -> bool {
        let Some(info) = selected_placement_mesh_info(editor, browser, session, candidates, true) else { return false; };
        if !info.valid { return false; }
        self.focus_request = Some(info.identity);
        true
    }

    fn explicit_focus_pending(&self) -> bool { self.focus_request.is_some() }

    pub(crate) fn cancel_focus(&mut self) { self.clear_click_sequence(); }

    /// 普通选择接管时撤销上一目标仍在等待的定位请求。
    pub(crate) fn clear_click_sequence(&mut self) {
        self.focus_request = None; // 用户已经切换交互上下文，不再抢回相机。
    }

    /// 选择消失或改变时撤销旧世界解析和边框范围。
    pub(super) fn reset_resolution(
        &mut self,
        identity: Option<SelectedPlacementMeshIdentity>,
        resolution: PlacementMeshResolution,
    ) {
        if !self.previewing && self.focus_request.as_ref() != identity.as_ref() {
            self.focus_request = None; // 不同目标不能穿过选择换代迟到移动相机。
        }
        self.resolved_identity = identity; // 下一次解析只接受当前稳定目标。
        self.root_entity = None; // 旧活动根不再提供空间信用。
        self.instance_id = None; // 旧World票据完整失效。
        self.source_is_author_preview = false; // 新根采用前不冒充作者预览。
        self.lookup = None; // 丢弃轻量跨帧游标，不发布其中半成品。
        self.source_entities.clear(); // 表现系统不再读取上一组网格。
        self.exact_object_node = None;
        self.resolution = resolution;
        self.feedback = None;
        self.frame = None; // Gizmo与相机不得继续读取旧范围。
        self.outline_sources.clear();
    }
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

/// 把局部Aabb八角经过完整世界仿射变换后重新汇总，保留非均匀缩放与父级剪切。
pub(super) fn transformed_placement_bounds(
    global_transform: &GlobalTransform,
    aabb: &Aabb,
) -> PlacementWorldBounds {
    let local_center = Vec3::from(aabb.center); // Bevy Aabb以Vec3A保存局部中心。
    let local_half_extents = Vec3::from(aabb.half_extents); // 取得每轴局部半尺寸。
    let signs = [
        Vec3::new(-1.0, -1.0, -1.0), // 左下后角。
        Vec3::new(-1.0, -1.0, 1.0),  // 左下前角。
        Vec3::new(-1.0, 1.0, -1.0),  // 左上后角。
        Vec3::new(-1.0, 1.0, 1.0),   // 左上前角。
        Vec3::new(1.0, -1.0, -1.0),  // 右下后角。
        Vec3::new(1.0, -1.0, 1.0),   // 右下前角。
        Vec3::new(1.0, 1.0, -1.0),   // 右上后角。
        Vec3::new(1.0, 1.0, 1.0),    // 右上前角。
    ];
    let affine = global_transform.affine(); // 不分解潜在剪切，精确沿用World层级结果。
    let first = affine.transform_point3(local_center + local_half_extents * signs[0]); // 初始化世界极值。
    let (minimum, maximum) = signs.into_iter().skip(1).fold(
        (first, first), // 固定八角计算不随网格顶点数量增长。
        |(minimum, maximum), sign| {
            let corner = affine.transform_point3(local_center + local_half_extents * sign); // 应用完整世界仿射。
            (minimum.min(corner), maximum.max(corner)) // 重新建立世界轴对齐范围。
        },
    );
    PlacementWorldBounds { minimum, maximum } // 调用方再联合全部匹配primitive。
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
