//! GLB 只提供当前可见节点与公共树行的对应关系，点击、框选和射线由文档视口处理。

use super::{
    AssetPreviewState, AssetPreviewWorkspace, DocumentState, gltf_tree::{self, TreeState},
    animation::{AnimationPreviewRuntime, WeightBinding},
    types::{AssetPreviewContent, AssetPreviewModelSession, AssetPreviewModelTarget, AssetPreviewPhase},
};
use feathrise_editor_core::PresetWorkspaceState;
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_animation_model::{data::{ContentItem, ContentKind}, media::AssetPreviewSceneNode, surface::SurfaceIdentity};

pub(crate) use feathrise_editor_scene_model::selection::multi::ModelSelectionSource;

pub(super) use feathrise_editor_scene_model::tree::asset::MeshTarget;

/// 树行和视口拾取只认领当前标签实际显示的模型。动作发布后，原 Scene0 已经隐藏。
#[derive(SystemParam)]
pub(crate) struct DisplayedModel<'w> {
    preview: Res<'w, AssetPreviewState>,
    media: Res<'w, AssetPreviewWorkspace>,
    documents: Res<'w, DocumentState>,
    workspace: Res<'w, PresetWorkspaceState>,
    tree: Res<'w, TreeState>,
    selection: Option<Res<'w, feathrise_editor_animation_model::request::GlbTreeSelection>>,
    eyes: Option<Res<'w, super::tree_eyes::AssetTreeEyes>>,
    runtime: Option<Res<'w, AnimationPreviewRuntime>>,
    binding: Option<Res<'w, WeightBinding>>,
}

