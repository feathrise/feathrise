//! 将唯一动画预览容器挂到场景中的一个引用，退出时归还它原来的显示状态。

use super::{AnimationEditorState, AssetPreviewState, AssetPreviewWorkspace, DocumentState};
use crate::{
    authoring::EditorAuthoringSession,
    resources::SceneEditorState,
    ui::{
        placement_water::PlacementInstanceIndex,
        scene_context_menu::{SceneObjectKey, SceneObjectTarget},
        vegetation_preset_editor::{PresetWorkspaceTab, VegetationPresetEditorState},
    },
};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_animation_model::{media::SceneAnimationTarget, resources::BindingState};
use feathrise_scene::ScenePlacementInstance;
use feathrise_scene_content::SceneId;

#[derive(SystemParam)]
pub(super) struct Roots<'w, 's> {
    index: Option<Res<'w, PlacementInstanceIndex>>,
    instances: Query<'w, 's, (Entity, &'static ScenePlacementInstance)>,
    poses: Query<'w, 's, (&'static GlobalTransform, Option<&'static Visibility>)>,
}

impl Roots<'_, '_> {
    fn placement(&self, session: &EditorAuthoringSession, scene: &SceneId, id: &str, path: &str,
        current: Option<Entity>) -> Option<(Entity, Mat4)> {
        // 选择和动画都认领同一活动根，作者预览优先，多重活动实例不允许任选其一。
        let (entity, _) = crate::viewport::resolve_active_root(scene, id, session,
            self.index.as_deref()?, &self.instances).ok()??;
        let (_, instance) = self.instances.get(entity).ok()?;
        let (transform, visibility) = self.poses.get(entity).ok()?;
        if instance.asset_path() != path || visibility == Some(&Visibility::Hidden) && current != Some(entity) {
            return None;
        }
        let matrix = transform.to_matrix();
        (matrix.is_finite() && matrix.determinant().abs() > 0.).then_some((entity, matrix))
    }

    pub(super) fn target(&self, target: &SceneObjectTarget, path: &str, session: &EditorAuthoringSession,
        documents: &DocumentState, current: Option<Entity>) -> Option<SceneAnimationTarget> {
        let (SceneObjectKey::SourceGlbAnimation { index, id, .. } | SceneObjectKey::SourceGlbData { index, id, .. }
            | SceneObjectKey::Placement { index, id, .. }) = &target.key else { return None; };
        let (root, world) = self.placement(session, &target.scene_id, id, path, current)?;
        Some(SceneAnimationTarget {
            id: 0, asset_root: documents.asset_root().to_owned(), scene: target.scene_id.clone(),
            index: *index, instance: id.clone(), path: path.to_owned(), root, world,
            layer: crate::viewport::SCENE_EDITOR_BRUSH_RENDER_LAYER,
        })
    }
}

pub(super) fn release(media: &mut AssetPreviewWorkspace, animation: &mut AnimationEditorState) {
    let Some(target) = media.scene_animation.take() else { return; };
    if animation.directory_pick.as_ref().is_some_and(|pick| pick.tab == target.id) {
        animation.cancel_directory_pick();
    }
    animation.exit_animation_edit();
    animation.playing = false;
    animation.source_revision = animation.source_revision.wrapping_add(1).max(1);
    animation.changed();
}

pub(super) fn maintain(
    mut media: ResMut<AssetPreviewWorkspace>, mut animation: ResMut<AnimationEditorState>,
    editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>,
    workspace: Res<VegetationPresetEditorState>, documents: Res<DocumentState>, roots: Roots,
) {
    let Some(target) = media.scene_animation.as_ref() else { return; };
    let current = workspace.active_tab == PresetWorkspaceTab::Scene && editor.open && !editor.close_requested
        && !editor.scene_transition_in_progress && editor.pending_scene_transition.is_none()
        && editor.selected_scene_id.as_ref() == Some(&target.scene) && documents.asset_root() == target.asset_root
        && session.draft.as_ref().is_some_and(|draft| draft.scene_id == target.scene
            && draft.placements.placements.get(target.index).is_some_and(|item| item.id == target.instance
                && item.asset_path == target.path && !item.editor.hidden)
            && draft.source_glb_edits.version(&target.path).is_none())
        && (animation.directory_pick.as_ref().is_some_and(|pick| pick.tab == target.id)
            || animation.timeline_shown() && animation.active.as_deref() == Some(target.asset_root.join(&target.path).as_path()));
    let Some((root, world)) = current.then(|| roots.placement(&session, &target.scene, &target.instance,
        &target.path, Some(target.root))).flatten() else {
        release(&mut media, &mut animation);
        return;
    };
    // 保存与热重载可能更换实体。仅更新同一个稳定摆放的绑定，不能丢失源文件草稿和播放头。
    if target.root != root || target.world != world {
        let target = media.scene_animation.as_mut().unwrap();
        target.root = root;
        target.world = world;
        animation.model_binding_revision = animation.model_binding_revision.wrapping_add(1);
        animation.changed();
    }
}

/// 完整动画容器接手的一件原模型。其余同源实例、绑定等待与退役空档仍显示原件。
#[derive(SystemParam)]
pub(crate) struct AnimatedPlacement<'w> {
    media: Option<Res<'w, AssetPreviewWorkspace>>,
    binding: Option<Res<'w, BindingState>>,
    preview: Option<Res<'w, AssetPreviewState>>,
    animation: Option<Res<'w, AnimationEditorState>>,
    runtime: Option<Res<'w, super::AnimationPreviewRuntime>>,
}

impl AnimatedPlacement<'_> {
    pub(crate) fn selected_joint(&self, scene: &SceneId, instance: &str) -> Option<&str> {
        let target = self.media.as_ref()?.scene_animation.as_ref()?;
        if &target.scene != scene || target.instance != instance { return None; }
        let session = self.animation.as_ref()?.current()?;
        let node = session.selected_node.filter(|node| session.metadata.joints.contains(node))?;
        Some(&session.document.nodes.get(node)?.name)
    }

    pub(crate) fn displayed_bank(&self, original: Entity) -> Option<&feathrise_editor_animation_model::types::ModelBank> {
        if self.replaced_root()? != original { return None; }
        self.binding.as_ref()?.banks.get(self.runtime.as_ref()?.front)
    }

    pub(crate) fn replaced_root(&self) -> Option<Entity> {
        let target = self.media.as_ref()?.scene_animation.as_ref()?;
        let binding = self.binding.as_ref()?;
        let id = binding.identity.as_ref()?;
        (binding.active && binding.embedded() && self.preview.as_ref()?.selected_tab == Some(target.id)
            && id.revision == self.animation.as_ref()?.source_revision() && id.model == target.path)
            .then_some(target.root)
    }
}
