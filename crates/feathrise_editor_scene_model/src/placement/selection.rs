//! 摆放选择的共享身份和跨帧解析状态。视口、取景与网格编辑只认同一次完整查找发布的图元。
use crate::{selection::projection::PlacementSelectionFrame, tree::EditorGltfMeshSelection};
use bevy::{
    ecs::system::SystemParam,
    gltf::GltfMeshName,
    prelude::*,
    world_serialization::{InstanceId, WorldAssetRoot, WorldInstance, WorldInstanceSpawner},
};
use feathrise_editor_animation_model::{
    surface::{NodeSurfaceCandidate, NodeSurfaceGroup},
    types::{EmbeddedNodeIndex, EmbeddedPrimitive},
};
use feathrise_scene_content::SceneId;
use std::collections::HashSet;

/// 原始图元可能被公共表面投影放入恒等组；标记和真实父级必须同时指向同一源节点。
pub fn primitive_source_node(
    parent: Entity,
    groups: &Query<(&NodeSurfaceGroup, Option<&ChildOf>)>,
) -> Option<Entity> {
    match groups.get(parent) {
        Ok((group, parent)) => (parent?.parent() == group.node).then_some(group.node),
        Err(_) => Some(parent),
    }
}

pub const LOOKUP_OPERATIONS_PER_FRAME: usize = 256; // DFS节点或父链路径段都占一次固定操作。
pub const MAX_SELECTED_PRIMITIVES: usize = 64; // 单次精确覆盖限制材质primitive数量，超额不发布半套高亮。

/// 场景、摆放实例与Blender网格稳定路径共同构成点击、解析和定位身份。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedPlacementMeshIdentity {
    pub scene_id: SceneId,    // 切换场景后同名实例不得继承旧双击或实体缓存。
    pub placement_id: String, // 当前placements记录的稳定实例ID。
    pub whole_instance: bool, // 摆放根和临时预览使用整件范围，确认的源网格按节点解析。
    pub unnamed_mesh: Option<(usize, u32)>, // 无名网格须同时核对本次挂载的节点号和网格号。
    pub node_path: Vec<String>, // Scene0根之后的显式Blender对象路径。
    pub mesh_name: String,    // GltfMeshName与路径共同消除共享网格歧义。
}

impl SelectedPlacementMeshIdentity {
    /// 从当前草稿与Outliner选择冻结一份稳定世界解析身份。
    pub fn from_selection(
        scene_id: &SceneId,
        selection: &EditorGltfMeshSelection,
        unnamed_mesh: Option<(usize, u32)>,
    ) -> Self {
        Self {
            unnamed_mesh,
            whole_instance: false,      // 场景树明确选择只覆盖该网格。
            scene_id: scene_id.clone(), // SceneId参与跨场景失败关闭。
            placement_id: selection.placement_id.clone(), // 行池换页后仍保留完整实例身份。
            node_path: selection.node_path.clone(), // 热更索引漂移不影响显式路径。
            mesh_name: selection.mesh_name.clone(), // 不使用诊断性质的mesh_index。
        }
    }
}

/// 当前网格解析在用户可见层面的有限阶段。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PlacementMeshResolution {
    #[default]
    WaitingForRoot, // 当前作者活动摆放根尚未出现。
    WaitingForWorld,             // 根已存在但World实例仍在加载或换代。
    Resolving,                   // 按固定预算遍历当前实例层级。
    Ready,                       // 全部匹配primitive已经原子发布到缓存。
    ReadyWithoutOutline(Entity), // 超出轮廓缓存时仍保留一个已核验图元供编辑复查。
    Missing,                     // 当前完整实例中没有稳定身份对应的primitive。
    Invalid,                     // Outliner明确判定歧义或缺名。
    Failed(String),              // 层级损坏或实例不唯一。
}

/// 固定预算DFS的一层父节点游标。
#[derive(Clone, Copy, Debug)]
pub struct PlacementHierarchyFrame {
    pub parent: Entity,    // 下一次读取Children的父实体。
    pub next_child: usize, // 已完成前缀，后续帧不会重复访问。
}

/// 命中同名GltfMesh后逐段向根恢复对象路径的跨帧游标。
#[derive(Debug)]
pub struct PendingPlacementCandidatePath {
    pub entity: Entity,      // 最终可能成为精确覆盖源的primitive。
    pub object_node: Entity, // 同一对象的多primitive允许共同命中。
    pub current: Entity,     // 下一次读取Name与ChildOf的对象祖先。
    pub remaining: usize,    // 从末段向上逐段核对，下一步只需保留未匹配的前缀长度。
}