impl DisplayedModel<'_> {
    fn current(&self) -> Option<(&AssetPreviewModelSession, &str)> {
        let preview = &self.preview;
        if !preview.render_visible || preview.external_preview.is_some()
            || preview.selected_tab != Some(self.media.expanded.as_ref()?.id)
            || !matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
            || !gltf_tree::current_source(&self.tree, &self.documents, &self.media, preview, &self.workspace)
        { return None; }
        Some((preview.model.as_ref()?, preview.selected_path.as_deref()?))
    }

    /// 动画交替发布两个完整模型。隐藏原模型但新姿态还没有就绪时，不能把无命中当成点击空白。
    fn displayed_root(&self, model: &AssetPreviewModelSession, path: &str) -> Option<Entity> {
        let root = self.preview.current_model_root()?;
        let Some(runtime) = self.runtime.as_deref().filter(|runtime| runtime.in_place_hidden_scene == Some(root))
            else { return Some(root); };
        let binding = self.binding.as_deref()?;
        let identity = binding.identity.as_ref()?;
        if !identity.retarget && identity.embedded_generation != Some(model.generation) { return None; }
        runtime.weight_frame_root(binding, path)
    }

    fn node(&self, model: &AssetPreviewModelSession, path: &str, index: usize) -> Option<Entity> {
        let node = model.scene_nodes.get(&index)?;
        if self.displayed_root(model, path)? == self.preview.scene_root()? { return Some(node.entity); }
        self.binding.as_deref()?.model_node(self.runtime.as_deref()?.front, index)
    }

    pub(crate) fn selected(&self) -> Option<AssetPreviewSceneNode> {
        let (model, path) = self.current()?;
        match model.target {
            AssetPreviewModelTarget::Material(_) => None,
            AssetPreviewModelTarget::Primitive(id) => {
                model.selected_primitive.filter(|choice| choice.id == id)?;
                Some(AssetPreviewSceneNode { entity: model.primitive_root?, local_bounds: None })
            }
            AssetPreviewModelTarget::Scene0 => {
                let gltf_tree::FocusTarget::Node(index) = self.tree.focus_target(
                    self.documents.asset_root(), path, model.generation, self.media.expanded.as_ref()?.id,
                )? else { return None; };
                // 全选减项后主行可继续指向刚点的节点，轮廓只能交给仍在文件选区中的对象。
                if let Some(pick) = self.selection.as_ref().filter(|pick| pick.explicit_all)
                    && !pick.contains(&self.tree.selected.as_ref()?.absolute, ContentItem { kind: ContentKind::Node, id: index })
                { return None; }
                Some(AssetPreviewSceneNode {
                    entity: self.node(model, path, index)?,
                    local_bounds: model.scene_nodes.get(&index)?.local_bounds,
                })
            }
        }
    }

    pub(crate) fn source(&self) -> Option<ModelSelectionSource> {
        let (model, path) = self.current()?;
        // 临时展示球没有作者节点，不能从它开始拾取、框选或模型编辑。
        if matches!(model.target, AssetPreviewModelTarget::Material(_)) { return None; }
        Some(ModelSelectionSource {
            revision: self.tree.viewport_revision()?,
            tab: self.preview.selected_tab?,
            generation: model.generation,
            target: model.target,
            root: self.displayed_root(model, path)?,
            selection: self.selection.as_ref()?.revision,
            visibility: self.eyes.as_deref().map_or(Some(0), |eyes| eyes.visibility_stamp())?,
        })
    }

    /// 只接受当前显示代的真实表面，排除同屏场景、参考网格和旧的隐藏模型。
    pub(crate) fn hit_row(&self, entity: Entity, identities: &SurfaceIdentity) -> Option<usize> {
        let (model, path) = self.current()?;
        let target = match model.target {
            AssetPreviewModelTarget::Material(_) => return None,
            AssetPreviewModelTarget::Scene0 => {
                let identity = identities.resolve(entity)?;
                (self.node(model, path, identity.node_index)? == identity.node)
                    .then_some(MeshTarget::SceneNode(identity.node_index))?
            }
            AssetPreviewModelTarget::Primitive(id) =>
                (model.primitive_root == Some(entity)).then_some(MeshTarget::Primitive(id.mesh))?,
        };
        self.tree.viewport_mesh_row(target)
    }

    pub(crate) fn rows(&self) -> Option<std::ops::Range<usize>> {
        let (model, _) = self.current()?;
        match model.target {
            AssetPreviewModelTarget::Material(_) => None,
            AssetPreviewModelTarget::Scene0 => Some(self.tree.search_index()?.scene_zero()),
            AssetPreviewModelTarget::Primitive(id) => {
                let row = self.tree.viewport_mesh_row(MeshTarget::Primitive(id.mesh))?;
                Some(row..row + 1)
            }
        }
    }

    /// 框选遍历同一目录的原始行，折叠不隐藏三维对象。一个节点的多个图元只能产生一个选中项。
    pub(crate) fn row_position(&self, raw: usize, nodes: &Query<(&GlobalTransform, &InheritedVisibility)>) -> Option<Vec3> {
        let entity = self.row_entity(raw)?;
        let (transform, visible) = nodes.get(entity).ok()?;
        visible.get().then(|| transform.translation())
    }

    fn row_entity(&self, raw: usize) -> Option<Entity> {
        let (model, path) = self.current()?;
        match model.target {
            AssetPreviewModelTarget::Material(_) => None,
            AssetPreviewModelTarget::Scene0 => {
                let tree = self.tree.search_index()?;
                let node = tree.owner_node(raw)?;
                tree.scene_mesh_row(node)?;
                if self.tree.viewport_mesh_row(MeshTarget::SceneNode(node))? != raw { return None; }
                // 树眼睛只隐藏图元，节点本身可能仍可见。与单击一样排除被祖先遮罩的表面。
                if let Some(eyes) = self.eyes.as_deref()
                    && !eyes.node_visible(&self.tree, self.preview.scene_root()?, model.generation, raw)
                { return None; }
                self.node(model, path, node)
            }
            AssetPreviewModelTarget::Primitive(id) => {
                (self.tree.viewport_mesh_row(MeshTarget::Primitive(id.mesh))? == raw)
                    .then_some(model.primitive_root?)
            }
        }
    }

    pub(crate) fn selected_rows(&self) -> &[usize] {
        // 文件全选后，行号只为主项定位。Shift 框选由文件区间整组保留旧项，不能从行表补回减选项。
        if self.current().is_none() || self.selection.as_ref().is_some_and(|pick| pick.explicit_all) { return &[]; }
        self.tree.viewport_rows()
    }

    pub(crate) fn selection_count(&self) -> usize {
        if self.current().is_none() { return 0; }
        self.selection.as_ref().filter(|pick| pick.explicit_all)
            .map_or_else(|| self.tree.viewport_rows().len(), |pick| pick.visible_count().unwrap_or_default())
    }

    pub(crate) fn marker_rows(&self) -> impl Iterator<Item = Option<usize>> + '_ {
        let nodes = self.selection.as_ref().into_iter().flat_map(|pick| pick.file_nodes().rev());
        self.selected_rows().iter().rev().copied().map(Some)
            .chain(nodes.map(|id| self.tree.viewport_mesh_row(MeshTarget::SceneNode(id))))
    }
}
