//! 植被预设的唯一强类型草稿与字段身份。标签、目录任务和确认状态仍由场景工作区管理。
use bevy::prelude::Resource;
use feathrise_editor_ui::{NumericProperty, NumericValue};
use feathrise_scene_content::{
    BladePresetLod, MeshPresetPart, SceneVegetationKind, VegetationPresetDescriptor,
    VegetationPresetRegistry, VegetationPresetRuntime,
};
use std::sync::OnceLock;

mod fields;
pub use fields::*;

/// 一次按钮操作只作用于一个活动草稿，不携带窗口、标签或存盘资源。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetChange {
    DuplicateMeshLod,
    RemoveMeshLod,
    AppendBladeLod,
    DuplicateBladeLod,
    RemoveBladeLod,
    DuplicateMeshPart,
    RemoveMeshPart,
    ToggleMotion,
    CycleCollision,
    CycleUltraBudget,
    CycleBillboard,
    CycleMeshDerivation,
    CycleAlphaMode,
    ToggleDoubleSided,
    ToggleShadow,
    ToggleWind,
    CycleWindPart,
    ToggleCollisionScale,
}

#[derive(Debug)]
pub struct PresetEdits {
    pub value: fn(&VegetationPresetDescriptor, PresetField) -> Result<String, String>,
    pub numeric: for<'a> fn(&VegetationPresetDescriptor, PresetField, &'a str) -> Option<(NumericProperty<'a>, NumericValue)>,
    pub write: fn(&mut PresetDraft, PresetField, &str) -> Result<(), String>,
    pub change: fn(&mut PresetDraft, PresetChange) -> Result<String, String>,
}

/// 草稿在打开时取得插件同一份静态字段表，异步资产赋值和文字提交都沿用原标签绑定。
#[derive(Resource, Clone, Copy)]
pub struct VegetationPresetTools {
    pub edits: &'static PresetEdits,
    pub create: fn(SceneVegetationKind, &InspectedAsset, KnownPresets<'_>, u128) -> Result<VegetationPresetDescriptor, String>,
    pub duplicate: fn(&VegetationPresetDescriptor, KnownPresets<'_>, u128) -> VegetationPresetDescriptor,
}

pub struct KnownPresets<'a> {
    pub registry: &'a VegetationPresetRegistry,
    pub tabs: &'a [PresetEditorTabState],
}

impl<'a> KnownPresets<'a> {
    pub fn iter(self) -> impl Iterator<Item = &'a VegetationPresetDescriptor> + Clone {
        self.registry.presets().iter().chain(self.tabs.iter().map(|tab| &tab.draft.descriptor))
    }
}

/// 新建或编辑的身份模式；编辑永远冻结原稳定 ID。
#[derive(Clone, Debug)]
pub enum PresetDraftMode {
    Create,
    Edit { original_id: String },
}

/// 一个标签拥有的完整强类型草稿和局部导航状态。
#[derive(Clone, Debug)]
pub struct PresetDraft {
    pub mode: PresetDraftMode,
    pub descriptor: VegetationPresetDescriptor,
    pub baseline: VegetationPresetDescriptor,
    edits: &'static PresetEdits,
    dirty: OnceLock<bool>,
    pub section: PresetEditorSection,
    pub selected_lod: usize,
    pub selected_part: usize,
    pub mesh_wire: bool,
    pub mesh_solo: bool,
    pub mesh_groups: [bool; 5],
    pub mesh_revision: u64, // 几何、材质或实例尺寸改变时，组合预览与缩略图同时失效。
    pub blade_preview: BladeLodPreview,
}


impl VegetationPresetTools {
    pub fn draft(&self, mode: PresetDraftMode, descriptor: VegetationPresetDescriptor) -> PresetDraft {
        let section = match descriptor.runtime {
            VegetationPresetRuntime::Mesh { .. } => PresetEditorSection::MeshLod,
            VegetationPresetRuntime::Blade { .. } => PresetEditorSection::Basics,
        };
        PresetDraft {
            edits: self.edits,
            baseline: descriptor.clone(), // 脏状态只比较强类型数据，不依赖文本格式。
            dirty: OnceLock::new(),
            descriptor,
            mode,
            section,
            mesh_wire: false,
            mesh_solo: false,
            mesh_groups: [false; 5],
            mesh_revision: 0,
            selected_lod: 0,
            selected_part: 0,
            blade_preview: BladeLodPreview::default(),
        }
    }
}

impl PresetDraft {
    pub fn value(&self, field: PresetField) -> Result<String, String> {
        (self.edits.value)(&self.descriptor, field)
    }

    pub fn numeric<'a>(&self, field: PresetField, label: &'a str) -> Option<(NumericProperty<'a>, NumericValue)> {
        (self.edits.numeric)(&self.descriptor, field, label)
    }

    pub fn write(&mut self, field: PresetField, input: &str) -> Result<(), String> {
        (self.edits.write)(self, field, input)?;
        self.invalidate_dirty();
        Ok(())
    }

    pub fn change(&mut self, change: PresetChange) -> Result<String, String> {
        let status = (self.edits.change)(self, change)?;
        self.invalidate_dirty();
        Ok(status)
    }

    /// 当前草稿是否包含尚未热采用的内容变化。
    pub fn dirty(&self) -> bool {
        if let Some(&dirty) = self.dirty.get() {
            return dirty; // 公共顶栏每帧读脏位，稳定帧不再逐项比较 LOD、部件和备注。
        }
        let dirty = self.descriptor != self.baseline;
        let _ = self.dirty.set(dirty);
        dirty
    }

    pub fn invalidate_dirty(&mut self) {
        self.dirty.take();
    }

    /// 新建草稿在首次保存之前始终需要保存，即使作者尚未改动副本内容。
    pub fn needs_save(&self) -> bool {
        matches!(self.mode, PresetDraftMode::Create) || self.dirty()
    }

    pub fn blade_lod(&self) -> Option<(usize, &BladePresetLod)> {
        let VegetationPresetRuntime::Blade { lods, .. } = &self.descriptor.runtime else {
            return None;
        };
        let index = self.selected_lod.min(lods.len().saturating_sub(1));
        Some((index, lods.get(index)?))
    }
}

/// 一个可关闭的浏览器式预设标签。
#[derive(Clone, Debug)]
pub struct PresetEditorTabState {
    pub id: u64,
    pub draft: PresetDraft,
    pub close_confirmation: bool,
}

impl feathrise_editor_core::workspace_tabs::PresetTab for PresetEditorTabState {
    const KIND: fn(u64) -> feathrise_editor_core::PresetWorkspaceTab = feathrise_editor_core::PresetWorkspaceTab::Vegetation;
    fn id(&self) -> u64 { self.id }
    fn confirmation(&mut self) -> &mut bool { &mut self.close_confirmation }
    fn original_id(&self) -> Option<&str> {
        match &self.draft.mode {
            PresetDraftMode::Edit { original_id } => Some(original_id),
            _ => None,
        }
    }
}

/// GLTF 检查完成后可直接写入正式描述的资产事实。
#[derive(Clone, Debug)]
pub struct InspectedAsset {
    pub source_path: String,
    pub blade_mesh_paths: Vec<String>,
    pub blade_error: Option<String>,
    pub mesh_parts: Vec<MeshPresetPart>,
}
