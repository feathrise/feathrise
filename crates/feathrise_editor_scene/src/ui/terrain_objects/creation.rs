//! 网格创建的轻量规格预检；公共输入下限与后端格式约束分开，按钮和后台读取同一规格。
use feathrise_scene_content::SceneTerrainKind;
pub(super) use feathrise_editor_surface_model::terrain::creation::{
    MAX_SPACING, MIN_SPACING, normalized, validate_input,
};
#[cfg(test)]
use feathrise_editor_surface_model::terrain::creation::validate;
use super::{components::Field, resources::TerrainObjectsEditorState, types::{CreationSource, CreationPlacementMode}};

pub(super) fn field_visible(field: Field, state: &TerrainObjectsEditorState) -> bool {
    match field {
        Field::CuboidCreation(index) => state.creation_source.is_builtin()
            && (state.creation_source != CreationSource::Plane || index != 1),
        Field::Creation(index) => match index {
            0..=2 => state.placement_mode == CreationPlacementMode::Coordinates,
            3 | 5 => matches!(state.creation_source, CreationSource::Clipmap | CreationSource::Voxel),
            4 => state.creation_source == CreationSource::Voxel,
            6 => !state.creation_source.is_builtin(),
            7 => matches!(state.creation_source, CreationSource::Clipmap | CreationSource::Voxel),
            _ => false,
        },
        _ => false,
    }
}

pub(super) fn cuboid_target(state: &TerrainObjectsEditorState) -> Result<feathrise_scene_content::ScenePlacementAssetTarget, String> {
    let values = state.cuboid_creation;
    let plane = state.creation_source == CreationSource::Plane;
    // 平面只消费 X/Z 尺寸；隐藏的立方体高度记忆不参与创建规格。
    let size_indices: &[usize] = if plane { &[0, 2] } else { &[0, 1, 2] };
    if size_indices.iter().any(|&i| !values[i].is_finite() || !(0.001..=10_000.0).contains(&values[i]))
        || values[3..].iter().any(|v| !v.is_finite())
        || values[3..6].iter().any(|v| !(0.0..=255.0).contains(v)) || !(0.0..=1.0).contains(&values[6]) {
        return Err("网格尺寸、颜色或粗糙度无效".into());
    }
    let color_srgb = [values[3], values[4], values[5]].map(|v| v.round() as u8);
    let roughness_milli = (values[6] * 1000.0).round() as u16;
    let collision = state.cuboid_collision;
    let target = if plane {
        feathrise_scene_content::ScenePlacementAssetTarget::EditableMesh {
            geometry: feathrise_scene_content::EditableMeshGeometry::from_plane_size_mm(
                [values[0], values[2]].map(|v| (v * 1000.0).round() as u32))?,
            color_srgb, roughness_milli, collision,
        }
    } else {
        feathrise_scene_content::ScenePlacementAssetTarget::Cuboid {
            size_mm: [values[0], values[1], values[2]].map(|v| (v * 1000.0).round() as u32),
            color_srgb, roughness_milli, collision,
        }
    };
    target.validate()?;
    Ok(target)
}

pub(super) fn validate_selected(state: &TerrainObjectsEditorState) -> Result<(), String> {
    let mut values = state.creation;
    if state.placement_mode == CreationPlacementMode::Coordinates {
        if values[..3].iter().any(|v| !v.is_finite()) { return Err("指定坐标必须有限".into()); }
    } else {
        values[..3].fill(0.0); // 点放的坐标来自之后的真实点击，隐藏的旧坐标记忆不参与预检。
    }
    if state.creation_source == CreationSource::ImportedGlb {
        // 模型保持资产尺寸；只校验实际使用的摆放坐标和朝向。
        return if values[6].is_finite() { Ok(()) } else { Err("模型朝向必须有限".into()) };
    }
    match state.creation_source.kind() {
        Some(kind) => validate_input(kind, &values).map(|_| ()),
        None => cuboid_target(state).map(|_| ()),
    }
}

/// 正文保留一条当前来源的可用性和资产反馈；完整后端说明仍放在问号帮助中。
pub(super) fn sync_feedback(state: bevy::prelude::Res<TerrainObjectsEditorState>,
    editor: bevy::prelude::Res<crate::resources::SceneEditorState>,
    locale: Option<bevy::prelude::Res<feathrise_editor_ui::localization::EditorLocale>>,
    mut texts: bevy::prelude::Query<&mut bevy::prelude::Text, bevy::prelude::With<super::components::CreationFeedback>>) {
    let label = match state.creation_source {
        CreationSource::Cuboid => "立方体", CreationSource::Plane => "平面", CreationSource::ImportedGlb => "原始 GLB",
        CreationSource::Clipmap => "高度地形", CreationSource::Voxel => "体素地形",
    };
    let result = validate_selected(&state).and_then(|_| {
        if state.creation_source == CreationSource::ImportedGlb
            && !editor.selected_asset.as_ref().is_some_and(|path| path.to_ascii_lowercase().ends_with(".glb")) {
            Err("请先选择GLB资产".into())
        } else { Ok(()) }
    });
    let locale = locale.as_deref().copied().unwrap_or_default();
    let mut value = locale.format("mesh.creation.result", &[
        ("kind", locale.editor_label(label).into()),
        ("result", match result {
            Ok(()) => locale.text("mesh.creation.available").into(),
            Err(error) => locale.editor_notice(&error).into_owned(),
        }),
    ]);
    if state.creation_source == CreationSource::ImportedGlb {
        if let Some(path) = editor.selected_asset.as_ref() {
            value.push_str(&locale.format("mesh.creation.asset", &[("path", path.clone())]));
        }
    }
    for mut text in &mut texts { if text.0 != value { text.0 = value.clone(); } }
}

// 0.125m是Clipmap合法下界，不能被公共数值框的0.01m量化成0.13m。
pub(super) const SPACING_STEP: f32 = 0.001;

/// 创建字段服从公共数值框范围；各生成器额外限制仍由规格预检解释。
pub(super) fn set_field(values: &mut [f32; 8], index: usize, value: f32) -> Result<(), String> {
    let minimum = if index == 7 {
        MIN_SPACING
    } else if (3..6).contains(&index) {
        0.01
    } else {
        -1_000_000.0
    };
    if index >= values.len() || !value.is_finite() || !(minimum..=MAX_SPACING).contains(&value) {
        return Err("初始规格超出数值框允许范围".into());
    }
    values[index] = value;
    Ok(())
}

pub(super) fn summary(values: &[f32; 8], asset: Option<&str>) -> String {
    let row = |kind, name, limits| match validate_input(kind, values) {
        Ok(_) => format!("{name}：可创建（{limits}）"),
        Err(error) => format!("{name}：不可创建 · {error}"),
    };
    format!(
        "公共源格距最小0.125m，精度0.001m。\n{}\n{}\n高度地形的米制高度不受初始规格限制；体素地形的高度为初始实心盒高。网格使用资产几何，不使用源格距。{}",
        row(
            SceneTerrainKind::SparseClipmap,
            "高度地形",
            "格距0.125～64m，边长0.01～8192m"
        ),
        row(SceneTerrainKind::Voxel, "体素地形", "本入口格距0.125～0.500m"),
        asset.map_or_else(
            || "请先在左侧资产页选择 GLB。".to_owned(),
            |path| format!("所选资产：{path}")
        ),
    )
}

#[cfg(test)]
#[path = "creation_tests.rs"]
mod tests;
