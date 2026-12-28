//! 场景对象、挂载实例和菜单使用同一份文件与对象身份。
use bevy::asset::AssetId;
use super::content::BranchOperation;
use feathrise_editor_animation_model::media::{AssetPreviewState, AssetPreviewWorkspace};
use feathrise_editor_core::PresetWorkspaceTab;
use feathrise_scene_content::{SceneId, SceneInstanceId, TerrainId, is_generated_gltf_node_name};
use std::path::{Path, PathBuf};

/// 场景树、视口和源文件操作共用的网格选择。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorGltfMeshSelection {
    /// 当前场景摆放记录的稳定实例ID。
    pub placement_id: String,
    /// 从Scene0场景根之后开始的Blender节点Name层级。
    pub node_path: Vec<String>,
    /// Blender/glTF网格名；未命名资产保留空字符串并令引用无效。
    pub mesh_name: String,
    /// glTF内部Mesh索引；无法从primitive子资产标签恢复时为None。
    pub mesh_index: Option<u32>,
    /// 当前已加载 GLB 的 nodes 索引，用于源文件编辑和标准 glTF 动画目标。
    pub node_index: Option<usize>,
    /// false表示只能在浏览器中诊断，任何后续作者动作都必须拒绝采用。
    pub valid: bool,
    /// 源 GLB 中已确认无子节点的作者文件夹，可从所属场景移除。
    pub empty_source_folder: bool,
}

impl EditorGltfMeshSelection {
    /// 源父节点有节点索引，且不产生 Mesh 标签。
    pub fn is_source_folder(&self) -> bool {
        self.node_index.is_some() && self.mesh_index.is_none() && self.mesh_name.is_empty()
    }
}

/// 一个Scene0内去重后的Blender节点/网格缓存模板。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedGltfMesh {
    /// 不含场景根和primitive自动Name的节点层级。
    pub node_path: Vec<String>,
    /// 原始GltfMeshName；缺失时为空。
    pub mesh_name: String,
    /// 从`MeshN/PrimitiveM`恢复的glTF网格索引。
    pub mesh_index: Option<u32>,
    /// Bevy 加载节点的原始 glTF 索引，同一节点的多个 primitive 共用此索引。
    pub node_index: Option<usize>,
    /// 节点和网格名称是否足以形成稳定作者引用。
    pub valid: bool,
    pub empty_source_folder: bool,
}

/// 当前节点路径和网格元数据是否足够构成跨热更稳定引用。
pub fn stable_mesh_reference(
    node_path: &[String],    // 只包含Blender节点Name层级。
    mesh_name: &str,         // 直接来自GltfMeshName，缺失时为空。
    mesh_index: Option<u32>, // 直接来自Mesh3d句柄的primitive标签。
    path_names_valid: bool,  // 遍历阶段记录缺失Name，避免占位文字冒充真实名称。
) -> bool {
    path_names_valid
        && !node_path.is_empty()
        && node_path
            .iter()
            .all(|name| !name.is_empty() && !is_generated_gltf_node_name(name))
        && !mesh_name.trim().is_empty()
        && mesh_index.is_some() // 四项身份缺一不可，后续作者动作无需再猜测。
}

/// 文件根菜单仍与触发它的标签、工程和实际模型实例绑定。
#[derive(Clone, PartialEq, Eq)]
pub struct TreeItemBinding {
    pub asset_root: PathBuf,
    pub path: String,
    pub tab: u64,
    pub revision: u64,
    pub generation: u64,
}

impl TreeItemBinding {
    /// 折叠目录只换行修订。持续的建模、形态键操作绑定实际文件实例，行命令仍核对完整修订。
    pub fn same_model(&self, other: &Self) -> bool {
        self.asset_root == other.asset_root && self.path == other.path
            && self.tab == other.tab && self.generation == other.generation
    }

