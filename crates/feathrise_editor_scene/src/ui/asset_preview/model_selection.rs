//! 独立模型的场景树定位。复用公共视口相机和几何射线，只适配 GLB 网格的身份。

use super::{
    AssetPreviewState, AssetPreviewWorkspace, DocumentState, gltf_tree::{self, TreeState}, morph_author,
    types::{AssetPreviewContent, AssetPreviewModelTarget, AssetPreviewPhase},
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
use feathrise_editor_animation_model::surface::SurfaceIdentity;

/// 真实网格点击的最新结果，同一个网格连续点击也推进序号。
#[derive(Resource, Default)]
pub(crate) struct AssetViewportTreeSelection {
    pub(crate) path: String,
    pub(crate) revision: u64,
    pub(crate) tree_revision: u64,
    pub(crate) raw: usize,
}

#[derive(Clone, Copy)]
pub(super) enum MeshTarget {
    SceneNode(usize),
    Primitive(usize),
}

#[derive(SystemParam)]
struct SelectionInputGate<'w> {
    mesh_edit: Option<Res<'w, crate::authoring::mesh_edit::MeshEditState>>,
    movement: Option<Res<'w, crate::viewport::placement_move::PlacementMoveState>>,
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<AssetViewportTreeSelection>().add_systems(Update, input
        .after(super::opening::open)
        .after(morph_author::input)
        .after(crate::authoring::mesh_edit::MeshEditInput)
        .after(crate::viewport::placement_move::handle_placement_move)
        .after(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
        .in_set(SceneEditorSystemSet::Input));
}

fn input(
    editor: Res<SceneEditorState>,
    sidebar: Res<SceneEditorSidebarState>,
    guard: Res<SceneEditorNumericScrubMouseGuard>,
    mouse: Res<ButtonInput<MouseButton>>,
    preview: Res<AssetPreviewState>,
    media: Res<AssetPreviewWorkspace>,
    documents: Res<DocumentState>,
    workspace: Res<VegetationPresetEditorState>,
    tree: Res<TreeState>,
    pointer: ViewportPointer,
    identities: SurfaceIdentity,
    nodes: Query<&GlobalTransform>,
    mut rays: MeshRayCast,
    mut selection: ResMut<AssetViewportTreeSelection>,
    mut morph: ResMut<morph_author::Tool>,
    gate: SelectionInputGate,
) {
    if !mouse.just_pressed(MouseButton::Left)
        || mouse.pressed(MouseButton::Right) || mouse.pressed(MouseButton::Middle)
        || !editor.open || editor.close_requested || editor.new_scene_dialog_open || editor.suppress_world_pick_this_frame
        || gate.mesh_edit.as_deref().is_some_and(|state| state.active())
        || gate.movement.as_deref().is_some_and(|movement| movement.owns_mouse())
        || (!morph.active() && (!sidebar.scene_tree.follow_selection || !sidebar.scene_tree_visible()))
        || matches!(sidebar.right, EditorRightSidebarTab::Weights | EditorRightSidebarTab::Rigging) || guard.blocked()
        || !preview.render_visible
        || !matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
        || !gltf_tree::current_source(&tree, &documents, &media, &preview, &workspace)
    {
        return; // 蒙皮、绑骨和其他已占用工具优先，稳定帧无需几何拾取。
    }
    let (Some(ray), Some(model), Some(path)) =
        (pointer.ray(ViewportHost::Asset), preview.model.as_ref(), preview.selected_path.as_deref()) else { return; };
    let hit_target = |entity| match model.target {
        AssetPreviewModelTarget::Scene0 => {
            let identity = identities.resolve(entity)?;
            (model.scene_nodes.get(&identity.node_index)?.entity == identity.node)
                .then_some(MeshTarget::SceneNode(identity.node_index))
        }
        AssetPreviewModelTarget::Primitive(target) =>
            (model.primitive_root == Some(entity)).then_some(MeshTarget::Primitive(target.mesh)),
    };
    // 只允许当前模型真实网格进入相交。场景、参考网格和旧的隐藏模型不能遮挡本次点击。
    let accept = |entity| hit_target(entity).is_some();
    let settings = MeshRayCastSettings::default().with_filter(&accept);
    let hit = rays.cast_ray(ray, &settings).first();
    if morph.active() {
        // 保持同一条射线和遮挡规则。先命中其他图元时不允许穿透选择当前图元。
        morph.pick(hit.and_then(|(entity, hit)| {
            let identity = identities.resolve(*entity)?;
            let matrix = nodes.get(identity.node).ok()?;
            Some((identity.node_index, identity.index, matrix, hit))
        }));
        return;
    }
    let Some((tree_revision, raw)) = hit.and_then(|(entity, _)| hit_target(*entity))
        .and_then(|target| tree.viewport_mesh_row(target)) else { return; };
    *selection = AssetViewportTreeSelection { path: path.to_owned(),
        revision: selection.revision.wrapping_add(1), tree_revision, raw };
}
