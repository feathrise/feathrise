//! 时间轴固定所属场景和文件身份，共享文档在表单确认之前不允许写盘。
use super::DocumentState;
use bevy::{camera::visibility::RenderLayers, prelude::*};
use feathrise_editor_core::PresetWorkspaceTab;
use feathrise_scene_content::SceneId;
use std::sync::Arc;

pub mod components;
pub mod policy;
#[cfg(feature = "validation")]
pub mod validation;

pub fn is_path(path: &str) -> bool {
    path.len()
        .checked_sub(".cinematic.json".len())
        .and_then(|i| path.get(i..))
        .is_some_and(|s| s.eq_ignore_ascii_case(".cinematic.json"))
}

pub const FORM_NOTICE: &str = "演出表单有未应用的输入，请先新增、更新选中、应用设置或放弃输入";

pub use super::types::DocumentVersion as Identity;

/// 打开的演出跟随进入时的场景，文件会话仍由文档缓存按路径持有。
pub struct SceneCinematic {
    pub scene: SceneId,
    pub path: String,
}

pub fn in_scene(documents: &DocumentState) -> bool {
    !documents.in_center() && documents.cinematic.as_ref().is_some_and(|target|
        documents.active.as_deref() == Some(&target.path))
}

pub fn active(doc: &DocumentState) -> Option<Identity> {
    in_scene(doc).then(|| doc.current()).flatten().map(Identity::of)
}

/// 切换场景或离开场景页时，旧演出不再接管播放头和取景相机。
pub fn matches_scene(docs: &DocumentState, scene: Option<&SceneId>, tab: PresetWorkspaceTab) -> bool {
    tab == PresetWorkspaceTab::Scene && scene.is_some_and(|id|
        docs.cinematic.as_ref().is_some_and(|target| &target.scene == id))
}

#[derive(SystemSet, Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum CinematicStage {
    Bind,
    Preview,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Lane {
    #[default]
    Camera,
    Animation,
    Actor,
    Object,
    Dialogue,
}
impl Lane {
    pub fn index(self) -> usize {
        self as usize
    }
    pub fn label(self) -> &'static str {
        ["镜头", "场景动画", "角色", "物件", "对白"][self.index()]
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Kind {
    #[default]
    Pose,
    SceneAnimation,
    Clip,
    Subtitle,
    Yarn,
}

/// 场景动画作者保留实际姿态轨道；演出下拉菜单按序号分页，按稳定 ID 查名字。
pub trait SavedClips: Send + Sync {
    fn count(&self) -> usize;
    fn at(&self, index: usize) -> Option<(&str, &str)>;
    fn name(&self, id: &str) -> Option<&str>;
}

pub struct SavedMotion {
    pub scene: SceneId,
    pub source: Arc<()>,
    pub save_sequence: u64,
    pub clips: Arc<dyn SavedClips>,
}

/// 只借用已登记的当前场景、视口和片段索引，不复制场景或工程草稿。
#[derive(Resource, Default)]
pub struct SceneInputs {
    pub motion: Option<SavedMotion>,
    pub selected_placement_id: Option<String>,
    pub camera: Option<Entity>,
    pub revision: u64,
}

/// 分镜拍摄使用与场景和 GLB 相同的离屏相机，剔除作者辅助图层。
#[derive(Resource)]
pub struct StoryboardCamera {
    pub brush_layer: usize,
    pub spawn: fn(&mut Commands, &mut Assets<Image>, UVec2, RenderLayers, bool) -> (Entity, Handle<Image>),
}

/// 宿主只得到已校验文档的不可变原字节与当前时刻，嵌入工程按协议呈现真实游戏演员。
#[derive(Resource, Default)]
pub struct CinematicPreview {
    pub active: Option<CinematicPreviewFrame>,
    pub scene_overridden: bool,
    pub sample: Option<Arc<SceneSample>>,
}
pub struct CinematicPreviewFrame {
    pub bytes: Arc<Vec<u8>>,
    pub id: String,
    pub time: f32,
    pub playing: bool,
}

/// 演出插件在后台采样并按优先级排好动画。场景侧只负责查找摆放、写入并归还原姿态。
pub struct SceneSample {
    pub film: Arc<feathrise_cinematic::Cinematic>,
    pub time: f32,
    pub objects: Vec<ObjectPose>,
    pub animations: Vec<AnimationSample>,
}

pub struct ObjectPose {
    pub target: String,
    pub instance: Option<String>,
    pub transform: Transform,
}

pub struct AnimationSample {
    pub track: usize,
    pub elapsed: f64,
    pub activated_at: f32,
}
