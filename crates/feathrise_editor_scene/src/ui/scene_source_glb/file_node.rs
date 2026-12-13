//! 独立 GLB 的数据适配。属性控件与场景源节点共用，文件编辑只提交到当前标签已有的作者会话。

use super::spaces::{EditFrame, Space};
use crate::ui::{gltf_browser::EditorGltfBrowserState, scene_context_menu::{SceneObjectKey, SceneObjectTarget}};
use crate::{
    authoring::EditorAuthoringSession,
    resources::SceneEditorState,
    ui::asset_preview::{
        AnimationEditorState, AssetPreviewState, DocumentState,
        gltf_tree::{TreeItemBinding, TreeView}, structure_edits,
    },
};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_animation_model::{
    data::AnimationDocument, preview::PreviewRuntime,
    request::{DirectoryAnimationAction, GlbNodeTransform, SourceAnimationNode},
};
use std::sync::Arc;

#[derive(PartialEq)]
pub(super) struct SceneJoint {
    pub target: SceneObjectTarget,
    pub node: usize,
    pub path: String,
    pub local: Transform,
}

pub(super) struct FileNode {
    pub binding: TreeItemBinding,
    pub index: usize,
    pub document: Arc<AnimationDocument>,
    pub pose: Transform,
    pub frame: EditFrame,
    pub animation: Option<(usize, f32)>,
    pub editing: bool,
    pub enabled: bool,
    pub can_rename: bool,
    pub can_animate: bool,
    pub has_mesh: bool,
}

impl FileNode {
    pub fn name(&self) -> &str { &self.document.nodes[self.index].name }

    /// 文件同名、同节点号都不足以确认目标。切标签、撤销或移动播放头后取消旧控件的输入。
    pub fn same_target(&self, other: &Self) -> bool {
        self.binding == other.binding && self.index == other.index
            && Arc::ptr_eq(&self.document, &other.document) && self.animation == other.animation && self.editing == other.editing
    }

    pub fn pose_enabled(&self) -> bool {
        self.enabled && (self.animation.is_none() || self.editing)
    }

    fn animation_target(&self) -> SourceAnimationNode {
        let mut path = Vec::new();
        let mut parent = Some(self.index);
        while let Some(node) = parent.and_then(|index| self.document.nodes.get(index)) {
            path.push(node.name.clone());
            parent = node.parent;
        }
        path.reverse();
        SourceAnimationNode { index: self.index, path, mesh_index: None }
    }
}

#[derive(SystemParam)]
pub(super) struct FileContext<'w, 's> {
    tree: ParamSet<'w, 's, (TreeView<'w>, Option<ResMut<'w, AnimationEditorState>>)>,
    documents: Option<Res<'w, DocumentState>>,
    preview: Option<Res<'w, AssetPreviewState>>,
    browser: Option<Res<'w, EditorGltfBrowserState>>,
    runtime: Option<Res<'w, PreviewRuntime>>,
    globals: Query<'w, 's, &'static GlobalTransform>,
}

impl FileContext<'_, '_> {
    /// 等待姿势发布时仍由动画占用该引用，不能短暂把输入交给静置变换。
    pub(super) fn animates(&mut self, browser: &EditorGltfBrowserState) -> bool {
        self.tree.p0().scene_animation().is_some_and(|source|
            browser.selected_placement_id.as_ref() == Some(&source.instance))
    }

