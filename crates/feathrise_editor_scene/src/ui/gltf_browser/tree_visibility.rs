//! 根眼、对象独显与普通 GLB 的显示按钮使用同一命中和静默门，业务留在各作者来源。

use crate::ui::scene_context_menu::SceneObjectAccess;
use super::SceneTreeRootRow;
use crate::{
    SceneEditorSystemSet, authoring::EditorAuthoringSession,
    resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState},
    ui::{
        asset_preview::{AssetPreviewState, gltf_tree::{Slot, TreeView}, tree_eyes::AssetTreeEyes},
        scene_context_menu::{MenuContext, SceneContextMenuState, SceneObjectKey, SceneObjectRow, SceneObjectTarget},
        scene_layers::SceneLayerEyeTarget,
        scene_objects::{PlacementVisibilityAction, SceneObjectState, queue_scene_placement_visibility},
        scene_sidebar::{TreeRowToggle, TreeToggleControl},
    },
};
use bevy::{prelude::*, ui::InteractionDisabled};
use feathrise_editor_ui::{EditorButtonClick, UiInteraction};
use feathrise_scene_content::SceneId;
use std::collections::BTreeSet;

#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TreeEyeInput;

/// 同一次根眼或独显的图层意图，随摆放管理请求校验并采用。
pub(crate) struct SceneTreeEyeUpdate {
    pub target: SceneObjectTarget,
    pub layer: SceneLayerEyeTarget,
    pub suppressed: bool,
}

#[derive(Resource, Default)]
pub(crate) struct TreeEyePress {
    right_consumed: bool,
    suppressed_scenes: BTreeSet<SceneId>,
}

impl TreeEyePress {
    pub(crate) fn captured(&self) -> bool { self.right_consumed }

    pub(super) fn suppressed(&self, scene: &SceneId) -> bool { self.suppressed_scenes.contains(scene) }

    pub(crate) fn set_suppressed(&mut self, scene: &SceneId, suppressed: bool) {
        // 切换到另一场景进行显隐时，保留各场景独立的根眼恢复意图。
        if suppressed { self.suppressed_scenes.insert(scene.clone()); }
        else { self.suppressed_scenes.remove(scene); }
    }
}

pub(super) fn install(app: &mut App) {
    crate::ui::asset_preview::tree_eyes::install(app);
    app.init_resource::<TreeEyePress>().add_systems(Update, (
        input.in_set(TreeEyeInput).after(crate::ui::asset_context_menu::AssetMenuInput),
        batch.after(crate::ui::scene_context_menu::SceneMenuDispatch),
    ).in_set(SceneEditorSystemSet::Input));
}

fn batch(menu: Res<SceneContextMenuState>, view: TreeView, preview: Res<AssetPreviewState>, mut eyes: ResMut<AssetTreeEyes>) {
    use crate::ui::scene_context_menu::SceneMenuAction;
    let Some(((revision, _), selected, action)) = menu.asset_batch_ready.as_ref() else { return; };
    if view.revision() == *revision && matches!(action, SceneMenuAction::BatchShow | SceneMenuAction::BatchHide) {
        eyes.set_selection(&view, &preview, &selected.rows, *action == SceneMenuAction::BatchShow);
    }
}

fn input(
    mut context: ParamSet<(MenuContext, ResMut<SceneObjectState>)>,
    session: Res<EditorAuthoringSession>, mut editor: ResMut<SceneEditorState>,
    guard: Res<SceneEditorNumericScrubMouseGuard>, menu: Res<SceneContextMenuState>,
    mouse: Res<ButtonInput<MouseButton>>, mut eyes: ResMut<TreeEyePress>,
    (view, preview, mut asset_eyes): (TreeView, Res<AssetPreviewState>, ResMut<AssetTreeEyes>),
    buttons: Query<(&TreeToggleControl, &ChildOf, &Node, &UiInteraction, Ref<EditorButtonClick>),
        Without<InteractionDisabled>>,
    rows: Query<(Has<SceneTreeRootRow>, Option<&SceneObjectRow>, Option<&Slot>, &Node)>,
) {
    if eyes.right_consumed { eyes.right_consumed = false; }
    let right = mouse.just_pressed(MouseButton::Right);
    if guard.blocked() || menu.owns_mouse() { return; }
    let is_asset = view.path().is_some();
    if if is_asset { !context.p0().asset_enabled(&editor) } else { !context.p0().enabled(&editor) } { return; }
    let Some((root, target, slot)) = buttons.iter().find_map(|(control, parent, node, interaction, click)| {
        if control.0 != TreeRowToggle::Visibility || node.display == Display::None
            || !(right && *interaction == UiInteraction::Hovered || !right && click.is_changed() && click.is_clicked())
        {
            return None;
        }
        let (root, row, slot, node) = rows.get(parent.parent()).ok()?;
        (node.display != Display::None && (root || right || is_asset)).then_some((root, row, slot))
    }) else { return; };
    if is_asset {
        let Some((_, raw)) = slot.and_then(Slot::identity).filter(|(revision, _)| *revision == view.revision()) else { return; };
        if asset_eyes.apply(&view, &preview, (!root).then_some(raw), right) { eyes.right_consumed = right; }
        return;
    }
    let Some(target) = target.and_then(|row| row.0.as_ref()).filter(|target| target.current(&editor, &session)) else { return; };
    let hide = !right && !eyes.suppressed(&target.scene_id);
    let (placement, layer, suppressed) = if root {
        (PlacementVisibilityAction::All(hide), SceneLayerEyeTarget::All(hide), hide)
    } else {
        let (placement, layer) = match &target.key {
            SceneObjectKey::Placement { index, id, .. } =>
                (PlacementVisibilityAction::IsolatePlacement { index: *index, id: id.clone() }, SceneLayerEyeTarget::All(true)),
            SceneObjectKey::Group { .. } | SceneObjectKey::PlacementFolder { .. } =>
                (PlacementVisibilityAction::IsolateFolder(target.name.clone()), SceneLayerEyeTarget::All(true)),
            SceneObjectKey::Terrain { .. } | SceneObjectKey::AuthorCategory(_)
            | SceneObjectKey::Water { .. } | SceneObjectKey::Vegetation { .. } =>
                (PlacementVisibilityAction::All(true), SceneLayerEyeTarget::Isolate),
            _ => return,
        };
        (placement, layer, true)
    };
    eyes.right_consumed = right;
    let update = SceneTreeEyeUpdate { target: target.clone(), layer, suppressed };
    if let Err(error) = queue_scene_placement_visibility(&mut context.p1(), &session, placement, Some(update)) {
        editor.status = error;
    }
}
