//! 场景、网格编辑和预览共享的指针所有者。控制器不查询自己的捕获，允许拖出原区域后收尾。

use crate::{authoring, resources, ui, viewport};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_ui::{ActiveNumericInputScrub, animation_timeline::TimelineDockPointer, data_table::ResizeCapture};

#[derive(SystemParam)]
pub(crate) struct PointerOwners<'w> {
    tree: Option<Res<'w, ui::scene_context_menu::SceneContextMenuState>>,
    assets: Option<Res<'w, ui::asset_context_menu::AssetContextMenuState>>,
    folders: Option<Res<'w, ui::scene_sidebar::SceneDirectoryMenuState>>,
    tabs: Option<Res<'w, ui::asset_preview::AssetTabMenuState>>,
    popup: Option<Res<'w, ui::project_browser::ProjectBrowserPopup>>,
    audio: Option<Res<'w, ui::asset_preview::AudioReadout>>,
    minimap: Option<Res<'w, ui::asset_preview::DocumentMinimapState>>,
    animation: Option<Res<'w, ui::asset_preview::AnimationEditorState>>,
    status: Option<Res<'w, ui::status_bar::EditorStatusBarState>>,
    objects: Option<Res<'w, ui::scene_objects::SceneObjectState>>,
    terrain: Option<Res<'w, ui::terrain_objects::TerrainObjectsEditorState>>,
    help: Option<Res<'w, ui::context_help::EditorContextHelpState>>,
    shapes: Option<Res<'w, authoring::basic_shapes::BasicShapeState>>,
    brush: Option<Res<'w, viewport::spatial_brush::SpatialBrushState>>,
    subscene: Option<Res<'w, viewport::subscenes::SubsceneTransformState>>,
    placement: Option<Res<'w, viewport::placement_move::PlacementMoveState>>,
    selection: Option<Res<'w, viewport::multi_select::PlacementSelectionSet>>,
}

impl PointerOwners<'_> {
    pub(crate) fn owns_mouse(&self) -> bool {
        self.tree_owns_mouse() || self.other_owns_mouse()
    }

    // 网格编辑允许自己的场景树菜单暂停当前操作，其他所有者接管时按外部中断处理。
    pub(crate) fn tree_owns_mouse(&self) -> bool {
        self.tree.as_ref().is_some_and(|state| state.owns_mouse())
    }

    pub(crate) fn other_owns_mouse(&self) -> bool {
        self.assets.as_ref().is_some_and(|state| state.owns_mouse())
            || self.folders.as_ref().is_some_and(|state| state.owns_mouse())
            || self.tabs.as_ref().is_some_and(|state| state.owns_mouse())
            || self.popup.as_ref().is_some_and(|state| state.owns_mouse())
            || self.audio.as_ref().is_some_and(|state| state.owns_mouse())
            || self.minimap.as_ref().is_some_and(|state| state.owns_mouse())
            || self.animation.as_ref().is_some_and(|state| state.owns_mouse())
            || self.status.as_ref().is_some_and(|state| state.owns_mouse())
            || self.objects.as_ref().is_some_and(|state| state.busy())
            || self.terrain.as_ref().is_some_and(|state| state.owns_mouse())
            || self.help.as_ref().is_some_and(|state| state.owns_mouse())
            || self.shapes.as_ref().is_some_and(|state| state.owns_mouse())
            || self.brush.as_ref().is_some_and(|state| state.owns_mouse())
            || self.subscene.as_ref().is_some_and(|state| state.owns_mouse())
            || self.placement.as_ref().is_some_and(|state| state.owns_mouse())
            || self.selection.as_ref().is_some_and(|state| state.owns_mouse())
    }
}

/// 视口控制器早于鼠标释放门运行，二者必须查询同一组当帧捕获源。
#[derive(SystemParam)]
pub(crate) struct PointerCapture<'w, 's> {
    owners: PointerOwners<'w>,
    scrub: Option<Res<'w, ActiveNumericInputScrub>>,
    layout: Option<Res<'w, resources::SceneEditorLayoutState>>,
    scene_drag: Option<Res<'w, resources::SceneBrowserDragState>>,
    tree_drag: Option<Res<'w, ui::gltf_browser::PlacementTreeDrag>>,
    weights: Option<Res<'w, ui::asset_preview::weights::WeightEditor>>,
    rigging: Option<Res<'w, ui::asset_preview::rigging::RiggingState>>,
    files: Option<Res<'w, ui::file_manager::FileManagerState>>,
    batch: Option<Res<'w, authoring::placement_batch::PlacementBatchState>>,
    mesh: Option<Res<'w, authoring::mesh_edit::MeshEditState>>,
    rules: Query<'w, 's, &'static Node, With<ui::asset_preview::documents::RulesEditorDialogOverlay>>,
    resize: Option<Res<'w, ResizeCapture>>,
    studio: Option<Res<'w, ui::asset_preview::documents::animation_controller::ControllerActivity>>,
    dock: Option<Res<'w, TimelineDockPointer>>,
}

impl PointerCapture<'_, '_> {
    pub(crate) fn active(&self) -> bool {
        self.owners.owns_mouse()
            || self.scrub.as_ref().is_some_and(|state| state.owns_mouse())
            || self.layout.as_ref().is_some_and(|state| state.owns_mouse_this_frame || state.drag.is_some())
            || self.scene_drag.as_ref().is_some_and(|drag| drag.blocks_other_mouse())
            || self.tree_drag.as_ref().is_some_and(|drag| drag.owns_mouse())
            || self.weights.as_ref().is_some_and(|state| state.owns_mouse())
            || self.rigging.as_ref().is_some_and(|state| state.owns_mouse())
            || self.files.as_ref().is_some_and(|state| state.owns_mouse())
            || self.batch.as_ref().is_some_and(|state| state.owns_mouse())
            || self.mesh.as_ref().is_some_and(|state| state.guards_other_mouse())
            || self.rules.iter().any(|node| node.display != Display::None)
            || self.resize.as_ref().is_some_and(|state| state.owns_mouse())
            || self.studio.as_ref().is_some_and(|state| state.modal_open)
            || self.dock.as_ref().is_some_and(|state| state.owned_this_frame)
    }

    pub(crate) fn scene_press(&self) -> bool {
        self.scene_drag.as_ref().is_some_and(|drag| drag.press.is_some())
    }
}

#[derive(SystemParam)]
pub(crate) struct FileInput<'w> {
    manager: Option<Res<'w, ui::file_manager::FileManagerState>>,
    keys: Option<Res<'w, ButtonInput<KeyCode>>>,
}

impl FileInput<'_> {
    pub(crate) fn owns_keys(&self) -> bool {
        self.manager.as_ref().is_some_and(|manager| manager.owns_keyboard())
            && self.keys.as_ref().is_some_and(|keys| keys.get_pressed().next().is_some()
                || keys.get_just_released().next().is_some())
    }
}