    pub fn matches(
        &self, asset_root: &Path, media: &AssetPreviewWorkspace, tab: PresetWorkspaceTab, preview: &AssetPreviewState,
    ) -> bool {
        self.asset_root.as_path() == asset_root
            && media.model_tool_target(tab) == Some((self.tab, self.path.as_str()))
            && preview.selected_tab == Some(self.tab)
            && preview.selected_path.as_deref() == Some(self.path.as_str())
            && preview.external_preview.is_none()
            && preview.model.as_ref().is_some_and(|model| model.generation == self.generation)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SceneObjectKey {
    Boundary { index: usize, id: String },
    PlacementTreeRoot,
    PlacementFolder { empty: bool },
    MainSceneGlb,
    GlbMaterials { file: super::mounted::FileRow, placement: Option<usize> },
    LooseNodes, // 仅主场景目录中的未挂接节点分组。
    MainSceneAnimation(String), // 显示名可重复，菜单以主场景片段的稳定 ID 定位。
    MainFileAnimation(usize), // 主场景原文件的普通 glTF 片段，用真实源序号打开预览时间轴。
    AuthorCategory(super::AuthorLayerCategory),
    SourceGlbAnimation { index: usize, id: String, clip: feathrise_editor_animation_model::request::SourceAnimationClip },
    /// 网格数据、图元或关节持有确切来源，以便聚焦或打开源动画时保留原行。
    SourceGlbData { index: usize, id: String, file: super::mounted::FileRow },
    Placement {
        index: usize,
        id: String,
        mesh: Option<EditorGltfMeshSelection>,
    },
    Group {
        first_member: usize,
        id: String,
    },
    Terrain {
        index: usize,
        id: TerrainId,
    },
    Subscene {
        index: usize,
        id: SceneInstanceId,
    },
    Water {
        kind: super::WaterAuthoringFeatureKind,
        index: usize,
        id: String,
        terrain: Option<TerrainId>, // None是场景根水，私有网格可具有完全相同的层ID。
    },
    Vegetation {
        index: usize,
        id: String,
        /// 旧场景只有正式输出层时仍显示内容，但不把合并输出冒充可写作者层。
        output: bool,
        terrain: Option<TerrainId>,
        /// 尚未载入作者画布时记录清单槽及正式定义的句柄。
        cold: Option<(usize, AssetId<feathrise_scene_content::SceneVegetationAsset>)>,
    },
    Surface {
        index: usize,
        id: String,
        terrain: Option<TerrainId>,
        // 未打开的地形先显示保存的定义，选择时才通过同一后台槽载入完整画布。
        cold: Option<(usize, AssetId<feathrise_scene_content::SceneSurfaceAsset>)>,
    },
    Domain {
        kind: super::DomainItemKind,
        index: usize,
        id: String,
        // 可见行同时冻结作者和代次。等待松键期间同一场景、修订和内容都可能再次出现。
        document_domain: &'static str,
        generation: u64,
        hash: String,
        actions: u8,
        copy_locked: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneObjectTarget {
    pub scene_id: SceneId,
    pub revision: u64,
    pub key: SceneObjectKey,
    pub name: String,
    pub hidden: bool,
    pub locked: bool,
    /// 雕刻派生的摆放不能绕过其地形作者入口复制或删除。
    pub copyable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneMenuAction {
    Focus,
    Rename,
    Copy,
    Delete,
    Visibility,
    Lock,
    EditInBlender,
    RevealGlb,
    NewSceneAnimation,
    NewCinematic,
    EditSourceGlb,
    RigOrWeights,
    NewSourceMorph,
    EditSourceGlbAnimation,
    NewSourceGlbAnimation,
    NewPlacementFolder,
    NewEmptyGlb,
    ChooseExistingGlb,
    NewSourceFolder,
    DeleteSourceFolder,
    RenameSourceNode,
    RemoveGlb,
    DeleteGlbFile,
    NewGlbContent,
    NewGlbCuboid,
    NewGlbPlane,
    NewPointLight,
    NewSpotLight,
    ExpandDescendants,
    CollapseOtherBranches,
    BatchShow,
    BatchHide,
    BatchLock,
    BatchUnlock,
    BatchMoveFolder,
    CollapseDescendants,
    OpenCinematic,
    NewRectLight,
    NewWindZone,
    FillVegetation,
    NewBoundary,
    NewHumanoid,
    NewMotions,
    CleanLoosePlacements,
    CleanUnusedMaterials,
    NewSocket,
    DeleteSocket,
    CopyGlbObjects,
    PasteGlbObjects,
    BatchRename,
}

impl SceneMenuAction {
    pub const ALL: [Self; 50] = [
        Self::Focus,
        Self::OpenCinematic,
        Self::ExpandDescendants,
        Self::CollapseDescendants,
        Self::CollapseOtherBranches,
        Self::RevealGlb,
        Self::NewGlbContent,
        Self::NewSceneAnimation,
        Self::NewCinematic,
        Self::NewSourceGlbAnimation,
        Self::NewGlbCuboid,
        Self::NewGlbPlane,
        Self::NewHumanoid,
        Self::NewMotions,
        Self::NewSocket,
        Self::NewPointLight,
        Self::NewSpotLight,
        Self::NewRectLight,
        Self::NewWindZone,
        Self::NewBoundary,
        Self::EditSourceGlb,
        Self::RigOrWeights,
        Self::NewSourceMorph,
        Self::EditSourceGlbAnimation,
        Self::NewPlacementFolder,
        Self::NewEmptyGlb,
        Self::ChooseExistingGlb,
        Self::NewSourceFolder,
        Self::EditInBlender,
        Self::Rename,
        Self::RenameSourceNode,
        Self::FillVegetation,
        Self::Copy,
        Self::CopyGlbObjects,
        Self::PasteGlbObjects,
        Self::RemoveGlb,
        Self::DeleteGlbFile,
        Self::Delete,
        Self::DeleteSourceFolder,
        Self::DeleteSocket,
        Self::CleanLoosePlacements,
        Self::CleanUnusedMaterials,
        Self::Visibility,
        Self::Lock,
        Self::BatchRename,
        Self::BatchShow,
        Self::BatchHide,
        Self::BatchLock,
        Self::BatchUnlock,
        Self::BatchMoveFolder,
    ];

    pub fn is_branch(self) -> bool {
        self.branch_operation().is_some()
    }

    pub fn branch_operation(self) -> Option<BranchOperation> {
        match self {
            Self::ExpandDescendants => Some(BranchOperation::ExpandAll),
            Self::CollapseDescendants => Some(BranchOperation::CollapseAll),
            Self::CollapseOtherBranches => Some(BranchOperation::CollapseOthers),
            _ => None,
        }
    }

    pub fn is_batch(self) -> bool {
        matches!(self, Self::BatchShow | Self::BatchHide | Self::BatchLock | Self::BatchUnlock | Self::BatchMoveFolder)
    }

    pub fn is_blender(self) -> bool {
        self == Self::EditInBlender
    }

    pub fn is_source_animation(self) -> bool {
        matches!(self, Self::EditSourceGlbAnimation | Self::NewSourceGlbAnimation)
    }

    pub fn is_source_glb_open(self) -> bool {
        matches!(self, Self::EditSourceGlb | Self::RigOrWeights | Self::NewSourceMorph) || self.is_source_animation()
    }

    // 基础人形和动作只写入独立 GLB，不能落到场景的摆放或引用网格创建分支。
    pub fn is_asset_creation(self) -> bool {
        self.is_glb_shape() || matches!(self, Self::NewHumanoid | Self::NewMotions | Self::NewSourceGlbAnimation)
    }

    pub fn is_glb_shape(self) -> bool {
        matches!(self, Self::NewGlbCuboid | Self::NewGlbPlane)
    }

    pub fn light_shape(self) -> Option<super::lights::Shape> {
        use super::lights::Shape;
        match self {
            Self::NewPointLight => Some(Shape::Point),
            Self::NewSpotLight => Some(Shape::DEFAULT_SPOT),
            Self::NewRectLight => Some(Shape::DEFAULT_RECT),
            _ => None,
        }
    }

    pub fn is_creation_child(self, target: &SceneObjectTarget) -> bool {
        self.is_glb_shape() || self.is_effect_creation() || matches!(self, Self::NewSceneAnimation | Self::NewCinematic | Self::NewBoundary)
            || self == Self::NewSourceGlbAnimation && matches!(target.key, SceneObjectKey::Placement { mesh: None, .. })
    }

    pub fn is_effect_creation(self) -> bool {
        self == Self::NewWindZone || self.light_shape().is_some()
    }

    pub fn panel_actions(creation: bool) -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().filter(move |action| match action {
            Self::NewSceneAnimation | Self::NewCinematic | Self::NewGlbCuboid | Self::NewGlbPlane | Self::NewHumanoid | Self::NewMotions | Self::NewBoundary | Self::NewSocket => creation,
            // 源动画在 GLB 根行是子项，仍为独立源网格行保留原菜单入口。
            Self::NewSourceGlbAnimation => true,
            _ => action.is_effect_creation() == creation,
        })
    }

    pub fn opens_submenu(self) -> bool {
        matches!(self, Self::NewGlbContent | Self::FillVegetation)
    }

    pub fn requests_name(self) -> bool {
        matches!(self, Self::Rename | Self::RenameSourceNode | Self::NewPlacementFolder | Self::NewEmptyGlb | Self::NewSourceFolder | Self::BatchMoveFolder | Self::NewSocket)
    }

    pub fn label(self, target: Option<&SceneObjectTarget>, creation: bool) -> &'static str {
        match self {
            Self::Focus => "聚焦到对象",
            Self::OpenCinematic => "打开时间轴",
            Self::ExpandDescendants => "全部展开",
            Self::CollapseDescendants => "全部折叠",
            Self::CollapseOtherBranches => "收起其他分支",
            Self::BatchRename => "批量重命名…",
            Self::BatchShow => "显示所选",
            Self::BatchHide => "隐藏所选",
            Self::BatchLock => "锁定所选",
            Self::BatchUnlock => "解锁所选",
            Self::BatchMoveFolder => "移动到文件夹…",
            Self::Rename | Self::RenameSourceNode => "重命名",
            Self::Copy if target.is_none_or(|target| !matches!(target.key, SceneObjectKey::Placement { .. })) => "复制副本",
            Self::Copy => "复制",
            Self::CopyGlbObjects => "复制模型",
            Self::PasteGlbObjects => "粘贴模型",
            Self::FillVegetation => "填充植被层",
            Self::CleanLoosePlacements => "清理未引用的摆放节点",
            Self::CleanUnusedMaterials => "清理未使用材质",
            Self::Delete | Self::DeleteSourceFolder | Self::DeleteGlbFile => "删除",
            Self::RemoveGlb => "移除",
            Self::Visibility if target.is_some_and(|target| target.hidden) => "显示",
            Self::Visibility => "隐藏",
            Self::Lock if target.is_some_and(|target| target.locked) => "解锁",
            Self::Lock => "锁定",
            Self::EditInBlender => "在 Blender 编辑",
            Self::RevealGlb => "定位 GLB 文件",
            Self::NewGlbContent => "新建",
            Self::NewSceneAnimation => "动画",
            Self::NewCinematic => "剧情演出",
            Self::NewGlbCuboid => "立方体",
            Self::NewGlbPlane => "平面",
            Self::NewHumanoid => "基础人形",
            Self::NewMotions => "基础动作",
            Self::NewSocket => "自定义挂点…",
            Self::DeleteSocket => "删除挂点",
            Self::NewPointLight => "点光源",
            Self::NewSpotLight => "聚光灯",
            Self::NewRectLight => "矩形面光源",
            Self::NewWindZone => super::wind::LABEL,
            Self::NewBoundary => "空气墙",
            Self::EditSourceGlb => "编辑源 GLB",
            Self::RigOrWeights => "绑骨 / 编辑权重",
            Self::NewSourceMorph => "新建形态键",
            Self::EditSourceGlbAnimation => "编辑源 GLB 动画",
            Self::NewSourceGlbAnimation if creation => "动画",
            Self::NewSourceGlbAnimation => "在源 GLB 新建动画",
            Self::NewPlacementFolder | Self::NewSourceFolder => "新建文件夹",
            Self::NewEmptyGlb => "新建空 GLB",
            Self::ChooseExistingGlb => "选择已有 GLB",
        }
    }
}

impl SceneObjectTarget {
    /// 主场景建模、调权和表面编辑冻结同一摆放身份，不依赖当前菜单或目录行。
    pub fn mesh_placement(scene_id: &SceneId, revision: u64, index: usize,
        record: &feathrise_scene_content::ScenePlacementRecord) -> Self {
        Self {
            scene_id: scene_id.clone(), revision,
            key: SceneObjectKey::Placement { index, id: record.id.clone(), mesh: None },
            name: record.editor.name.clone(), hidden: record.editor.hidden, locked: record.editor.locked, copyable: false,
        }
    }

    pub fn validate_name(&self, name: &str) -> Result<(), &'static str> {
        if name.chars().count() > 128 || name.chars().any(char::is_control) {
            return Err("名称最多128个字符，不能包含控制字符");
        }
        if name.is_empty() && !matches!(self.key, SceneObjectKey::Placement { .. }) {
            return Err("名称不能为空");
        }
        if matches!(self.key, SceneObjectKey::Subscene { .. }) && name.len() > 256 {
            return Err("子场景名称过长，请缩短后重试");
        }
        Ok(())
    }

    pub fn supports(&self, action: SceneMenuAction) -> bool {
        if matches!(self.key, SceneObjectKey::GlbMaterials { .. }) {
            return action == SceneMenuAction::CleanUnusedMaterials;
        }
        if action.is_branch() || action.is_batch() || matches!(action, SceneMenuAction::OpenCinematic
            | SceneMenuAction::NewHumanoid | SceneMenuAction::NewMotions | SceneMenuAction::CleanUnusedMaterials
            | SceneMenuAction::NewSocket | SceneMenuAction::DeleteSocket
            | SceneMenuAction::CopyGlbObjects | SceneMenuAction::PasteGlbObjects | SceneMenuAction::BatchRename) { return false; }
        if action == SceneMenuAction::CleanLoosePlacements || self.key == SceneObjectKey::LooseNodes {
            return action == SceneMenuAction::CleanLoosePlacements && self.key == SceneObjectKey::LooseNodes;
        }
        if action == SceneMenuAction::FillVegetation {
            return matches!(self.key, SceneObjectKey::Surface { .. });
        }
        if matches!(action, SceneMenuAction::RigOrWeights | SceneMenuAction::NewSourceMorph) {
            // 工具实际写入源文档。完整角色可从根进入绑骨或调权，形态键必须先指定网格。
            return match &self.key {
                SceneObjectKey::Placement { mesh: None, .. } => action == SceneMenuAction::RigOrWeights,
                SceneObjectKey::Placement { mesh: Some(mesh), .. } =>
                    mesh.node_index.is_some() && mesh.mesh_index.is_some(),
                SceneObjectKey::SourceGlbData { file, .. } => file.source_mesh()
                    .is_some_and(|mesh| mesh.node_index.is_some() && mesh.mesh_index.is_some()),
                _ => false,
            };
        }
        // 打开独立标签只导航，不把无名网格当作可写的场景引用。动作和绑定仍要求旧的稳定身份。
        let can_open = |node: Option<usize>, mesh: Option<u32>, valid: bool| {
            node.is_some() && (valid || action == SceneMenuAction::EditSourceGlb && mesh.is_some())
        };
        if let SceneObjectKey::SourceGlbData { file, .. } = &self.key {
            return matches!(action, SceneMenuAction::Focus | SceneMenuAction::RevealGlb)
                || action == SceneMenuAction::EditSourceGlbAnimation && file.source_joint().is_some()
                || action.is_source_glb_open() && file.source_mesh().is_some_and(|m| can_open(m.node_index, m.mesh_index, m.valid));
        }
        if matches!(self.key, SceneObjectKey::MainFileAnimation(_)) { return false; }
        if let Some(shape) = action.light_shape() {
            return shape.available() && matches!(self.key, SceneObjectKey::MainSceneGlb);
        }
        if action == SceneMenuAction::NewWindZone {
            return super::wind::AVAILABLE && matches!(self.key, SceneObjectKey::MainSceneGlb);
        }
        if action == SceneMenuAction::NewBoundary {
            return matches!(self.key, SceneObjectKey::MainSceneGlb);
        }
        if action == SceneMenuAction::NewCinematic
            || action == SceneMenuAction::NewGlbContent && matches!(self.key, SceneObjectKey::PlacementTreeRoot)
        {
            return matches!(self.key, SceneObjectKey::MainSceneGlb | SceneObjectKey::PlacementTreeRoot);
        }
        if action.is_glb_shape() || action == SceneMenuAction::NewGlbContent {
            return matches!(self.key, SceneObjectKey::MainSceneGlb | SceneObjectKey::Placement { mesh: None, .. });
        }
        if matches!(action, SceneMenuAction::RemoveGlb | SceneMenuAction::DeleteGlbFile) {
            return matches!(self.key, SceneObjectKey::Placement { mesh: None, .. });
        }
        if action == SceneMenuAction::RenameSourceNode {
            return matches!(&self.key, SceneObjectKey::Placement { mesh: Some(mesh), .. }
                if mesh.node_index.is_some());
        }
        if action == SceneMenuAction::NewSourceFolder {
            return matches!(&self.key, SceneObjectKey::Placement { mesh, .. }
                if mesh.as_ref().is_none_or(|mesh| mesh.is_source_folder()));
        }
        if action == SceneMenuAction::DeleteSourceFolder {
            return matches!(&self.key, SceneObjectKey::Placement { mesh: Some(mesh), .. }
                if mesh.is_source_folder() && mesh.empty_source_folder);
        }
        if action == SceneMenuAction::NewPlacementFolder {
            return matches!(self.key, SceneObjectKey::MainSceneGlb | SceneObjectKey::PlacementTreeRoot
                | SceneObjectKey::PlacementFolder { .. } | SceneObjectKey::Group { .. });
        }
        if matches!(action, SceneMenuAction::NewEmptyGlb | SceneMenuAction::ChooseExistingGlb) {
            // 完整 GLB 摆放只登记在外层场景树，可以从空白处或外层文件夹发起。
            return matches!(self.key, SceneObjectKey::PlacementTreeRoot | SceneObjectKey::PlacementFolder { .. } | SceneObjectKey::Group { .. });
        }
        if matches!(self.key, SceneObjectKey::PlacementTreeRoot | SceneObjectKey::PlacementFolder { .. }) {
            return action == SceneMenuAction::Delete && matches!(self.key, SceneObjectKey::PlacementFolder { empty: true });
        }
        if matches!(self.key, SceneObjectKey::MainSceneGlb) {
            return matches!(action, SceneMenuAction::EditInBlender | SceneMenuAction::NewSceneAnimation);
        }
        // 游戏领域仍使用原六个菜单动作的位掩码，编辑器专属命令不进入该协议。
        if action == SceneMenuAction::NewSceneAnimation {
            return false;
        }
        if action.is_source_glb_open() {
            return matches!(&self.key, SceneObjectKey::Placement { mesh, .. }
                if mesh.as_ref().is_none_or(|m| can_open(m.node_index, m.mesh_index, m.valid)))
                || (action == SceneMenuAction::EditSourceGlbAnimation
                    && matches!(self.key, SceneObjectKey::SourceGlbAnimation { .. }));
        }
        if matches!(self.key, SceneObjectKey::SourceGlbAnimation { .. }) { return false; }
        if action.is_blender() {
            return matches!(self.key, SceneObjectKey::Placement { mesh: None, .. });
        }
        if action == SceneMenuAction::RevealGlb {
            return matches!(self.key, SceneObjectKey::Placement { .. });
        }
        match (&self.key, action) {
            (SceneObjectKey::AuthorCategory(_) | SceneObjectKey::Surface { .. }, _) => false,
            (SceneObjectKey::MainSceneAnimation(_), action) =>
                matches!(action, SceneMenuAction::Rename | SceneMenuAction::Copy | SceneMenuAction::Delete),
            (SceneObjectKey::Placement { mesh: Some(mesh), .. }, SceneMenuAction::Focus)
                if mesh.is_source_folder() => false,
            (SceneObjectKey::Placement { mesh: Some(mesh), .. },
                SceneMenuAction::Rename | SceneMenuAction::Copy | SceneMenuAction::Delete
                | SceneMenuAction::Visibility | SceneMenuAction::Lock) if mesh.node_index.is_some() => false,
            (SceneObjectKey::Boundary { .. }, action) =>
                matches!(action, SceneMenuAction::Focus | SceneMenuAction::Delete),
            (SceneObjectKey::Group { .. }, action) => action == SceneMenuAction::Focus,
            (SceneObjectKey::Water { kind, .. }, action) => {
                matches!(action, SceneMenuAction::Focus | SceneMenuAction::Delete)
                    || (matches!(kind, super::WaterAuthoringFeatureKind::StillWater)
                        && action == SceneMenuAction::Copy)
            }
            (SceneObjectKey::Vegetation { output: true, .. }, action) => {
                action == SceneMenuAction::Focus
            }
            (SceneObjectKey::Vegetation { .. }, SceneMenuAction::Rename) => false,
            (SceneObjectKey::Domain { actions, .. }, action) => actions & (1 << action as u8) != 0,
            (SceneObjectKey::Terrain { .. }, SceneMenuAction::Copy) => false,
            (
                SceneObjectKey::Subscene { .. },
                SceneMenuAction::Visibility | SceneMenuAction::Lock,
            ) => false,
            _ => true,
        }
    }

    pub fn allows(&self, action: SceneMenuAction) -> bool {
        self.supports(action)
            && match action {
                SceneMenuAction::ExpandDescendants | SceneMenuAction::CollapseDescendants | SceneMenuAction::CollapseOtherBranches
                | SceneMenuAction::BatchShow | SceneMenuAction::BatchHide | SceneMenuAction::BatchLock
                | SceneMenuAction::BatchUnlock | SceneMenuAction::BatchMoveFolder | SceneMenuAction::OpenCinematic
                | SceneMenuAction::NewHumanoid | SceneMenuAction::NewMotions
                | SceneMenuAction::NewSocket | SceneMenuAction::DeleteSocket
                | SceneMenuAction::CopyGlbObjects | SceneMenuAction::PasteGlbObjects | SceneMenuAction::BatchRename => false,
                SceneMenuAction::Focus | SceneMenuAction::Visibility | SceneMenuAction::Lock | SceneMenuAction::FillVegetation
                | SceneMenuAction::RevealGlb | SceneMenuAction::NewSceneAnimation | SceneMenuAction::NewCinematic | SceneMenuAction::NewPlacementFolder
                | SceneMenuAction::NewEmptyGlb | SceneMenuAction::ChooseExistingGlb | SceneMenuAction::NewGlbContent => {
                    true
                }
                SceneMenuAction::NewGlbCuboid | SceneMenuAction::NewGlbPlane
                | SceneMenuAction::NewPointLight | SceneMenuAction::NewSpotLight | SceneMenuAction::NewRectLight
                | SceneMenuAction::NewWindZone | SceneMenuAction::NewBoundary => !self.locked && !self.hidden,
                SceneMenuAction::Rename | SceneMenuAction::RenameSourceNode => !self.locked,
                SceneMenuAction::Delete if matches!(self.key, SceneObjectKey::MainSceneAnimation(_) | SceneObjectKey::Boundary { .. }) => !self.locked,
                SceneMenuAction::NewSourceFolder | SceneMenuAction::DeleteSourceFolder
                | SceneMenuAction::CleanLoosePlacements | SceneMenuAction::CleanUnusedMaterials => !self.locked && !self.hidden,
                SceneMenuAction::Delete if matches!(self.key, SceneObjectKey::PlacementFolder { empty: true }) => true,
                SceneMenuAction::EditSourceGlb | SceneMenuAction::EditSourceGlbAnimation | SceneMenuAction::NewSourceGlbAnimation => !self.locked,
                SceneMenuAction::RigOrWeights | SceneMenuAction::NewSourceMorph => !self.locked && !self.hidden,
                SceneMenuAction::EditInBlender => {
                    !self.locked && !self.hidden
                        && (self.copyable || matches!(self.key, SceneObjectKey::MainSceneGlb))
                }
                SceneMenuAction::Copy
                    if matches!(self.key, SceneObjectKey::Domain { copy_locked: true, .. }) =>
                {
                    self.copyable
                } // 原角色协议允许只读复制锁定层。
                SceneMenuAction::Copy | SceneMenuAction::Delete | SceneMenuAction::RemoveGlb | SceneMenuAction::DeleteGlbFile => {
                    !self.locked
                        && self.copyable
                        && (!self.hidden || !matches!(self.key, SceneObjectKey::Placement { .. }))
                }
            }
    }
}
