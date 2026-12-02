//! 独立模型的场景树定位。复用公共视口相机和几何射线，只适配 GLB 网格的身份。

use super::{
    AssetPreviewState, AssetPreviewWorkspace, DocumentState, gltf_tree::{self, TreeState}, morph_author,
    types::{AssetPreviewCamera, AssetPreviewCanvas, AssetPreviewContent, AssetPreviewModelTarget, AssetPreviewPhase},
};
use crate::{
    SceneEditorSystemSet,
    components::SceneEditorOrientationAxisRoot,
    resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState},
    ui::{
        sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
        vegetation_preset_editor::VegetationPresetEditorState,
    },
    viewport::{components::ViewportHost, placement_move::MoveCamera, shading},
};
use bevy::{ecs::system::SystemParam, prelude::*, ui::RelativeCursorPosition, window::PrimaryWindow};
use feathrise_editor_animation_model::types::{EmbeddedNodeIndex, EmbeddedPrimitive};
use feathrise_editor_ui::UiInteraction;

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
struct ViewportPointer<'w, 's> {
    canvases: Query<'w, 's, (&'static ComputedNode, &'static RelativeCursorPosition, &'static UiInteraction), With<AssetPreviewCanvas>>,
    cameras: Query<'w, 's, (&'static Projection, &'static GlobalTransform), With<AssetPreviewCamera>>,
    axis: Query<'w, 's, (&'static Node, &'static RelativeCursorPosition, &'static ViewportHost), With<SceneEditorOrientationAxisRoot>>,
    shading: shading::Pointer<'w, 's>,
    window: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
}

impl ViewportPointer<'_, '_> {
    fn ray(&self) -> Option<Ray3d> {
        if !self.window.single().is_ok_and(|window| window.focused) || self.shading.cursor_over()
            || self.axis.iter().any(|(node, cursor, host)| *host == ViewportHost::Asset
                && node.display != Display::None && cursor.cursor_over())
        {
            return None;
        }
        let (canvas, cursor, interaction) = self.canvases.single().ok()?;
        if *interaction == UiInteraction::None || !cursor.cursor_over() { return None; }
        let (projection, transform) = self.cameras.single().ok()?;
        MoveCamera::from_projection(projection, transform, canvas.size(), canvas.inverse_scale_factor())?
            .ray(cursor.normalized?)
    }
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<AssetViewportTreeSelection>().add_systems(Update, input
        .after(super::opening::open)
        .after(morph_author::input)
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
    meshes: Query<(&ChildOf, Option<&EmbeddedPrimitive>), With<Mesh3d>>,
    nodes: Query<(&EmbeddedNodeIndex, &GlobalTransform)>,
    mut rays: MeshRayCast,
    mut selection: ResMut<AssetViewportTreeSelection>,
    mut morph: ResMut<morph_author::Tool>,
) {
    if !mouse.just_pressed(MouseButton::Left)
        || mouse.pressed(MouseButton::Right) || mouse.pressed(MouseButton::Middle)
        || !editor.open || editor.close_requested || editor.new_scene_dialog_open || editor.suppress_world_pick_this_frame
        || (!morph.active() && (!sidebar.scene_tree_follow_selection || !sidebar.scene_tree_visible()))
        || matches!(sidebar.right, EditorRightSidebarTab::Weights | EditorRightSidebarTab::Rigging) || guard.blocked()
        || !preview.render_visible
        || !matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
        || !gltf_tree::current_source(&tree, &documents, &media, &preview, &workspace)
    {
        return; // 蒙皮、绑骨和其他已占用工具优先，稳定帧无需几何拾取。
    }
    let (Some(ray), Some(model), Some(path)) =
        (pointer.ray(), preview.model.as_ref(), preview.selected_path.as_deref()) else { return; };
    let hit_target = |entity| match model.target {
        AssetPreviewModelTarget::Scene0 => {
            let parent = meshes.get(entity).ok()?.0.parent();
            let (indexed, _) = nodes.get(parent).ok()?;
            let node = indexed.0;
            (model.scene_nodes.get(&node)?.entity == parent).then_some(MeshTarget::SceneNode(node))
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
            let (parent, primitive) = meshes.get(*entity).ok()?;
            let (node, matrix) = nodes.get(parent.parent()).ok()?;
            Some((node.0, primitive?.index, matrix, hit))
        }));
        return;
    }
    let Some((tree_revision, raw)) = hit.and_then(|(entity, _)| hit_target(*entity))
        .and_then(|target| tree.viewport_mesh_row(target)) else { return; };
    *selection = AssetViewportTreeSelection { path: path.to_owned(),
        revision: selection.revision.wrapping_add(1), tree_revision, raw };
}
