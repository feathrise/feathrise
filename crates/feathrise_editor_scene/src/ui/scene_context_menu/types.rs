//! 场景树菜单只冻结一条已呈现的对象身份；操作仍由原作者域执行。

use bevy::prelude::*;
use feathrise_scene_content::{SceneId, SceneInstanceId, TerrainId};

use crate::ui::{asset_preview::gltf_tree::TreeItemBinding, gltf_browser::{EditorGltfMeshSelection, content::BranchOperation, tree_branches::BranchSubject}};
use crate::{
    authoring::{EditorAuthoringSession, blender_mesh},
    resources::SceneEditorState,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SceneObjectKey {
    Boundary { index: usize, id: String },
    PlacementTreeRoot,
    PlacementFolder { empty: bool },
    MainSceneGlb,
    GlbMaterials { file: crate::ui::gltf_browser::mounted::FileRow, placement: Option<usize> },
    LooseNodes, // 仅主场景目录中的未挂接节点分组。
    MainSceneAnimation(String), // 显示名可重复，菜单以主场景片段的稳定 ID 定位。
    MainFileAnimation(usize), // 主场景原文件的普通 glTF 片段，用真实源序号打开预览时间轴。
    AuthorCategory(crate::ui::scene_layers::AuthorLayerCategory),
    SourceGlbAnimation { index: usize, id: String, clip: feathrise_editor_animation_model::request::SourceAnimationClip },
    /// 网格数据、图元或关节持有确切来源，以便聚焦或打开源动画时保留原行。
    SourceGlbData { index: usize, id: String, file: crate::ui::gltf_browser::mounted::FileRow },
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
        kind: crate::types::WaterAuthoringFeatureKind,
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
        kind: crate::game_authoring::scene_interaction::DomainItemKind,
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
pub(crate) struct SceneObjectTarget {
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
}

impl SceneMenuAction {
    pub(super) const ALL: [Self; 45] = [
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
        Self::RemoveGlb,
        Self::DeleteGlbFile,
        Self::Delete,
        Self::DeleteSourceFolder,
        Self::CleanLoosePlacements,
        Self::CleanUnusedMaterials,
        Self::Visibility,
        Self::Lock,
        Self::BatchShow,
        Self::BatchHide,
        Self::BatchLock,
        Self::BatchUnlock,
        Self::BatchMoveFolder,
    ];

    pub(super) fn is_branch(self) -> bool {
        self.branch_operation().is_some()
    }

    pub(super) fn branch_operation(self) -> Option<BranchOperation> {
        match self {
            Self::ExpandDescendants => Some(BranchOperation::ExpandAll),
            Self::CollapseDescendants => Some(BranchOperation::CollapseAll),
            Self::CollapseOtherBranches => Some(BranchOperation::CollapseOthers),
            _ => None,
        }
    }

    pub(super) fn is_batch(self) -> bool {
        matches!(self, Self::BatchShow | Self::BatchHide | Self::BatchLock | Self::BatchUnlock | Self::BatchMoveFolder)
    }

    pub(super) fn is_blender(self) -> bool {
        self == Self::EditInBlender
    }

    pub(crate) fn is_source_animation(self) -> bool {
        matches!(self, Self::EditSourceGlbAnimation | Self::NewSourceGlbAnimation)
    }

    pub(crate) fn is_source_glb_open(self) -> bool {
        matches!(self, Self::EditSourceGlb | Self::RigOrWeights | Self::NewSourceMorph) || self.is_source_animation()
    }

    // 基础人形和动作只写入独立 GLB，不能落到场景的摆放或引用网格创建分支。
    pub(super) fn is_asset_creation(self) -> bool {
        self.is_glb_shape() || matches!(self, Self::NewHumanoid | Self::NewMotions | Self::NewSourceGlbAnimation)
    }

    pub(crate) fn is_glb_shape(self) -> bool {
        matches!(self, Self::NewGlbCuboid | Self::NewGlbPlane)
    }

    pub(super) fn light_shape(self) -> Option<crate::authoring::local_lights::Shape> {
        use crate::authoring::local_lights::Shape;
        match self {
            Self::NewPointLight => Some(Shape::Point),
            Self::NewSpotLight => Some(Shape::DEFAULT_SPOT),
            Self::NewRectLight => Some(Shape::DEFAULT_RECT),
            _ => None,
        }
    }

    pub(super) fn is_creation_child(self, target: &SceneObjectTarget) -> bool {
        self.is_glb_shape() || self.is_effect_creation() || matches!(self, Self::NewSceneAnimation | Self::NewCinematic | Self::NewBoundary)
            || self == Self::NewSourceGlbAnimation && matches!(target.key, SceneObjectKey::Placement { mesh: None, .. })
    }

    pub(super) fn is_effect_creation(self) -> bool {
        self == Self::NewWindZone || self.light_shape().is_some()
    }

    pub(super) fn panel_actions(creation: bool) -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().filter(move |action| match action {
            Self::NewSceneAnimation | Self::NewCinematic | Self::NewGlbCuboid | Self::NewGlbPlane | Self::NewHumanoid | Self::NewMotions | Self::NewBoundary => creation,
            // 源动画在 GLB 根行是子项，仍为独立源网格行保留原菜单入口。
            Self::NewSourceGlbAnimation => true,
            _ => action.is_effect_creation() == creation,
        })
    }

    pub(super) fn opens_submenu(self) -> bool {
        matches!(self, Self::NewGlbContent | Self::FillVegetation)
    }

    pub(super) fn requests_name(self) -> bool {
        matches!(self, Self::Rename | Self::RenameSourceNode | Self::NewPlacementFolder | Self::NewEmptyGlb | Self::NewSourceFolder | Self::BatchMoveFolder)
    }

    pub(super) fn label(self, target: Option<&SceneObjectTarget>, creation: bool) -> &'static str {
        match self {
            Self::Focus => "聚焦到对象",
            Self::OpenCinematic => "打开时间轴",
            Self::ExpandDescendants => "全部展开",
            Self::CollapseDescendants => "全部折叠",
            Self::CollapseOtherBranches => "收起其他分支",
            Self::BatchShow => "显示所选",
            Self::BatchHide => "隐藏所选",
            Self::BatchLock => "锁定所选",
            Self::BatchUnlock => "解锁所选",
            Self::BatchMoveFolder => "移动到文件夹…",
            Self::Rename | Self::RenameSourceNode => "重命名",
            Self::Copy if target.is_none_or(|target| !matches!(target.key, SceneObjectKey::Placement { .. })) => "复制副本",
            Self::Copy => "复制",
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
            Self::NewPointLight => "点光源",
            Self::NewSpotLight => "聚光灯",
            Self::NewRectLight => "矩形面光源",
            Self::NewWindZone => crate::authoring::wind_zones::LABEL,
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
    pub(crate) fn mesh_placement(scene_id: &SceneId, revision: u64, index: usize,
        record: &feathrise_scene_content::ScenePlacementRecord) -> Self {
        Self {
            scene_id: scene_id.clone(), revision,
            key: SceneObjectKey::Placement { index, id: record.id.clone(), mesh: None },
            name: record.editor.name.clone(), hidden: record.editor.hidden, locked: record.editor.locked, copyable: false,
        }
    }

    pub(crate) fn validate_name(&self, name: &str) -> Result<(), &'static str> {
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

    /// 右键、双击与选择共用这条行绑定。失效时不能改动新文档的选择或重发旧动作。
    pub(super) fn domain_current(&self, domain: Option<&crate::game_authoring::scene_interaction::SceneInteractionState>) -> bool {
        let SceneObjectKey::Domain { document_domain, generation, hash, .. } = &self.key else { return true; };
        domain.is_some_and(|port| port.enabled && port.observed_generation == *generation
            && port.snapshot.as_ref().is_some_and(|snapshot| snapshot.scene_id == self.scene_id
                && snapshot.document_domain == *document_domain && snapshot.hash == *hash))
    }

    pub(crate) fn current(
        &self,
        editor: &SceneEditorState,
        session: &EditorAuthoringSession,
    ) -> bool {
        !editor.close_requested && editor.pending_scene_transition.is_none()
            && self.current_document(editor, session)
    }

    /// 关闭和切换请求先停用菜单。已经确认的手势仍须在原文档上核验，直到真正开始切换。
    pub(crate) fn current_document(&self, editor: &SceneEditorState, session: &EditorAuthoringSession) -> bool {
        let Some(draft) = session.draft.as_ref().filter(|draft| {
            editor.open
                && !editor.scene_transition_in_progress
                && !session.saving
                && editor.selected_scene_id.as_ref() == Some(&self.scene_id)
                && draft.scene_id == self.scene_id
                && session.revision == self.revision
        }) else {
            return false;
        };
        match &self.key {
            SceneObjectKey::PlacementTreeRoot | SceneObjectKey::AuthorCategory(_) => true,
            SceneObjectKey::PlacementFolder { .. } => draft.object_folders.contains(&self.name),
            SceneObjectKey::GlbMaterials { file, placement } => file.material_path(*placement, draft).is_some(),
            SceneObjectKey::MainSceneGlb | SceneObjectKey::LooseNodes => draft.placement_glb_hash.is_some(),
            SceneObjectKey::MainSceneAnimation(id) => draft.placement_glb_hash.is_some()
                && draft.motion.clip_name_for(id).is_some(),
            SceneObjectKey::MainFileAnimation(source) => draft.placement_glb_hash.is_some()
                && draft.motion.foreign_clip_by_source(*source) == Some(self.name.as_str()),
            SceneObjectKey::Placement { index, id, .. } | SceneObjectKey::SourceGlbAnimation { index, id, .. }
            | SceneObjectKey::SourceGlbData { index, id, .. } => draft
                .placements
                .placements
                .get(*index)
                .is_some_and(|record| &record.id == id),
            SceneObjectKey::Group { first_member, id } => draft.placements.placements
                .get(*first_member).is_some_and(|record| &record.id == id
                    && draft.object_folders.contains_member(&self.name, &record.editor.group)),
            SceneObjectKey::Terrain { index, id } => draft
                .manifest
                .terrains
                .as_ref()
                .map_or(*index == 0 && *id == TerrainId::legacy(), |objects| {
                    objects.get(*index).is_some_and(|object| &object.id == id)
                }),
            SceneObjectKey::Subscene { index, id } => draft
                .manifest
                .subscenes
                .get(*index)
                .is_some_and(|record| &record.id == id),
            SceneObjectKey::Water { kind, index, id, terrain } => {
                crate::authoring::terrain_documents::root_water::listed_source(draft, terrain.as_ref()).is_some_and(|water| {
                    use crate::types::WaterAuthoringFeatureKind::*;
                    match kind {
                        StillWater => water.layers.get(*index).map(|item| &item.id),
                        River => water.rivers.get(*index).map(|item| &item.id),
                        Waterfall => water.waterfalls.get(*index).map(|item| &item.id),
                    }
                    .is_some_and(|current| current == id)
                })
            }
            SceneObjectKey::Vegetation { terrain, cold: Some((slot, _)), .. } => {
                draft.manifest.terrains.as_ref().and_then(|objects| objects.get(*slot))
                    .is_some_and(|object| terrain.as_ref() == Some(&object.id) && object.vegetation_path.is_some())
            }
            SceneObjectKey::Vegetation { index, id, output, terrain, cold: None } => {
                crate::ui::scene_layers::vegetation_source(draft, terrain.as_ref()).is_some_and(|vegetation| {
                    if *output {
                        vegetation
                            .layers
                            .get(*index)
                            .is_some_and(|item| &item.id == id)
                    } else {
                        vegetation
                            .authoring
                            .as_ref()
                            .and_then(|authoring| authoring.layers.get(*index))
                            .is_some_and(|item| &item.id == id)
                    }
                })
            }
            SceneObjectKey::Surface { terrain, cold: Some((slot, _)), .. } => {
                draft.manifest.terrains.as_ref().and_then(|objects| objects.get(*slot))
                    .is_some_and(|object| terrain.as_ref() == Some(&object.id) && object.surface_path.is_some())
            }
            SceneObjectKey::Surface { index, id, terrain, cold: None } => {
                crate::ui::scene_layers::surface_source(draft, terrain.as_ref())
                    .and_then(|surface| surface.layers.get(*index))
                    .is_some_and(|layer| &layer.id == id)
            }
            SceneObjectKey::Boundary { index, id } => draft.boundaries.as_ref().and_then(|b| b.paths.get(*index)).is_some_and(|p| &p.id == id),
            SceneObjectKey::Domain { document_domain, hash, .. } => draft.domain.as_ref()
                .is_some_and(|document| document.domain == *document_domain && document.hash() == hash),

        }
    }

    pub(super) fn menu_has(
        &self,
        action: SceneMenuAction,
        session: &EditorAuthoringSession,
    ) -> bool {
        match action {
            SceneMenuAction::RemoveGlb | SceneMenuAction::DeleteGlbFile => {
                return self.referenced_glb_path(session).is_some();
            }
            SceneMenuAction::Delete if self.referenced_glb_path(session).is_some() => return false,
            _ => {}
        }
        if let (SceneObjectKey::Boundary { index, id }, SceneMenuAction::Focus) = (&self.key, action) {
            return session.draft.as_ref().and_then(|draft| draft.boundaries.as_ref())
                .and_then(|doc| doc.paths.get(*index)).is_some_and(|path| &path.id == id);
        }
        if matches!(self.key, SceneObjectKey::MainSceneGlb) {
            return self.supports(action) && session.draft.as_ref().is_some_and(|draft|
                draft.scene_id == self.scene_id && draft.placement_glb_hash.is_some()
                    && (action != SceneMenuAction::NewSceneAnimation || draft.motion.available())
                    && (action != SceneMenuAction::NewBoundary || draft.manifest.is_data_driven()));
        }
        if action == SceneMenuAction::NewGlbContent {
            return self.key == SceneObjectKey::PlacementTreeRoot || self.referenced_glb_path(session).is_some();
        }
        if action.is_glb_shape() {
            // 单网格或单个 primitive 的引用无法呈现添加到整个 GLB 的新节点。
            return self.referenced_glb_path(session).is_some()
                && matches!(self.key, SceneObjectKey::Placement { index, .. }
                    if session.draft.as_ref().and_then(|draft| draft.placements.placements.get(index))
                        .is_some_and(|record| record.asset_target.is_scene0()));
        }
        if action.is_source_glb_open() {
            return self.supports(action) && self.source_animation_path(session).is_some();
        }
        if action == SceneMenuAction::RevealGlb {
            return self.supports(action) && self.glb_path(session).is_some();
        }
        if matches!(action, SceneMenuAction::RenameSourceNode | SceneMenuAction::NewSourceFolder | SceneMenuAction::DeleteSourceFolder) {
            return self.supports(action) && self.glb_path(session).is_some()
                && matches!(&self.key, SceneObjectKey::Placement { index, .. }
                    if session.draft.as_ref().is_some_and(|draft|
                        draft.placements.placements.get(*index).is_some_and(|record| record.asset_target.is_scene0())));
        }
        if !action.is_blender() {
            return self.supports(action);
        }
        let (Some(draft), SceneObjectKey::Placement { index, id, mesh: None }) =
            (session.draft.as_ref(), &self.key)
        else {
            return false;
        };
        // 会话对应完整摆放，避免右键子网格时替换它所属的整个 GLB。
        draft.scene_id == self.scene_id && draft.placements.placements.get(*index)
            .is_some_and(|record| &record.id == id && blender_mesh::supports(draft, record))
    }

    pub(crate) fn glb_path<'a>(&self, session: &'a EditorAuthoringSession) -> Option<&'a str> {
        let (SceneObjectKey::Placement { index, id, .. } | SceneObjectKey::SourceGlbAnimation { index, id, .. }
            | SceneObjectKey::SourceGlbData { index, id, .. }) = &self.key else {
            return None;
        };
        let draft = session.draft.as_ref().filter(|draft| draft.scene_id == self.scene_id)?;
        let record = draft.placements.placements.get(*index)
            .filter(|record| &record.id == id && !record.asset_target.is_builtin())?;
        // 子网格与完整实例都定位持久化记录引用的 GLB 文件。
        let path = std::path::Path::new(&record.asset_path);
        path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("glb"))
            .then_some(record.asset_path.as_str())
    }

    pub(crate) fn source_animation_path<'a>(&self, session: &'a EditorAuthoringSession) -> Option<&'a str> {
        let path = self.glb_path(session)?;
        let draft = session.draft.as_ref()?;
        // 主文件始终由场景事务持有，不能从某条引用绕进独立动画保存器。
        (!draft.placement_glb_hash.is_some() || draft.placements_path() != path).then_some(path)
    }

    /// 只对场景中的完整外部引用提供移除与删除，主 GLB 和内部节点沿用各自入口。
    pub(crate) fn referenced_glb_path<'a>(&self, session: &'a EditorAuthoringSession) -> Option<&'a str> {
        if !matches!(self.key, SceneObjectKey::Placement { mesh: None, .. }) {
            return None;
        }
        self.source_animation_path(session)
    }

    fn supports(&self, action: SceneMenuAction) -> bool {
        if matches!(self.key, SceneObjectKey::GlbMaterials { .. }) {
            return action == SceneMenuAction::CleanUnusedMaterials;
        }
        if action.is_branch() || action.is_batch() || matches!(action, SceneMenuAction::OpenCinematic
            | SceneMenuAction::NewHumanoid | SceneMenuAction::NewMotions | SceneMenuAction::CleanUnusedMaterials) { return false; }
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
            return crate::authoring::wind_zones::AVAILABLE && matches!(self.key, SceneObjectKey::MainSceneGlb);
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
                    || (matches!(kind, crate::types::WaterAuthoringFeatureKind::StillWater)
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

    pub(crate) fn allows(&self, action: SceneMenuAction) -> bool {
        self.supports(action)
            && match action {
                SceneMenuAction::ExpandDescendants | SceneMenuAction::CollapseDescendants | SceneMenuAction::CollapseOtherBranches
                | SceneMenuAction::BatchShow | SceneMenuAction::BatchHide | SceneMenuAction::BatchLock
                | SceneMenuAction::BatchUnlock | SceneMenuAction::BatchMoveFolder | SceneMenuAction::OpenCinematic
                | SceneMenuAction::NewHumanoid | SceneMenuAction::NewMotions => false,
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

#[derive(Clone, PartialEq)]
pub(super) struct SceneMenuRow {
    pub row: Entity,
    pub object: SceneObjectTarget,
}

/// 共用同一套真实双击门。GLB 内容需同时核对虚行和文件代次，不能借用场景对象身份。
#[derive(PartialEq)]
pub(super) enum TreeClickTarget {
    Scene(SceneMenuRow),
    Asset { row: Entity, binding: (u64, usize), clip: Option<feathrise_editor_animation_model::request::GlbTreeRow> },
    Cinematic { row: Entity, revision: u64, path: std::path::PathBuf },
}

#[derive(Clone)]
pub(super) enum MenuTarget {
    Author { source: SceneMenuRow, branch: Option<BranchSubject> },
    Batch { source: SceneMenuRow, branch: Option<BranchSubject>, target: super::batch::BatchTarget },
    BranchOnly { row: Entity, branch: BranchSubject },
    Cinematic {
        row: Entity,
        revision: u64,
        path: std::path::PathBuf,
        stamp: feathrise_editor_project_browser_model::file_operations::FileEntryStamp,
    },
    Asset {
        row: Entity,
        binding: (u64, usize),
        branch: bool,
        focus: bool,
        selected: Option<std::sync::Arc<Vec<usize>>>,
        file: Option<TreeItemBinding>,
    },
}

impl MenuTarget {
    pub(super) fn author(row: Entity, object: SceneObjectTarget) -> Self {
        Self::Author { source: SceneMenuRow { row, object }, branch: None }
    }

    pub(super) fn source(&self) -> Option<&SceneMenuRow> {
        match self {
            Self::Author { source, .. } | Self::Batch { source, .. } => Some(source),
            Self::Asset { .. } | Self::Cinematic { .. } | Self::BranchOnly { .. } => None,
        }
    }

    pub(super) fn branch(&self) -> Option<BranchSubject> {
        match self {
            Self::Author { branch, .. } | Self::Batch { branch, .. } => *branch,
            Self::BranchOnly { branch, .. } => Some(*branch),
            Self::Asset { binding, branch: true, .. } => Some(BranchSubject::Asset(*binding)),
            _ => None,
        }
    }

    pub(super) fn shows(&self, action: SceneMenuAction, session: &EditorAuthoringSession, creation: bool) -> bool {
        // 所有目录按同一规则提供分支操作。多选不扩大操作范围，根行没有其他同级分支。
        if action.is_branch() {
            return !creation && self.branch().is_some_and(|branch|
                !branch.is_root() || action != SceneMenuAction::CollapseOtherBranches);
        }
        if matches!(self, Self::Author { source, .. } if matches!(source.object.key, SceneObjectKey::GlbMaterials { .. }))
            || matches!(self, Self::Asset { binding, file: Some(_), .. } if binding.1 != usize::MAX)
        {
            return !creation && action == SceneMenuAction::CleanUnusedMaterials;
        }
        match self {
            Self::BranchOnly { .. } => false,
            Self::Author { source, .. } => action.is_creation_child(&source.object) == creation
                && source.object.menu_has(action, session),
            Self::Batch { .. } => !creation && action.is_batch(),
            Self::Cinematic { .. } => !creation && self.allows(action),
            Self::Asset { binding, selected, file, focus, .. } => match action {
                SceneMenuAction::Focus => !creation && *focus && selected.is_none(),
                SceneMenuAction::NewGlbContent | SceneMenuAction::EditInBlender =>
                    file.is_some() && binding.1 == usize::MAX && !creation,
                action if action.is_asset_creation() => file.is_some() && binding.1 == usize::MAX && creation,
                SceneMenuAction::BatchShow | SceneMenuAction::BatchHide => !creation && selected.is_some(),
                _ => false,
            },
        }
    }

    pub(super) fn allows(&self, action: SceneMenuAction) -> bool {
        match self {
            Self::Author { source, .. } if !action.is_branch() => source.object.allows(action),
            Self::Cinematic { .. } => matches!(action, SceneMenuAction::OpenCinematic | SceneMenuAction::Rename | SceneMenuAction::Delete),
            _ => true, // 菜单项展示已按目标类型判定；分支仅修改当前视图。
        }
    }
}

#[derive(Clone)]
pub(crate) struct SceneObjectRequest {
    pub target: SceneObjectTarget,
    pub action: SceneMenuAction,
    pub name: String,
}

/// 菜单项以植被库的规范 ID 绑定显示内容，换代后旧点击不能创建另一份预设。
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct FillVegetationPreset {
    pub id: String,
    pub catalog_revision: u64,
}

impl FillVegetationPreset {
    pub(crate) fn current(&self, catalog: Option<&feathrise_scene_content::VegetationPresetRegistry>) -> bool {
        catalog.is_some_and(|catalog| catalog.revision == self.catalog_revision && catalog.resolve(&self.id).is_some())
    }
}

#[derive(Default)]
pub(super) enum MenuArgument {
    #[default]
    None,
    Name(String),
    VegetationPreset(FillVegetationPreset),
}
