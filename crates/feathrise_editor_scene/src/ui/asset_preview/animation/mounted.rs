//! 把当前模型文档挂到场景中的一个引用，退出时归还原件的显示状态。

use super::{AnimationEditorState, AssetPreviewState, AssetPreviewWorkspace, DocumentState};
use feathrise_editor_core::{PresetWorkspaceTab, PresetWorkspaceState};
use crate::{
    authoring::EditorAuthoringSession,
    resources::SceneEditorState,
    ui::{
        placement_instances::PlacementInstanceIndex,
        sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
        scene_context_menu::{SceneObjectKey, SceneObjectTarget},
    },
};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_animation_model::{media::SceneAnimationTarget, resources::BindingState};
use feathrise_scene::ScenePlacementInstance;
use feathrise_scene_content::SceneId;

#[derive(SystemParam)]
pub(super) struct Roots<'w, 's> {
    browser: Option<Res<'w, crate::ui::gltf_browser::EditorGltfBrowserState>>,
    index: Option<Res<'w, PlacementInstanceIndex>>,
    instances: Query<'w, 's, (Entity, &'static ScenePlacementInstance)>,
    poses: Query<'w, 's, (&'static GlobalTransform, Option<&'static Visibility>)>,
}

impl Roots<'_, '_> {
    fn still_present(&self, session: &EditorAuthoringSession, target: &SceneAnimationTarget) -> bool {
        let Some(draft) = session.draft.as_ref() else { return false; };
        if draft.scene_id != target.scene || draft.source_glb_edits.version(&target.path).is_some() { return false; }
        let records = &draft.placements.placements;
        let mut record = records.get(target.index);
        if record.is_none_or(|item| item.id != target.instance) {
            // 删除别的摆放可能把末项交换到空位。树索引重建期间按删除票据判断，不扫描整份场景。
            let Some(browser) = self.browser.as_ref() else { return false; };
            let revision = session.placement_structure_revision;
            if !browser.placement_index_ready(revision) {
                return !session.placement_deletions.contains(&target.instance);
            }
            record = browser.placement_record_index(&target.instance, revision).and_then(|index| records.get(index));
        }
        record.is_some_and(|item| item.id == target.instance && item.asset_path == target.path && !item.editor.hidden)
    }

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
        documents: &DocumentState, current: Option<Entity>, model_tool: bool) -> Option<SceneAnimationTarget> {
        let (SceneObjectKey::SourceGlbAnimation { index, id, .. } | SceneObjectKey::SourceGlbData { index, id, .. }
            | SceneObjectKey::Placement { index, id, .. }) = &target.key else { return None; };
        let (root, world) = self.placement(session, &target.scene_id, id, path, current)?;
        Some(SceneAnimationTarget {
            id: 0, asset_root: documents.asset_root().to_owned(), scene: target.scene_id.clone(),
            index: *index, instance: id.clone(), path: path.to_owned(), root, world,
            layer: crate::viewport::SCENE_EDITOR_BRUSH_RENDER_LAYER, model_tool,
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

#[derive(SystemParam)]
pub(super) struct ModelTools<'w> {
    preview: Option<Res<'w, AssetPreviewState>>,
    reveal: Option<Res<'w, crate::ui::gltf_browser::TreeReveal>>,
    mesh: Option<Res<'w, crate::authoring::mesh_edit::MeshEditState>>,
    weights: Option<Res<'w, super::super::weights::WeightEditor>>,
    rig: Option<Res<'w, super::super::rigging::RiggingState>>,
    sidebar: Option<ResMut<'w, SceneEditorSidebarState>>,
}

impl ModelTools<'_> {
    fn active(&self, tab: u64) -> bool {
        if self.reveal.as_ref().is_some_and(|reveal| reveal.opening_tool(tab)) { return true; }
        let Some(preview) = self.preview.as_deref().filter(|preview| preview.selected_tab == Some(tab)) else { return false; };
        self.mesh.as_ref().is_some_and(|mesh| mesh.active() || mesh.request.is_some())
            || self.weights.as_ref().is_some_and(|weights| weights.mounted_tool(preview))
            || self.rig.as_ref().is_some_and(|rig| rig.mounted_tool(preview))
    }
}

pub(super) fn maintain(
    mut media: ResMut<AssetPreviewWorkspace>, mut animation: ResMut<AnimationEditorState>,
    mut editor: ResMut<SceneEditorState>, session: Res<EditorAuthoringSession>,
    workspace: Res<PresetWorkspaceState>, documents: Res<DocumentState>, roots: Roots, mut tools: ModelTools,
) {
    let Some(target) = media.scene_animation.as_ref() else { return; };
    let same_document = animation.active.as_ref().is_some_and(|path|
        path.strip_prefix(&target.asset_root).is_ok_and(|relative| relative == std::path::Path::new(&target.path)));
    // 这里早于网格输入执行。松手后若提前卸载，原画布将无法再核对落点和接收文件回执。
    let leaving = editor.close_requested || editor.pending_scene_transition.is_some();
    let confirming = || {
        let (Some(mesh), Some(preview), Some(author)) = (tools.mesh.as_deref(), tools.preview.as_deref(), animation.current())
            else { return false; };
        mesh.confirming() && mesh.viewport_host() == Some(crate::viewport::components::ViewportHost::Scene)
            && super::super::documents::mesh_owns_document(mesh, &documents, &media, workspace.active_tab, preview, author)
    };
    let current = workspace.active_tab == PresetWorkspaceTab::Scene && editor.open && !editor.scene_transition_in_progress
        && editor.selected_scene_id.as_ref() == Some(&target.scene) && documents.asset_root() == target.asset_root
        && (!leaving || target.model_tool && same_document && confirming())
        && roots.still_present(&session, target)
        && if target.model_tool {
            // 形态键提交和退出网格都可能先归还输入。让当前文档收到异步回执，再交还场景快捷键。
            tools.active(target.id) || same_document && (animation.busy()
                || editor.selected_asset.as_ref() == Some(&target.path)
                    && tools.sidebar.as_ref().is_some_and(|sidebar| sidebar.right == EditorRightSidebarTab::Assets)
                    && animation.current().is_some_and(|session| session.dirty()))
        } else {
            animation.directory_pick.as_ref().is_some_and(|pick| pick.tab == target.id)
                || animation.timeline_shown() && same_document
        };
    let Some((root, world)) = current.then(|| roots.placement(&session, &target.scene, &target.instance,
        &target.path, Some(target.root))).flatten()
        .filter(|(root, world)| !leaving || *root == target.root && *world == target.world) else {
        if target.model_tool && workspace.active_tab == PresetWorkspaceTab::Scene {
            if let Some(sidebar) = tools.sidebar.as_mut().filter(|sidebar| sidebar.right == EditorRightSidebarTab::Assets) {
                sidebar.reveal_scene_properties();
            }
            if editor.status == super::source_scene::SOURCE_EDIT_STATUS { editor.status.clear(); }
        }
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

#[test]
fn mesh_close_waits_only_for_the_original_mounted_document() {
    use crate::authoring::mesh_edit::MeshEditState;
    use bevy::ecs::system::RunSystemOnce;
    use feathrise_editor_animation_model::{data::AnimationDocument, media::AssetPreviewModelSession, resources::Session};

    let path = "skinned_rig.glb";
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../feathrise_editor_animation/tests/fixtures/animation_preview").join(path);
    let session = Session::new(AnimationDocument::load(&fixture).unwrap());
    let source = session.document.source_path().to_owned();
    let directory = source.parent().unwrap().to_owned();
    let (mut app, root, node) = crate::viewport::placement_move::interaction_tests::app();
    let world = app.world_mut();
    let mut author = world.resource_mut::<EditorAuthoringSession>();
    let draft = author.draft.as_mut().unwrap();
    let record = &mut draft.placements.placements[0];
    record.asset_path = path.into();
    let mount = SceneAnimationTarget { id: 1, path: path.into(), scene: draft.scene_id.clone(),
        asset_root: directory.clone(), instance: record.id.clone(), index: 0, root, world: Mat4::IDENTITY,
        layer: 0, model_tool: true };
    let instance = ScenePlacementInstance::new(&draft.scene_id, record);
    world.entity_mut(root).insert((instance, GlobalTransform::IDENTITY));
    world.init_resource::<DocumentState>();
    world.resource_mut::<DocumentState>().set_asset_root_for_tests(directory);
    world.resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::Scene;
    world.insert_resource(AssetPreviewWorkspace { scene_animation: Some(mount), ..default() });
    world.insert_resource(AssetPreviewState { selected_tab: Some(1), selected_path: Some(path.into()),
        scene_animation_tab: Some(1), scene_tool_layer: Some(0),
        model: Some(AssetPreviewModelSession::new(1, default())), ..default() });
    let mut mesh = MeshEditState::default();
    mesh.set_model_target_for_test(session.document.clone(), root, 0, node, Mat4::IDENTITY);
    mesh.start_mounted_commit_for_test();
    world.insert_resource(mesh);
    let mut animation = AnimationEditorState::default();
    animation.active = Some(source.clone());
    animation.sessions.insert(source, session);
    world.insert_resource(animation);
    world.resource_mut::<SceneEditorState>().request_close();
    world.run_system_once(maintain).unwrap();
    assert!(world.resource::<AssetPreviewWorkspace>().scene_tool_active());
    let mut editor = world.resource_mut::<SceneEditorState>();
    editor.cancel_close_request("改为切换场景");
    editor.queue_scene_transition(SceneId::parse("NEXT").unwrap(), "等待切换");
    world.run_system_once(maintain).unwrap();
    assert!(world.resource::<AssetPreviewWorkspace>().scene_tool_active());
    let mut animation = world.resource_mut::<AnimationEditorState>();
    let session = animation.current_mut().unwrap();
    session.document = std::sync::Arc::new((*session.document).clone());
    world.run_system_once(maintain).unwrap();
    assert!(!world.resource::<AssetPreviewWorkspace>().scene_tool_active(), "同路径的新会话不能继承确认");
}

/// 仅替换工具或动画已经接管显示的原件。其余同源实例、绑定等待与退役空档仍显示原件。
#[derive(SystemParam)]
pub(crate) struct AnimatedPlacement<'w> {
    media: Option<Res<'w, AssetPreviewWorkspace>>,
    binding: Option<Res<'w, BindingState>>,
    preview: Option<Res<'w, AssetPreviewState>>,
    animation: Option<Res<'w, AnimationEditorState>>,
    runtime: Option<Res<'w, super::AnimationPreviewRuntime>>,
}

impl AnimatedPlacement<'_> {
    pub(crate) fn temporary_pose_owner(&self, scene: &SceneId) -> Option<&str> {
        let target = self.media.as_ref()?.scene_animation.as_ref()?;
        (!target.model_tool && &target.scene == scene && self.animation.as_ref()?.current()?.pose.is_some())
            .then_some(target.instance.as_str())
    }

    pub(crate) fn selected_joint(&self, scene: &SceneId, instance: &str) -> Option<&str> {
        let target = self.media.as_ref()?.scene_animation.as_ref()?;
        if target.model_tool || &target.scene != scene || target.instance != instance { return None; }
        let session = self.animation.as_ref()?.current()?;
        let node = session.selected_node.filter(|node| session.metadata.joints.contains(node))?;
        Some(&session.document.nodes.get(node)?.name)
    }

    pub(crate) fn displayed_bank(&self, original: Entity) -> Option<&feathrise_editor_animation_model::types::ModelBank> {
        if self.media.as_ref()?.scene_tool_active() || self.replaced_root()? != original { return None; }
        self.binding.as_ref()?.banks.get(self.runtime.as_ref()?.front)
    }

    pub(crate) fn replaced_root(&self) -> Option<Entity> {
        let target = self.media.as_ref()?.scene_animation.as_ref()?;
        if target.model_tool {
            let preview = self.preview.as_ref()?;
            return (preview.scene_tool_active() && preview.selected_tab == Some(target.id)
                && matches!(preview.content, super::super::types::AssetPreviewContent::Model {
                    phase: super::super::types::AssetPreviewPhase::Ready, ..
                })).then_some(target.root);
        }
        let binding = self.binding.as_ref()?;
        let id = binding.identity.as_ref()?;
        (binding.active && binding.embedded() && self.preview.as_ref()?.selected_tab == Some(target.id)
            && id.revision == self.animation.as_ref()?.source_revision() && id.model == target.path)
            .then_some(target.root)
    }
}
