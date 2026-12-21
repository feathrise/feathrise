//! 活动场景渲染目标及按场景持有的视图。
use bevy::prelude::*;
use feathrise_scene_content::SceneId;

/// 独立离屏相机与世界覆盖范围。
#[derive(Resource, Debug)]
pub struct SceneEditorViewportState {
    /// 保持离屏纹理强引用；图像节点和相机目标之外由本资源明确拥有其生命周期。
    pub _image: Handle<Image>,
    /// 编辑器相机实体。
    pub camera: Entity,
    /// 轨道或正交视图中心的世界坐标，平移同时支持水平与垂直方向。
    pub center: Vec3,
    /// 当前场景三维包围盒中心；正交相机沿实际观察方向锚定裁剪深度。
    pub scene_center: Vec3,
    /// 当前场景三维包围盒半尺寸；投影到观察轴确定正交深度，不让水平范围抬高顶视相机。
    pub scene_half_extents: Vec3,
    /// 统一使用透视轨道距离；正交覆盖由同一FOV换算，切投影不改缩放。
    pub extent: f32,
    /// 两种投影共用的水平轨道角。
    pub yaw: f32,
    /// 两种投影共用的俯仰角。
    pub pitch: f32,
    /// 已采用取景的场景ID；缓存源视角必须使用此身份，不能误用已指向目标的目录选择。
    pub framed_scene_id: Option<SceneId>,
    /// RTT物理像素尺寸，供相机射线与导航速度换算。
    pub render_size: UVec2,
}

impl SceneEditorViewportState {
    /// 作者工具保留原数据入口，所有观察逻辑只消费同一公共快照。
    pub fn view(&self, orthographic: bool, shading: feathrise_editor_core::viewport::ViewportShading) -> feathrise_editor_core::viewport::ViewportView {
        feathrise_editor_core::viewport::ViewportView {
            center: self.center, extent: self.extent, yaw: self.yaw, pitch: self.pitch,
            orthographic, shading, scene_center: self.scene_center, scene_half_extents: self.scene_half_extents,
            profile: feathrise_editor_core::viewport::ViewportProfile::Scene,
            render_size: self.render_size,
        }
    }

    pub fn set_view(&mut self, view: feathrise_editor_core::viewport::ViewportView) {
        self.center = view.center;
        self.extent = view.extent;
        self.yaw = view.yaw;
        self.pitch = view.pitch;
        self.scene_center = view.scene_center;
        self.scene_half_extents = view.scene_half_extents;
    }
}

/// 同帧使用一份加载判定。切换期间驻留的相机只停用，不能销毁后又重建。
#[derive(Resource, Default, PartialEq, Eq)]
pub struct ViewportHosts {
    pub ready: bool,
    pub retained: bool,
    pub standalone: bool,
}

impl ViewportHosts {
    pub fn release_scene(&self) -> bool { !self.ready && !self.retained }
}

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct MountViewport;
