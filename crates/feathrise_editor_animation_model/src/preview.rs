//! 已发布姿态、当前展示容器和双缓冲身份；蒙皮问题帧在原资源上同步冻结。

use bevy::{prelude::*, tasks::Task, world_serialization::WorldAsset};
use std::{path::{Path, PathBuf}, sync::{Arc, Weak}};
use super::{data::{AnimationDocument, PreviewJoint}, gizmo::GizmoCamera, media::{AssetPreviewState, AssetPreviewModelBounds},
    resources::{AnimationEditorState, BindingState, Session, WeightFrame}, types::{BindingIdentity, PoseDraft}};

impl AnimationEditorState {
    /// 独立模型关闭时间轴后显示静置网格。文件栏小预览和纯动作文件仍可直接预览动作。
    pub fn preview_requested(&self, preview: &AssetPreviewState) -> bool {
        // 只暂停画布上的姿态和骨架投影。关闭材质预览后仍用原片段和播放头。
        if preview.model.as_ref().is_some_and(|model| matches!(model.target, super::media::AssetPreviewModelTarget::Material(_))) {
            return false;
        }
        self.visible() && (self.timeline_shown() || preview.selected_tab.is_none()
            || preview.model.as_ref().is_none_or(|model| model.scene_mesh_count == 0))
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct SourceIdentity {
    pub path: PathBuf,
    pub revision: u64,
    pub scene: Entity,
}

pub use feathrise_scene_content::SceneMotionMaterialSample;

/// 连续播放才继承上个已发布姿态的弹簧状态。临时姿势、跳帧和换片不共享速度。
#[derive(Default)]
pub struct RigFrame {
    /// 同一采样任务和同一发布代次内的只读参照。相机重投不能从当前播放头重建另一帧。
    pub reference: Option<Box<Pose>>,
    pub reference_spacing: f32,
    pub missed: Vec<usize>,
    pub root: Mat4,
    /// 组合草稿与源动作共用片段编号，离开试播后不能拿上一帧组合姿态开始编辑。
    pub mix: bool,
    /// 原地版与带运动版可共用文档、片段与播放头，仍需核对实际发布的临时曲线。
    pub trial_clip: Weak<super::data::Clip>,
    pub dynamics: crate::rig::RigState,
    pub controllers: std::collections::HashSet<usize>,
    pub error: Option<String>,
}

pub struct Pose {
    pub rig: RigFrame,
    /// 仅保留精确文档的弱身份；旧完整画面可以继续显示，但不能按新文档或动作开始编辑。
    pub document: Weak<AnimationDocument>,
    pub clip: usize,
    pub draft: Option<PoseDraft>,
    pub time: f32,
    pub local: Vec<Transform>,
    /// 源节点的形态键权重与 TRS 同帧发布，预览不改写模型顶点。
    pub morph_weights: std::collections::HashMap<usize, Vec<f32>>,
    /// 仅记录片段中有材质键的节点。实际图元和材质句柄由当前预览容器解析。
    pub materials: std::collections::BTreeMap<usize, SceneMotionMaterialSample>,
    /// 同一份采样同时保留来源索引和目标索引，直接供隐藏容器和目标骨架使用。
    pub model_local: Option<Vec<crate::retarget::sdk::JointPose>>,
    pub world: Vec<Mat4>,
    /// 外部动作按目标 GLB 节点编号合成的世界矩阵；源 Pose.world 仍属于动作文件。
    pub model_world: Option<Vec<Mat4>>,
    pub skeleton: Arc<[PreviewJoint]>,
    pub bounds: AssetPreviewModelBounds,
}

/// 已确认权重笔画的动作身份随原文档事务传递，不持有旧姿态的大数组。
pub struct WeightPoseTicket {
    pub frame: WeightFrame,
    pub root: Entity,
    pub pose: Weak<Pose>,
    pub model: String,
    pub binding: BindingIdentity,
    pub scene: Handle<WorldAsset>,
}

impl WeightPoseTicket {
    pub fn current(&self, editor: &AnimationEditorState, runtime: &PreviewRuntime, binding: &BindingState) -> bool {
        binding.identity.as_ref() == Some(&self.binding) && binding.handle.as_ref() == Some(&self.scene)
            && runtime.weight_pose_matches(editor, binding, &self.model, self.frame, self.root, &self.pose)
    }
}

impl Pose {
    /// 在相机水平轴上按实际体型并排。分栏只影响骨架绘制和显式取景，拾取、蒙皮与烘焙沿用原坐标。
    pub fn reference_layer(&self, camera: GizmoCamera) -> Option<(&Pose, Vec3)> {
        let source = self.rig.reference.as_deref()?;
        let edge = |x| camera.unproject(Vec3::new(x, 0., f32::EPSILON));
        let left = (edge(-1.)? - edge(1.)?).try_normalize()?;
        Some((source, left * self.rig.reference_spacing))
    }

    /// “查看全图”同时保留静态模型、已移动的关节和只读参照，不扫描节点或重算姿势。
    pub fn framing_bounds(&self, model: AssetPreviewModelBounds, camera: GizmoCamera) -> AssetPreviewModelBounds {
        let mut minimum = model.minimum.min(self.bounds.minimum);
        let mut maximum = model.maximum.max(self.bounds.maximum);
        if let Some((source, shift)) = self.reference_layer(camera) {
            minimum = minimum.min(source.bounds.minimum + shift);
            maximum = maximum.max(source.bounds.maximum + shift);
        }
        AssetPreviewModelBounds { minimum, maximum }
    }

    /// 内嵌动作与外部重定向均按模型节点编号提供目标世界姿态。
    pub fn model_matrices(&self, embedded: bool) -> Option<&[Mat4]> {
        if embedded { Some(&self.world) } else { self.model_world.as_deref() }
    }

    pub fn matches_session(&self, session: &Session) -> bool {
        self.clip == session.clip
            && std::ptr::eq(self.document.as_ptr(), Arc::as_ptr(&session.document))
    }

    pub fn can_start_edit(&self, editor: &AnimationEditorState) -> bool {
        if editor.quality_preview.is_some() { return false; }
        !self.rig.mix && editor.mix_preview().is_none() && editor.current().is_some_and(|session| {
            self.matches_session(session)
                && self.draft == session.pose
                // 播放中从实际显示帧起手；暂停定位或还原姿势后必须等当前完整结果，不能跳回旧帧。
                && (editor.playing || self.time == session.position)
        })
    }

    pub fn can_draw_tools(&self, editor: &AnimationEditorState, dragging: bool) -> bool {
        editor.current().is_some_and(|session| self.matches_session(session))
            && (dragging || self.can_start_edit(editor))
    }
}

pub struct PendingPose {
    pub identity: Option<SourceIdentity>,
    pub revision: u64,
    pub binding_revision: u64,
    pub clip: usize,
    pub time: u32,
    pub view_only: bool,
    pub task: Task<Result<Option<PreparedPose>, String>>,
}

#[derive(Clone, Copy, PartialEq)]
pub struct OnionSkin {
    pub seconds: f32,
    pub root: Mat4,
}

#[derive(Clone, Copy, PartialEq)]
pub struct SkeletonView {
    pub camera: GizmoCamera,
    pub selected: Option<usize>,
    /// 同一姿势可以只重投视图。帧距、帧率或场景实例变化后，旧重影不能认领新的骨架层。
    pub onion: Option<OnionSkin>,
}

impl SkeletonView {
    pub fn same_overlay(self, other: Self) -> bool {
        self.selected == other.selected && self.onion == other.onion
    }
}

pub struct SkeletonFrame {
    /// 仅当本帧选中骨确实投影出高亮线时才记录，其他骨骼不能代替目标作预览回执。
    pub highlighted: Option<usize>,
    pub view: SkeletonView,
    /// 按关节预算分批登记，每批包含普通与高亮两组线带。
    pub batches: std::collections::VecDeque<[GizmoAsset; 2]>,
}

pub struct PreparedPose {
    pub pose: Arc<Pose>,
    pub skeleton: Option<SkeletonFrame>,
}

#[derive(Default)]
pub struct RetiredData {
    pub poses: Vec<Arc<Pose>>,
    pub skeletons: Vec<SkeletonFrame>,
}

/// 宿主附加骨架只约束同一候选姿态、绑定代与隐藏容器，不持有旧姿态的强引用。
pub struct PoseDependency {
    pub pose: Weak<Pose>,
    pub binding_revision: u64,
    pub root: Entity,
    pub ready: bool,
}

impl RetiredData {
    pub fn occupied(&self) -> bool {
        !self.poses.is_empty() || !self.skeletons.is_empty()
    }
}

#[derive(Resource, Default)]
pub struct PreviewRuntime {
    pub binding_revision: u64,
    pub identity: Option<SourceIdentity>,
    pub pending: Option<PendingPose>,
    pub pose: Option<Arc<Pose>>,
    pub published_pose: Option<Arc<Pose>>,
    pub applied: Option<(u64, usize, u32)>,
    pub candidate_skeleton: Option<SkeletonFrame>,
    pub dependent_skeleton: Option<PoseDependency>,
    pub published_skeleton_view: Option<SkeletonView>,
    pub front: usize,
    pub applying: bool,
    pub cursor: usize,
    pub published_bounds: Option<AssetPreviewModelBounds>,
    pub using_retarget_bounds: bool,
    /// 只恢复本系统确实隐藏过的中央 Scene0，单体预览仍由原目标系统控制。
    pub in_place_hidden_scene: Option<Entity>,
    pub complete: bool,
    pub retired: RetiredData,
}

impl PreviewRuntime {
    /// 采集、后台编码与历史发布共同核对同一已显示帧，不能只比较时间数值。
    pub fn weight_pose_matches(&self, editor: &AnimationEditorState, binding: &BindingState,
        path: &str, frame: WeightFrame, root: Entity, pose: &Weak<Pose>) -> bool {
        editor.matches_weight_frame(frame)
            && self.displayed_weight_frame(editor, binding, path) == Some((frame, root))
            && self.published_pose.as_ref().is_some_and(|current| std::ptr::eq(Arc::as_ptr(current), pose.as_ptr()))
    }

    pub fn dependent_skeleton_ready(&self, binding: &BindingState) -> bool {
        let Some(dependency) = &self.dependent_skeleton else { return true };
        let matches = self.pose.as_ref().is_some_and(|pose| std::ptr::eq(Arc::as_ptr(pose), dependency.pose.as_ptr()))
            && binding.revision == dependency.binding_revision
            && binding.banks[1 - self.front].root == Some(dependency.root);
        !matches || dependency.ready
    }

    pub fn discard_candidate_skeleton(&mut self) {
        // 换源或隐藏时，剩余未登记的线带随原单槽任务释放。
        self.retired.skeletons.extend(self.candidate_skeleton.take());
    }

    /// 属性入口和画布点击均以已发布的模型帧为准。相同模型路径也可能已经收到新的绑定请求。
    pub fn displayed_weight_frame(
        &self,
        editor: &AnimationEditorState,
        binding: &BindingState,
        path: &str,
    ) -> Option<(WeightFrame, Entity)> {
        let time = self.published_weight_time(editor)?;
        if self.published_pose.as_ref()?.rig.mix || editor.mix_preview().is_some() || editor.quality_preview.is_some() {
            return None;
        }
        let identity = binding.identity.as_ref()?;
        if editor.source() != Some(identity.source.as_path())
            || identity.revision != editor.source_revision() || identity.request != editor.model_binding_revision
            || !editor.playing && editor.position() != time
        {
            return None;
        }
        Some((editor.weight_frame(time)?, self.weight_frame_root(binding, path)?))
    }

    /// 冻结正在显示的帧。隐藏容器未写完的姿态和骨架不能沿用冻结后的时间戳。
    pub fn freeze_weight_frame(
        &mut self,
        editor: &mut AnimationEditorState,
        binding: &BindingState,
        path: &str,
    ) -> Option<(WeightFrame, Entity)> {
        let (frame, root) = self.displayed_weight_frame(editor, binding, path)?;
        editor.pause_weight_comparison(Some(frame.time));
        if let Some(published) = &self.published_pose
            && self.pose.as_ref().is_none_or(|pose| !Arc::ptr_eq(pose, published))
        {
            self.retired.poses.extend(self.pose.replace(published.clone()));
            self.discard_candidate_skeleton();
        }
        self.applying = false;
        self.applied = Some((editor.revision(), editor.active_clip(), pose_request_time(editor)));
        Some((frame, root))
    }

    pub fn weight_frame_root(
        &self, binding: &BindingState, path: &str,
    ) -> Option<Entity> {
        if self.in_place_hidden_scene.is_some()
            && binding.active
            && binding.ready()
            && self.binding_revision == binding.revision
            && binding.identity.as_ref().is_some_and(|identity|
                (identity.retarget || binding.embedded()) && identity.model == path)
        {
            binding.banks[self.front].root
        } else {
            None
        }
    }

    /// 权重对照冻结已显示的姿态。时间轴的请求帧可能还在后台采样或填充另一套容器。
    pub fn published_weight_time(
        &self,
        editor: &AnimationEditorState,
    ) -> Option<f32> {
        let pose = self.published_pose.as_ref()?;
        let session = editor.current()?;
        (editor.visible()
            && (!(editor.in_place_rig_preview() || editor.embedded_motion)
                || self.in_place_hidden_scene.is_some())
            && pose.matches_session(session)
            && pose.draft == session.pose)
            .then_some(pose.time)
    }

    /// 播放推进和属性栏都只认领活动模型完整文档上已发布的姿态。动作文件可以与模型不同。
    pub fn model_pose_published(&self, editor: &AnimationEditorState, preview: &AssetPreviewState, binding: &BindingState) -> bool {
        let Some(shown) = editor.active.as_ref().and_then(|path| editor.sessions.get(path))
            .filter(|session| !session.source_changed)
            .and_then(|session| preview.displayed_model_document(&session.document))
        else { return false; };
        binding.ready() && binding.active && binding.handle.as_ref() == Some(&shown.scene)
            && binding.identity.as_ref().is_some_and(|identity| editor.source() == Some(identity.source.as_path())
                && editor.source_revision() == identity.revision && editor.model_binding_revision == identity.request
                && identity.target.as_ref().is_some_and(|target|
                    target.matches(&shown.document, shown.root, shown.generation) && target.scene == shown.scene))
            && self.in_place_hidden_scene == Some(shown.root) && self.rig_pose_published(editor)
    }

    pub fn rig_pose_published(&self, editor: &AnimationEditorState) -> bool {
        self.in_place_hidden_scene.is_some()
            && self.published_pose.as_ref().is_some_and(|pose|
                editor.mix_preview().map_or(!pose.rig.mix, |preview|
                    std::ptr::eq(pose.rig.trial_clip.as_ptr(), Arc::as_ptr(&preview.clip)))
                    && editor.current().is_some_and(|session| pose.matches_session(session)))
    }

    fn skeleton_ready(&self, source: &Path, scene: Entity) -> bool {
        self.complete
            && self.published_pose.is_some()
            && self
                .identity
                .as_ref()
                .is_some_and(|identity| identity.path == source && identity.scene == scene)
    }

    pub fn document_ready(
        &self,
        editor: &AnimationEditorState,
        preview: &AssetPreviewState,
    ) -> bool {
        editor.visible()
            && preview.model_document_visible()
            && preview.model.as_ref().is_some_and(|model|
                model.target == super::media::AssetPreviewModelTarget::Scene0)
            && (editor.mix_preview().is_some() || editor.active_document().is_some_and(|doc| !doc.clips.is_empty()))
            && editor
                .source()
                .zip(preview.scene_root())
                .is_some_and(|(source, scene)| {
                    preview
                        .selected_path
                        .as_ref()
                        .is_some_and(|path| source.ends_with(Path::new(path)))
                        && self.skeleton_ready(source, scene)
                })
    }
}

pub fn pose_request_time(editor: &AnimationEditorState) -> u32 {
    editor.position().to_bits().wrapping_add(editor.pose_revision as u32)
}
