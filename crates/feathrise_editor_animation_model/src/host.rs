//! 动画在输入、任务和表现阶段读取同一工程的轻量宿主事实。

use bevy::prelude::*;
use feathrise_editor_core::PresetWorkspaceTab;
use std::path::{Path, PathBuf};

/// 源资源仍归宿主。仅输入门、选中项与资产根在各原有阶段发布给独立动画插件。
#[derive(Resource, Debug, Default)]
pub struct AnimationHost {
    pub asset_root: PathBuf,
    pub selected_asset: Option<String>,
    pub tab: PresetWorkspaceTab,
    pub open: bool,
    pub closing: bool,
    pub switching_scene: bool,
    pub modal_open: bool,
    /// 宿主顶栏已安装文档命令，时间轴的文件快捷键应交给同一个写入门。
    pub shared_document_commands: bool,
    pub sidebar_assets_visible: bool,
    /// 权重页使用当前蒙皮的骨架及选骨，时间轴仍归动画编辑器。
    pub weights_own_viewport: bool,
    /// 形态工具需要原生网格及其顶点对应，暂时接管动画预览与输入。
    pub geometry_owns_viewport: bool,
    pub shading_hovered: bool,
    pub layout_dragging: bool,
    pub scene_dragging: bool,
}

impl AnimationHost {
    pub fn asset_root(&self) -> &Path {
        &self.asset_root
    }
}

/// 保留原动画宿主公开路径，场景与动画共用同一鼠标保护资源。
pub use feathrise_editor_core::SceneEditorNumericScrubMouseGuard;
