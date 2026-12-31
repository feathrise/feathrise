//! PBR 地表预设的草稿、动作、任务结果与固定回显缓存，不定义 ECS 组件或资源。

use bevy::prelude::Message;
use feathrise_scene_content::{SurfacePresetDescriptor, SurfaceProjection};

#[derive(Default)]
pub struct SurfaceListCache {
    pub initialized: bool,
    pub revision: u64,
}

#[derive(Default)]
pub struct SurfaceStyleCache {
    pub state_revision: u64,
    pub workspace_revision: u64,
    pub selected_id: Option<String>,
}

#[derive(Clone, Debug)]
pub enum SurfaceDraftMode {
    Create,
    Edit { original_id: String },
}

#[derive(Clone, Debug)]
pub struct SurfaceDraft {
    pub mode: SurfaceDraftMode,
    pub descriptor: SurfacePresetDescriptor,
    pub baseline: SurfacePresetDescriptor,
}

impl SurfaceDraft {
    pub fn new(mode: SurfaceDraftMode, descriptor: SurfacePresetDescriptor) -> Self {
        Self {
            baseline: descriptor.clone(),
            descriptor,
            mode,
        }
    }

    pub fn dirty(&self) -> bool {
        self.descriptor != self.baseline
    }
}

#[derive(Clone, Debug)]
pub struct SurfaceTab {
    pub id: u64,
    pub draft: SurfaceDraft,
    pub section: SurfaceSection, // 分区属于文档会话，不参与脏标记、目录或场景保存。
    pub preview_grid_visible: bool, // 平铺示意的格线只影响当前标签。
    pub close_confirmation: bool,
    /// 由场景属性打开的标签关闭后，让出中央工作区给原场景。
    pub return_to_scene: bool,
}

impl feathrise_editor_core::workspace_tabs::PresetTab for SurfaceTab {
    const KIND: fn(u64) -> feathrise_editor_core::PresetWorkspaceTab = feathrise_editor_core::PresetWorkspaceTab::Surface;
    fn id(&self) -> u64 { self.id }
    fn confirmation(&mut self) -> &mut bool { &mut self.close_confirmation }
    fn return_to_scene(&self) -> bool { self.return_to_scene }
    fn original_id(&self) -> Option<&str> {
        match &self.draft.mode {
            SurfaceDraftMode::Edit { original_id } => Some(original_id),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SurfaceSection {
    Textures,
    Material,
    #[default]
    Mapping,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfacePresetField {
    Label,
    TileMeters,
    BaseColor(usize),
    NormalStrength,
    HeightBlendStrength,
    Roughness,
    Metallic,
    CraterResponse, // 与视觉PBR参数分离的技能地形形变响应。
}

impl SurfacePresetField {
    pub const fn section(self) -> SurfaceSection {
        match self {
            Self::Label => SurfaceSection::Textures,
            Self::TileMeters | Self::HeightBlendStrength | Self::CraterResponse => SurfaceSection::Mapping,
            _ => SurfaceSection::Material,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceTextureField {
    BaseColor,
    Normal,
    ArmHeight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfacePresetAction {
    SelectPreset(usize),
    Create,
    EditSelected,
    EditLayerPreset,
    EditTextureScale,
    DeleteSelected,
    ActivateTab(u64),
    CloseTab(u64),
    Section(SurfaceSection),
    Focus(SurfacePresetField),
    ChooseTexture(SurfaceTextureField),
    ClearTexture(SurfaceTextureField),
    ToggleNormalY,
    SetProjection(SurfaceProjection),
    TogglePreviewGrid,
}

/// 文件窗的候选只归属打开它的标签和纹理槽。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfaceTextureTarget {
    pub tab: u64,
    pub field: SurfaceTextureField,
}

#[derive(Message)]
pub struct OpenSurfaceTexturePicker {
    pub target: SurfaceTextureTarget,
    pub current_path: Option<String>,
}

#[derive(Message)]
pub struct PickedSurfaceTexture {
    pub target: SurfaceTextureTarget,
    pub path: String,
}

pub fn is_surface_texture_path(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|extension| {
        ["png", "jpg", "jpeg"].iter().any(|allowed| extension.eq_ignore_ascii_case(allowed))
    })
}

/// 公共工具栏冻结按下时的标签身份，地表在本帧字段收口后核对活动标签。
#[derive(Message)]
pub struct SaveSurfacePreset(pub u64);

#[derive(Debug)]
pub struct SurfaceCatalogWriteResult {
    pub derived: Vec<std::path::PathBuf>,
    pub baseline_revision: u64,
    pub preset_id: String,
    pub deleted: bool,
    pub tab_id: Option<u64>,
    pub message: String,
    #[cfg(feature = "validation")]
    pub published_at: std::time::Instant,
}

#[derive(Debug)]
pub struct SurfaceCatalogAdoption {
    pub baseline_revision: u64,
    pub preset_id: String,
    pub deleted: bool,
    pub tab_id: Option<u64>,
    pub message: String,
}
