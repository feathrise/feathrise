//! 独立模型的场景树定位。复用公共视口相机和几何射线，只适配 GLB 网格的身份。

use super::{
    AssetPreviewState, AssetPreviewWorkspace, DocumentState, gltf_tree::{self, TreeState},
    animation::{AnimationPreviewRuntime, WeightBinding},
    types::{AssetPreviewContent, AssetPreviewModelSession, AssetPreviewModelTarget, AssetPreviewPhase},
};
use crate::{
    SceneEditorSystemSet,
    resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState},
    ui::{
        sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
        vegetation_preset_editor::VegetationPresetEditorState,
    },
    viewport::{components::ViewportHost, context::ViewportPointer},
};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_animation_model::{media::AssetPreviewSceneNode, surface::SurfaceIdentity};

#[derive(Clone, Copy)]
pub(super) enum MeshTarget {
    SceneNode(usize),
    Primitive(usize),
}

/// 树行和视口拾取只认领当前标签实际显示的模型。动作发布后，原 Scene0 已经隐藏。
#[derive(SystemParam)]
pub(crate) struct DisplayedModel<'w> {
    preview: Res<'w, AssetPreviewState>,
    media: Res<'w, AssetPreviewWorkspace>,
    documents: Res<'w, DocumentState>,
    workspace: Res<'w, VegetationPresetEditorState>,
    tree: Res<'w, TreeState>,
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

    fn node(&self, model: &AssetPreviewModelSession, path: &str, index: usize) -> Option<Entity> {
        let node = model.scene_nodes.get(&index)?;
        let Some(runtime) = self.runtime.as_deref().filter(|runtime| runtime.in_place_hidden_scene.is_some()
            && runtime.in_place_hidden_scene == self.preview.scene_root()) else { return Some(node.entity); };
        let binding = self.binding.as_deref()?;
        runtime.weight_frame_root(binding, path)?;
        let identity = binding.identity.as_ref()?;
        if !identity.retarget && identity.embedded_generation != Some(model.generation) { return None; }
        binding.model_node(runtime.front, index)
    }

    pub(crate) fn selected(&self) -> Option<AssetPreviewSceneNode> {
        let (model, path) = self.current()?;
        match model.target {
            AssetPreviewModelTarget::Primitive(id) => {
                model.selected_primitive.filter(|choice| choice.id == id)?;
                Some(AssetPreviewSceneNode { entity: model.primitive_root?, local_bounds: None })
            }
            AssetPreviewModelTarget::Scene0 => {
                let gltf_tree::FocusTarget::Node(index) = self.tree.focus_target(
                    self.documents.asset_root(), path, model.generation, self.media.expanded.as_ref()?.id,
                )? else { return None; };
                Some(AssetPreviewSceneNode {
                    entity: self.node(model, path, index)?,
                    local_bounds: model.scene_nodes.get(&index)?.local_bounds,
                })
            }
        }
    }
}

#[derive(SystemParam)]
struct SelectionInputGate<'w> {
    mesh_edit: Option<Res<'w, crate::authoring::mesh_edit::MeshEditState>>,
    movement: Option<Res<'w, crate::viewport::placement_move::PlacementMoveState>>,
}

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, input
        .after(super::opening::open)
        .after(crate::authoring::mesh_edit::MeshEditInput)
        .after(crate::viewport::placement_move::handle_placement_move)
        .after(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
        .in_set(SceneEditorSystemSet::Input));
}

fn input(
    mut editor: ResMut<SceneEditorState>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    guard: Res<SceneEditorNumericScrubMouseGuard>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut model_tree: ParamSet<(DisplayedModel, gltf_tree::TreeInput)>,
    pointer: ViewportPointer,
    identities: SurfaceIdentity,
    mut rays: MeshRayCast,
    mut reveal: Option<ResMut<crate::ui::gltf_browser::TreeReveal>>,
    gate: SelectionInputGate,
) {
    if !mouse.just_pressed(MouseButton::Left)
        || mouse.pressed(MouseButton::Right) || mouse.pressed(MouseButton::Middle)
        || !editor.open || editor.close_requested || editor.new_scene_dialog_open || editor.suppress_world_pick_this_frame
        || gate.mesh_edit.as_deref().is_some_and(|state| state.active())
        || gate.movement.as_deref().is_some_and(|movement| movement.owns_mouse())
        || pointer.document_host() != Some(ViewportHost::Asset)
        || matches!(sidebar.right, EditorRightSidebarTab::Weights | EditorRightSidebarTab::Rigging) || guard.blocked()
    {
        return; // 蒙皮、绑骨和其他已占用工具优先，稳定帧无需几何拾取。
    }
    let displayed = model_tree.p0();
    let (Some(ray), Some((model, path))) = (pointer.ray(ViewportHost::Asset), displayed.current()) else { return; };
    let hit_target = |entity| match model.target {
        AssetPreviewModelTarget::Scene0 => {
            let identity = identities.resolve(entity)?;
            (displayed.node(model, path, identity.node_index)? == identity.node)
                .then_some(MeshTarget::SceneNode(identity.node_index))
        }
        AssetPreviewModelTarget::Primitive(target) =>
            (model.primitive_root == Some(entity)).then_some(MeshTarget::Primitive(target.mesh)),
    };
    // 只允许当前模型真实网格进入相交。场景、参考网格和旧的隐藏模型不能遮挡本次点击。
    let accept = |entity| hit_target(entity).is_some();
    let settings = MeshRayCastSettings::default().with_filter(&accept);
    let hit = rays.cast_ray(ray, &settings).first();
    let Some((tree_revision, raw)) = hit.and_then(|(entity, _)| hit_target(*entity))
        .and_then(|target| displayed.tree.viewport_mesh_row(target)) else { return; };
    // 跟随开关只管展开、滚动，不得挡住对象点选或依赖屏幕上已挂载的树行。
    if model_tree.p1().select_row(tree_revision, raw, 0, &mut editor, &mut sidebar, Default::default())
        && sidebar.scene_tree.follow_selection && sidebar.scene_tree_visible()
        && let (Some(reveal), Some(path)) = (reveal.as_deref_mut(), editor.selected_asset.as_deref())
    {
        reveal.follow_asset(path, tree_revision, raw);
    }
}