/// 一次当前World实例内的有界网格身份解析。
#[derive(Debug)]
pub struct PlacementMeshLookup {
    pub identity: SelectedPlacementMeshIdentity, // 完成时必须仍等于公开选择。
    pub root: Entity,                            // 当前活动placement根。
    pub root_revision: u64,                      // 同一实例 ID 再次就绪也会替换整棵层级。
    pub instance_id: Option<InstanceId>,         // 热重载换票立即拒收旧游标。
    pub author_preview: bool,                    // 徽标区分未保存精确预览和正式实例。
    pub frames: Vec<PlacementHierarchyFrame>,    // 保留尚未遍历完成的父链。
    pub pending_path: Option<PendingPlacementCandidatePath>, // 同名primitive父链逐段恢复。
    pub matches: Vec<Entity>,                    // 完成前只写私有草稿，不发布半套覆盖。
    pub matched_object_node: Option<Entity>,     // 同路径不同对象视为运行时歧义。
    pub presentation_overflow: bool,             // 视觉覆盖超预算不阻止继续核验精确节点。
    pub visited: HashSet<Entity>,                // 记实际访问过的实体，防止异常关系重复绕行。
}

impl PlacementMeshLookup {
    /// 为一个已经Ready的当前World实例建立固定预算DFS游标。
    pub fn new(
        identity: SelectedPlacementMeshIdentity,
        root: Entity,
        root_revision: u64,
        instance_id: Option<InstanceId>,
        author_preview: bool,
    ) -> Self {
        Self {
            identity,       // 冻结本次完整稳定选择。
            root,           // DFS从实际WorldAssetRoot开始。
            root_revision,
            instance_id,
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

/// 当前Scene0网格选择在中央视口中的有限缓存与交互请求。
#[derive(Resource, Default)]
pub struct SelectedPlacementViewportState {
    pub previewing: bool, // 候选悬停只切换临时高亮。
    pub focus_request: Option<SelectedPlacementMeshIdentity>, // 显式定位等待完整世界范围。
    pub resolved_identity: Option<SelectedPlacementMeshIdentity>, // 当前缓存对应的稳定选择。
    pub root_entity: Option<Entity>, // 稳定帧O(1)复核当前活动摆放根。
    pub root_revision: Option<u64>, // 游标、终局和已发布图元都只属于同一次根修订。
    pub instance_id: Option<InstanceId>, // World换票立即失效primitive缓存。
    pub source_is_author_preview: bool, // 文案明确区分未保存实例。
    pub lookup: Option<PlacementMeshLookup>, // 每帧只推进固定层级操作数。
    pub source_entities: Vec<Entity>, // 最多64个完整匹配primitive。
    pub exact_object_node: Option<Entity>, // 完整扫描确认的唯一源节点，独立于视觉覆盖预算。
    pub resolution: PlacementMeshResolution, // 状态栏和定位请求共享同一完成结论。
    pub frame: Option<PlacementSelectionFrame>, // 范围提示和双击定位读取同一联合范围。
    pub outline_sources: Vec<Entity>,
    pub feedback: Option<String>, // 状态栏显示当前高亮和定位反馈，完整路径留给检查器。
}

impl SelectedPlacementViewportState {
    /// 可编辑性取决于真实图元仍然有效，轮廓缓存上限只决定复核全部图元还是单个见证。
    pub fn resolved_primitives(&self) -> Option<&[Entity]> {
        match &self.resolution {
            PlacementMeshResolution::Ready => Some(&self.source_entities),
            PlacementMeshResolution::ReadyWithoutOutline(entity) => {
                Some(std::slice::from_ref(entity))
            }
            _ => None,
        }
    }

    /// 多图元摆放用任一已解析的真实图元见证根身份；完整图元清单由后续分帧认领。
    pub fn direct_mesh_witness(&self, scene: &SceneId, id: &str) -> Option<(Entity, Entity)> {
        let identity = self.resolved_identity.as_ref()?;
        if self.previewing
            || !identity.whole_instance
            || &identity.scene_id != scene
            || identity.placement_id != id
        {
            return None;
        }
        Some((self.root_entity?, *self.resolved_primitives()?.first()?))
    }

    /// 只有本次目标的最终解析失败才结束等待。临时悬停及仅超出高亮缓存预算不影响建模。
    pub fn mesh_entry_error(
        &self,
        scene: &SceneId,
        id: &str,
        mesh: Option<&EditorGltfMeshSelection>,
    ) -> Option<&str> {
        let current = self.resolved_identity.as_ref()?;
        if self.previewing
            || &current.scene_id != scene
            || current.placement_id != id
            || current.whole_instance != mesh.is_none()
            || mesh.is_some_and(|selected| {
                current.node_path != selected.node_path
                    || current.mesh_name != selected.mesh_name
                    || current.unnamed_mesh.is_some_and(|address| {
                        selected.node_index.zip(selected.mesh_index) != Some(address)
                    })
            })
        {
            return None;
        }
        match &self.resolution {
            PlacementMeshResolution::Failed(reason) => Some(reason),
            PlacementMeshResolution::Missing => Some("当前实例缺少选中的网格图元"),
            _ => None,
        }
    }

    /// 完整解析的直接图元属于唯一活动摆放根；调用方还须核对实体标记及来源版本。
    pub fn exact_direct_primitive(&self, scene: &SceneId, id: &str) -> Option<(Entity, Entity)> {
        if self.source_entities.len() != 1 {
            return None;
        }
        self.direct_mesh_witness(scene, id)
    }

    pub fn exact_primitive(
        &self,
        scene: &SceneId,
        selection: &EditorGltfMeshSelection,
    ) -> Option<Entity> {
        let identity = self.resolved_identity.as_ref()?;
        if self.previewing
            || identity.whole_instance
            || &identity.scene_id != scene
            || match identity.unnamed_mesh {
                Some(address) => selection.node_index.zip(selection.mesh_index) != Some(address),
                None => !selection.valid,
            }
            || identity.placement_id != selection.placement_id
            || identity.node_path != selection.node_path
            || identity.mesh_name != selection.mesh_name
        {
            return None;
        }
        self.exact_object_node?;
        self.resolved_primitives()?.first().copied()
    }

    /// 节点票据与高亮分离；调用方仍需核对见证图元父节点和节点索引。
    pub fn exact_node(
        &self,
        scene: &SceneId,
        selection: &EditorGltfMeshSelection,
    ) -> Option<Entity> {
        self.exact_primitive(scene, selection)?;
        self.exact_object_node
    }

    /// 与精确图元属于同一已采用实例的根，供草稿版本核对复用。
    pub fn exact_root(
        &self,
        scene: &SceneId,
        selection: &EditorGltfMeshSelection,
    ) -> Option<Entity> {
        self.exact_primitive(scene, selection)?;
        self.root_entity
    }

    /// 场景轨迹使用已有全实例范围，临时悬停和子网格都不能定义碰撞。
    pub fn whole_instance_bounds(&self, scene: &SceneId, id: &str) -> Option<(Vec3, Vec3)> {
        let identity = self.resolved_identity.as_ref()?;
        let frame = self.frame?;
        (!self.previewing
            && identity.whole_instance
            && &identity.scene_id == scene
            && identity.placement_id == id)
            .then_some((frame.center, frame.size))
    }

    pub fn explicit_focus_pending(&self) -> bool {
        self.focus_request.is_some()
    }

    pub fn cancel_focus(&mut self) {
        self.clear_click_sequence();
    }

    /// 普通选择接管时撤销上一目标仍在等待的定位请求。
    pub fn clear_click_sequence(&mut self) {
        self.focus_request = None; // 用户已经切换交互上下文，不再抢回相机。
    }

    /// 选择消失或改变时撤销旧世界解析和边框范围。
    pub fn reset_resolution(
        &mut self,
        identity: Option<SelectedPlacementMeshIdentity>,
        resolution: PlacementMeshResolution,
    ) {
        if !self.previewing && self.focus_request.as_ref() != identity.as_ref() {
            self.focus_request = None; // 不同目标不能穿过选择换代迟到移动相机。
        }
        self.resolved_identity = identity; // 下一次解析只接受当前稳定目标。
        self.root_entity = None; // 旧活动根不再提供空间信用。
        self.root_revision = None;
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

    /// 等待同一代载入结果时，保留稳定失败或等待状态和显式取景请求。
    pub fn reset_if_changed(
        &mut self,
        identity: Option<SelectedPlacementMeshIdentity>,
        resolution: PlacementMeshResolution,
    ) {
        if self.resolved_identity != identity || self.resolution != resolution {
            self.reset_resolution(identity, resolution);
        }
    }
}

pub type SourcePrimitives<'w, 's> = Query<
    'w,
    's,
    (
        Option<&'static GltfMeshName>,
        &'static ChildOf,
        Has<EmbeddedPrimitive>,
    ),
    With<Mesh3d>,
>;
pub type SourceNodes<'w, 's> = Query<
    'w,
    's,
    (
        &'static Name,
        &'static ChildOf,
        Option<&'static EmbeddedNodeIndex>,
    ),
>;

/// 场景仅交付当前活动根以及只读查询，后台准备中的直接图元不参加查找。
#[derive(SystemParam)]
pub struct LookupSources<'w, 's> {
    pub instance_spawner: Res<'w, WorldInstanceSpawner>,
    pub world_instances: Query<'w, 's, &'static WorldInstance>,
    pub children: Query<'w, 's, &'static Children>,
    pub world_roots: Query<'w, 's, (), With<WorldAssetRoot>>,
    pub primitives: SourcePrimitives<'w, 's>,
    pub nodes: SourceNodes<'w, 's>,
    pub groups: Query<'w, 's, (&'static NodeSurfaceGroup, Option<&'static ChildOf>)>,
    pub surface_candidates:
        Query<'w, 's, (&'static NodeSurfaceCandidate, Option<&'static ChildOf>)>,
}

pub struct LookupTarget {
    pub identity: SelectedPlacementMeshIdentity,
    pub root: Entity,
    pub root_revision: u64,
    pub author_preview: bool,
    pub scene_instance: bool,
}

#[derive(Resource, Clone, Copy)]
pub struct PlacementLookup(
    pub fn(&mut SelectedPlacementViewportState, LookupTarget, LookupSources),
);
