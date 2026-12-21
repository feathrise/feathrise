//! 场景身份、工具选择与各入口交换的输入和显示数据。场景草稿与历史仍由场景会话持有。
pub mod embedded;
pub mod standalone;
pub mod io;
pub mod history;
pub mod placement;
pub mod foundation;
pub mod wall;
pub mod water;
pub mod environment;
pub mod boundary;
pub mod subscenes;
pub mod portals;
pub mod audio;
pub mod browser;
pub mod input;
pub mod workbench;
pub mod collision;
pub mod external_files;
pub mod scene_identity;
pub mod sessions;
pub mod viewport;
pub mod rigging;
pub mod preview;
pub mod selection;
pub mod tree;
pub mod motion;
pub mod source_glbs;
pub mod placement_folders;
pub mod mesh_session;
pub mod sidebars;
pub mod terrain;
pub mod volume_sculpt;
pub mod vegetation;
pub mod terrain_ground;

/// 编辑器当前笔刷或放置工具。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditorTool {
    /// 应用明确装配的工具身份；普通编辑器不登记原游戏领域。
    Domain(&'static str),
    /// 只平移、旋转、缩放视图，不修改场景。
    #[default]
    Inspect,
    /// 在地形上抬高高度。
    Raise,
    /// 在地形上降低高度。
    Lower,
    /// 对邻域高度执行可撤销平滑。
    Smooth,
    /// 把笔刷范围压到首次按下处的高度。
    Flatten,
    /// 局部体积原型：改变岩土/空气密度，自动生成洞口和真实三维表面。
    VolumeDig,
    VolumeFill,
    VolumeSmooth,
    /// 在一次按压中锁定首次落点高度，削高补低形成洞底水平面。
    VolumeFlatten,
    /// 编辑独立R8湖泊/池塘覆盖；水面由正式GPU波浪材质实时预览。
    Water,
    /// 逐点创建和编辑具有连续高程的河流样条；不得复用静水R8笔刷输入。
    RiverSpline,
    /// 逐点创建和编辑连接高低端点的瀑布水幕；不得复用静水R8笔刷输入。
    Waterfall,
    /// 放置资产浏览器选中的GLB或GLTF实例。
    PlaceAsset,
    /// 从全局建筑预设放置带占地、正门和地基语义的建筑实例。
    Building,
    /// 按当前工程墙段的连接点沿折线铺设，确认前保持预览。
    WallLine,
    /// 放置或选择传送点并编辑目标引用。
    Portal,
    /// 编辑地表RGBA权重。
    Surface,
    Puddles, // 只编辑地面积水潜力的独立工具。
    /// 编辑草、麦、树等植被分布。
    Vegetation,
    /// 绘制、闭合和拖动动态场景区域空气墙控制点。
    Boundary,
    /// 在作者指定的水平面上绘制场景动画触发盒的底面。
    MotionTrigger,
    /// 仅在地点表单显式取点期间独占视口，完成后把范围回填到原工程文档。
    LocationRegion,
}

impl EditorTool {
    pub const fn is_volume_sculpt(self) -> bool {
        matches!(
            self,
            Self::VolumeDig | Self::VolumeFill | Self::VolumeSmooth | Self::VolumeFlatten
        )
    }
}
