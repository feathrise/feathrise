//! 场景树菜单只冻结一条已呈现的对象身份；操作仍由原作者域执行。

use feathrise_scene_content::TerrainId;
use bevy::prelude::*;
use crate::ui::gltf_browser::mounted::MountedRow;

use crate::ui::{asset_preview::gltf_tree::TreeItemBinding, gltf_browser::tree_branches::BranchSubject};
use crate::{
    authoring::{EditorAuthoringSession, blender_mesh},
    resources::SceneEditorState,
};

pub use feathrise_editor_scene_model::tree::SceneMenuAction;
pub(crate) use feathrise_editor_scene_model::tree::{SceneObjectKey, SceneObjectTarget};

/// 需要核对活动文档的规则只在持有场景会话的入口执行。
pub(crate) trait SceneObjectAccess {
    fn domain_current(&self, domain: Option<&crate::game_authoring::scene_interaction::SceneInteractionState>) -> bool;
    fn current(
        &self,
        editor: &SceneEditorState,
        session: &EditorAuthoringSession,
    ) -> bool;
    fn current_document(&self, editor: &SceneEditorState, session: &EditorAuthoringSession) -> bool;
    fn menu_has(
        &self,
        action: SceneMenuAction,
        session: &EditorAuthoringSession,
    ) -> bool;
    fn glb_path<'a>(&self, session: &'a EditorAuthoringSession) -> Option<&'a str>;
    fn source_animation_path<'a>(&self, session: &'a EditorAuthoringSession) -> Option<&'a str>;
    fn referenced_glb_path<'a>(&self, session: &'a EditorAuthoringSession) -> Option<&'a str>;
}

impl SceneObjectAccess for SceneObjectTarget {
    /// 右键、双击与选择共用这条行绑定。失效时不能改动新文档的选择或重发旧动作。
    fn domain_current(&self, domain: Option<&crate::game_authoring::scene_interaction::SceneInteractionState>) -> bool {
        let SceneObjectKey::Domain { document_domain, generation, hash, .. } = &self.key else { return true; };
        domain.is_some_and(|port| port.enabled && port.observed_generation == *generation
            && port.snapshot.as_ref().is_some_and(|snapshot| snapshot.scene_id == self.scene_id
                && snapshot.document_domain == *document_domain && snapshot.hash == *hash))
    }

    fn current(
        &self,
        editor: &SceneEditorState,
        session: &EditorAuthoringSession,
    ) -> bool {
        !editor.close_requested && editor.pending_scene_transition.is_none()
            && self.current_document(editor, session)
    }

    /// 关闭和切换请求先停用菜单。已经确认的手势仍须在原文档上核验，直到真正开始切换。
    fn current_document(&self, editor: &SceneEditorState, session: &EditorAuthoringSession) -> bool {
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

    fn menu_has(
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

    fn glb_path<'a>(&self, session: &'a EditorAuthoringSession) -> Option<&'a str> {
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

    fn source_animation_path<'a>(&self, session: &'a EditorAuthoringSession) -> Option<&'a str> {
        let path = self.glb_path(session)?;
        let draft = session.draft.as_ref()?;
        // 主文件始终由场景事务持有，不能从某条引用绕进独立动画保存器。
        (!draft.placement_glb_hash.is_some() || draft.placements_path() != path).then_some(path)
    }

    /// 只对场景中的完整外部引用提供移除与删除，主 GLB 和内部节点沿用各自入口。
    fn referenced_glb_path<'a>(&self, session: &'a EditorAuthoringSession) -> Option<&'a str> {
        if !matches!(self.key, SceneObjectKey::Placement { mesh: None, .. }) {
            return None;
        }
        self.source_animation_path(session)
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

/// 批量重命名使用原树选区。动画、贴图等没有可见性控制，也可以独立选择。
#[derive(Clone)]
pub(crate) struct AssetSelection {
    pub(crate) rows: std::sync::Arc<Vec<usize>>,
    pub(super) visibility: bool,
    pub(crate) rename: Option<u64>,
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
        selected: Option<AssetSelection>,
        file: Option<TreeItemBinding>,
        objects: Option<feathrise_editor_animation_model::request::GlbObjectCommand>,
        /// 当前右键节点编号，及是否为空挂点。文件根和材质分组没有节点。
        node: Option<(usize, bool)>,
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
        if action == SceneMenuAction::BatchRename {
            return !creation && matches!(self, Self::Asset { selected: Some(s), .. } if s.rename.is_some());
        }
        if matches!(self, Self::Author { source, .. } if matches!(source.object.key, SceneObjectKey::GlbMaterials { .. }))
            || matches!(self, Self::Asset { binding, file: Some(_), node: None, .. } if binding.1 != usize::MAX)
        {
            return !creation && action == SceneMenuAction::CleanUnusedMaterials;
        }
        match self {
            Self::BranchOnly { .. } => false,
            Self::Author { source, .. } => action.is_creation_child(&source.object) == creation
                && source.object.menu_has(action, session),
            Self::Batch { .. } => !creation && action.is_batch(),
            Self::Cinematic { .. } => !creation && self.allows(action),
            Self::Asset { binding, selected, file, focus, node, objects, .. } => match action {
                SceneMenuAction::CopyGlbObjects => !creation && objects.as_ref().is_some_and(|cmd| cmd.1.is_some()),
                SceneMenuAction::PasteGlbObjects => !creation && objects.as_ref()
                    .is_some_and(|cmd| cmd.1.is_none() && cmd.0.clipboard.is_some()),
                SceneMenuAction::Focus => !creation && *focus && selected.is_none(),
                SceneMenuAction::NewGlbContent if node.is_some() => !creation && file.is_some(),
                SceneMenuAction::NewSocket => creation && node.is_some() && file.is_some(),
                SceneMenuAction::DeleteSocket => !creation && matches!(node, Some((_, true))) && file.is_some(),
                SceneMenuAction::NewGlbContent | SceneMenuAction::EditInBlender =>
                    file.is_some() && binding.1 == usize::MAX && !creation,
                action if action.is_asset_creation() => file.is_some() && binding.1 == usize::MAX && creation,
                SceneMenuAction::BatchShow | SceneMenuAction::BatchHide => !creation && selected.as_ref().is_some_and(|s| s.visibility),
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

pub(crate) use feathrise_editor_scene_model::tree::menu::FillVegetationPreset;

#[derive(Default)]
pub(super) enum MenuArgument {
    #[default]
    None,
    Name(String),
    VegetationPreset(FillVegetationPreset),
}
