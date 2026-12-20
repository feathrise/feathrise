//! 植被预设的唯一字段映射、结构编辑与受检资产默认值。全局目录采用由场景宿主统一调度。
mod defaults;
mod fields;
mod mutations;

use feathrise_editor_surface_model::vegetation::preset::{PresetEdits, VegetationPresetTools};
use feathrise_scene_content::SceneVegetationKind;

/// 新建、复制和打开已有预设时均绑定同一份字段与结构操作。
pub const VEGETATION_PRESETS: VegetationPresetTools = VegetationPresetTools {
    edits: &PresetEdits {
        value: fields::field_value,
        numeric: fields::numeric_field,
        write: fields::commit,
        change: mutations::apply,
    },
    create: |kind, asset, known, stamp| match kind {
        SceneVegetationKind::Blade => defaults::new_blade_preset(asset, known.iter(), stamp),
        SceneVegetationKind::Mesh => defaults::new_mesh_preset(asset, known.iter(), stamp),
    },
    duplicate: |source, known, stamp| defaults::duplicate_preset(source, known.iter(), stamp),
};
