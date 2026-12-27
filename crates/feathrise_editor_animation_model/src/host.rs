//! 动画在输入、任务和表现阶段读取同一工程的轻量宿主事实。

use bevy::prelude::*;
use feathrise_editor_core::PresetWorkspaceTab;
use std::path::{Path, PathBuf};

/// 指针采样先于实际松手判定，悬停切签仍先于原标签命令。
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub struct GlbDragInput;

/// 冻结保存启动时的工程代次和资产根；同一路径重新打开工程也不能认领旧发布。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimationProjectIdentity {
    pub asset_root: PathBuf,
    pub context: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlbSaveOrigin {
    pub project: AnimationProjectIdentity,
    pub relative: String,
}

impl AnimationProjectIdentity {
    pub fn origin(&self, path: &Path) -> Option<GlbSaveOrigin> {
        let relative = path.strip_prefix(&self.asset_root).ok()?.iter()
            .map(|part| part.to_str()).collect::<Option<Vec<_>>>()?.join("/");
        // 只接受能够无损还原的工程内路径，不把非 UTF-8 或词法别名交给资产服务器。
        if feathrise_editor_assets::files::safe_asset_path(&self.asset_root, &relative).ok()?.as_path() != path {
            return None;
        }
        Some(GlbSaveOrigin { project: self.clone(), relative })
    }
}

/// 场景现有视口的本帧采样，骨架、姿态和鼠标都使用同一台相机。
#[derive(Debug, Clone, Copy)]
pub struct SceneAnimationView {
    pub entity: Entity,
    pub camera: crate::gizmo::GizmoCamera,
    pub cursor: Option<Vec2>,
    pub hovered: bool,
}

/// 源资源仍归宿主。仅输入门、选中项与资产根在各原有阶段发布给独立动画插件。
#[derive(Resource, Debug, Default)]
pub struct AnimationHost {
    pub scene_view: Option<SceneAnimationView>,
    pub asset_root: PathBuf,
    /// None 表示工程尚未完成绑定，不得把旧保存发布到当前资产服务器。
    pub project_identity: Option<AnimationProjectIdentity>,
    pub selected_asset: Option<String>,
    pub tab: PresetWorkspaceTab,
    pub open: bool,
    pub closing: bool,
    pub switching_scene: bool,
    pub modal_open: bool,
    /// 本帧作者、活动预览和原任务槽受文件整理保留的实际来源。
    pub file_reserved_sources: Vec<PathBuf>,
    /// 宿主顶栏已安装文档命令，时间轴的文件快捷键应交给同一个写入门。
    pub shared_document_commands: bool,
    pub sidebar_assets_visible: bool,
    /// 权重页使用当前蒙皮的骨架及选骨，时间轴仍归动画编辑器。
    pub weights_own_viewport: bool,
    /// 形态工具需要原生网格及其顶点对应，暂时接管动画预览与输入。
    pub geometry_owns_viewport: bool,
    /// 独立 GLB 的文件根或当前文档画布。浮层及其他面板不构成模型落点。
    pub glb_drop_hover: Option<u64>,
    pub shading_hovered: bool,
    pub layout_dragging: bool,
    pub scene_dragging: bool,
}

impl AnimationHost {
    pub fn reserves_file(&self, path: &Path) -> bool {
        self.file_reserved_sources.iter().any(|source| source == path)
    }

    pub fn asset_root(&self) -> &Path {
        &self.asset_root
    }
}

/// 保留原动画宿主公开路径，场景与动画共用同一鼠标保护资源。
pub use feathrise_editor_core::SceneEditorNumericScrubMouseGuard;