    /// 场景树使用已发布的这一行。静置关节仅查看，动画操作转到该源文件的同一骨骼。
    pub fn scene_joint(&mut self, editor: &SceneEditorState, browser: &EditorGltfBrowserState,
        author: &EditorAuthoringSession) -> Option<SceneJoint> {
        if !editor.open || editor.scene_transition_in_progress { return None; }
        if self.animates(browser) { return None; }
        let tree = self.tree.p0();
        let selection = tree.scene_file_selection()?;
        let file = browser.picked_file.as_ref()?;
        let node = file.source_joint()?;
        if !browser.is_current_file_item(selection.path.as_deref()?, selection.single_item()) { return None; }
        let path = editor.selected_asset.as_deref()?;
        let properties = selection.properties_for(self.documents.as_ref()?.asset_root(), path)?;
        let GlbNodeTransform::Trs(local) = properties.local? else { return None; };
        let draft = author.draft.as_ref()?;
        let id = browser.selected_placement_id.as_ref()?;
        let index = browser.placement_record_index(id, author.placement_structure_revision)?;
        let record = draft.placements.placements.get(index)?;
        if editor.selected_scene_id.as_ref() != Some(&draft.scene_id) || &record.id != id
            || record.asset_path != path || !record.asset_target.is_scene0() || path == draft.placements_path()
        { return None; }
        let target = SceneObjectTarget {
            scene_id: draft.scene_id.clone(), revision: author.revision,
            key: SceneObjectKey::SourceGlbData { index, id: id.clone(), file: file.clone() },
            name: properties.name.clone(), hidden: record.editor.hidden, locked: record.editor.locked, copyable: false,
        };
        Some(SceneJoint { target, node, path: path.into(), local })
    }

    pub fn snapshot(&mut self, editor: &SceneEditorState) -> Option<FileNode> {
        let (binding, index) = self.tree.p0().inspected_node(editor)?;
        let placement = if let Some(source) = self.tree.p0().scene_animation() {
            // 同一 GLB 的另一摆放仍使用自己的静置属性，不能把其输入写入正在编辑的片段。
            if self.browser.as_ref()?.selected_placement_id.as_ref() != Some(&source.instance) { return None; }
            Some(source.world)
        } else { None };
        let preview = self.preview.as_deref()?;
        let slot = self.tree.p1();
        let animation = slot.as_deref()?;
        let path = binding.asset_root.join(&binding.path);
        if animation.rig_preview.is_some() || animation.weight_rest_active()
            || animation.source() != Some(path.as_path()) || animation.source_write_reserved(&path)
        { return None; }
        let session = animation.current()?;
        let document = &session.document;
        if document.read_only || session.source_changed { return None; }
        let node = document.nodes.get(index)?;
        let can_animate = document.can_animate_node(index);
        let editing = animation.editing_animation();
        let showing_pose = editing || animation.timeline_shown() && animation.visible();
        let (pose, parent, ready) = if showing_pose {
            // 预览和编辑都显示视口实际采用的帧。切帧等待时保留该组控件，发布新姿态前禁止误写。
            let runtime = self.runtime.as_deref()?;
            let identity = runtime.identity.as_ref()?;
            if identity.path != path || identity.revision != animation.source_revision()
                || Some(identity.scene) != preview.scene_root() || !runtime.complete || !can_animate
            { return None; }
            let published = runtime.published_pose.as_ref().filter(|pose| pose.matches_session(session))?;
            // 属性栏沿用源文件坐标。父节点的已发布世界矩阵包含摆放，写回前先剥离一次。
            let parent = node.parent.map_or(Some(Mat4::IDENTITY), |i| {
                let parent = *published.world.get(i)?;
                Some(placement.map_or(parent, |root| root.inverse() * parent))
            })?;
            (*published.local.get(index)?, parent,
                published.can_start_edit(animation) && !animation.playing)
        } else {
            let (model, root) = preview.modeling_base()?;
            let parent = if let Some(parent) = node.parent {
                preview.modeling_base_document(document)?;
                let root = self.globals.get(root).ok()?.to_matrix();
                root.inverse() * self.globals.get(model.scene_nodes.get(&parent)?.entity).ok()?.to_matrix()
            } else { Mat4::IDENTITY };
            let pose = Transform { translation: Vec3::from_array(node.translation),
                rotation: Quat::from_array(node.rotation), scale: Vec3::from_array(node.scale) };
            (pose, parent, session.pose.is_none())
        };
        let frame = if session.metadata.joints.contains(&index) { EditFrame::joint() }
            else { EditFrame::new(Space::Glb, parent, None)? };
        let has_mesh = document.disk_mesh_index(index).is_some();
        Some(FileNode {
            binding, index, document: document.clone(), pose, frame, has_mesh, can_animate,
            animation: showing_pose.then_some((session.clip, session.position)),
            editing, can_rename: placement.is_none() && session.pose.is_none(),
            enabled: ready && !animation.busy() && !animation.owns_mouse() && animation.directory_pick.is_none(),
        })
    }

