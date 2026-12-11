//! 作者工具拥有的固定参数；公共场景不依赖编辑器预览或缩略图通道。

/// 编辑器离屏样品渲染层；保留原编号，避免和共享环境或游戏私有层串画面。
pub mod render_layers {
    /// 公共三维资产视口的内容层，GLB、地表与静水样品按活动来源共用。
    pub const SCENE_EDITOR_ASSET_PREVIEW_LAYER: usize = 14;

    /// 旧版静水样品保留层号。现行水体预设通过公共资产层展示。
    pub const SCENE_EDITOR_WATER_PRESET_PREVIEW_LAYER: usize = 18;

    /// 资产缩略图串行烘焙层，仅当前生成静态图片的任务启用。
    pub const SCENE_EDITOR_ASSET_THUMBNAIL_LAYER: usize = 20;

    /// GLB 动画骨架分批准备的前后层，资产预览相机每次只取完整的一层。
    pub const SCENE_EDITOR_ANIMATION_SKELETON_LAYERS: [usize; 2] = [21, 22];

    /// 权重骨架独占前后层，避免动画和权重两套状态清理时互相修改相机。
    pub const SCENE_EDITOR_WEIGHT_SKELETON_LAYERS: [usize; 2] = [32, 33];

    /// 环境卡片的无阴影天体光只照入天空视窗，场景地形和模型仍在原层。
    pub const SCENE_EDITOR_SKY_LIGHT_LAYER: usize = 23;
}