    pub fn submit(&mut self, target: &FileNode, editor: &mut SceneEditorState,
        session: &EditorAuthoringSession, edit: FileEdit) {
        let Some(current) = self.snapshot(editor) else { return; };
        if !target.same_target(&current) || !current.enabled || target.frame != current.frame || target.pose != current.pose {
            return;
        }
        let Some(documents) = self.documents.as_deref() else { return; };
        let mut slot = self.tree.p1();
        let Some(animation) = slot.as_deref_mut() else { return; };
        let binding = &target.binding;
        let index = target.index;
        if matches!(edit, FileEdit::OpenAnimation) {
            let source = binding.asset_root.join(&binding.path);
            if let Some(reason) = documents.file_writes.write_blocker(&source) {
                editor.status = reason.into();
                return;
            }
            // 预览已有明确的片段和帧位，属性按钮沿用时间轴的编辑入口，避免重新打开默认片段。
            if target.animation.is_some() {
                animation.enter_animation_edit();
                return;
            }
            animation.queue_directory_animation(binding.asset_root.clone(), source, binding.tab,
                DirectoryAnimationAction::Edit { clip: None, node: Some(target.animation_target()) });
            return;
        }
        if matches!(edit, FileEdit::Rename(_)) && !current.can_rename { return; }
        if target.animation.is_some() && !matches!(edit, FileEdit::Rename(_)) {
            if !target.editing { return; }
            if let FileEdit::Transform(pose) = edit {
                animation.edit_pose(index, target.pose, pose);
            }
            return;
        }
        let before = target.pose;
        let result = structure_edits::queue_from_if_changed(animation, binding, session, documents,
            &target.document, None, move |structure| match edit {
                FileEdit::Transform(pose) => structure_edits::set_node_pose(structure, index, before, pose),
                FileEdit::Rename(name) => structure.rename_node(index, &name).map(|_| true),
                FileEdit::Bake(pose) => structure.bake_mesh_transform(index, pose),
                FileEdit::OpenAnimation => unreachable!(),
            });
        editor.status = result.err().unwrap_or_else(|| "正在提交 GLB 节点修改".into());
    }
}

pub(super) enum FileEdit {
    Rename(String),
    Transform(Transform),
    Bake(Transform),
    OpenAnimation,
}

#[test]
fn file_node_properties_edit_the_current_frame_and_keep_other_temporary_channels() {
    use feathrise_editor_animation_model::{
        data::tests::test_document, resources::{PendingAction, Session}, types::{Command, PoseProperty},
    };
    let mut animation = AnimationEditorState::default();
    let path = std::path::PathBuf::from("fixture.glb");
    animation.active = Some(path.clone());
    animation.sessions.insert(path, Session::new(test_document()));
    assert!(animation.select_current_clip() && animation.enter_animation_edit());
    animation.auto_key = false;
    let session = animation.current_mut().unwrap();
    session.position = 0.25;
    let other = Transform::from_xyz(1., 2., 3.);
    session.set_pose(1, other, PoseProperty::Translation);
    let scaled = Transform::from_scale(Vec3::new(2., 3., 4.));
    animation.edit_pose(0, Transform::IDENTITY, scaled);
    assert!(animation.pending.is_none());
    let session = animation.current().unwrap();
    assert_eq!(session.selected_node, Some(0));
    let manual = session.pose.as_ref().unwrap().get(0).unwrap();
    assert!(manual.contains(PoseProperty::Scale) && !manual.contains(PoseProperty::Rotation));
    animation.auto_key = true;
    let rotated = scaled.with_rotation(Quat::from_rotation_y(0.5));
    animation.edit_pose(0, scaled, rotated);
    let Some(PendingAction::Command(Command::Pose { clip, time, draft })) = animation.pending else {
        panic!("开启自动插帧后应进入原姿势提交");
    };
    assert_eq!((clip, time), (0, 0.25));
    assert_eq!(draft.get(1).unwrap().transform, other);
    let node = draft.get(0).unwrap();
    assert_eq!(node.transform, rotated);
    assert!(node.contains(PoseProperty::Scale) && node.contains(PoseProperty::Rotation));
    assert!(!node.contains(PoseProperty::Translation));
}
