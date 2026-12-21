//! 植被作者层结构与预设替换。图层、正式输出与密度值仅修改事务私有副本。
mod creation;
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod fixtures;
#[cfg(test)]
mod tests;
use creation::{add_layer_with_canvas, blank_layer_pixel_count, duplicate_layer, make_group};
use feathrise_editor_scene_model::{input::EditorAction, vegetation::layers::*};
use std::collections::BTreeMap; // 图层结构命令使用稳定ID到Arc画布的浅快照。
use std::sync::Arc; // 复制图层先共享只读像素，首次落笔时才写时复制整图。

use feathrise_scene_content::{
    SceneVegetationAuthoring, SceneVegetationLayer, VegetationPresetDescriptor, VegetationPresetRegistry,
}; // 公共格式与开发者预设目录共同负责稳定引用，UI不建立第二套内容枚举。


pub const WRITES: VegetationLayerWrites = VegetationLayerWrites {
    apply, blank_size, replace: replace_preset_outputs,
};

fn blank_size(
    selected: Option<usize>, preset: Option<&str>, folder: &str, outputs: &[SceneVegetationLayer],
    authoring: &SceneVegetationAuthoring, registry: Option<&VegetationPresetRegistry>,
) -> Result<usize, String> {
    let mut outputs = outputs.to_owned(); // 首次预设输出只在局部副本中解析，不提前污染草稿。
    let target = preset.map(|id| ensure_preset_output(id, folder, &mut outputs, registry)).transpose()?;
    blank_layer_pixel_count(selected, target.as_deref(), &outputs, authoring)
}

fn apply(edit: LayerEdit<'_>) -> Result<LocalMutation, String> {
    let LayerEdit { action, selected, preset, registry, replacement, canvas, folder, outputs, authoring, densities } = edit;
    if let Some(preset) = replacement {
        let index = require_selected(selected)?;
        return if replace_preset_outputs(preset, folder, outputs, authoring, &[index])? == 0 {
            Ok(unchanged(Some(index), "所选图层已使用该预设"))
        } else {
            Ok(changed(Some(index), format!("已将图层“{}”更换为预设“{}”", authoring.layers[index].label, preset.label)))
        };
    }
    if let Some(canvas) = canvas {
        let target = canvas.preset(preset).map(|id| ensure_preset_output(id, folder, outputs, registry)).transpose()?;
        return add_layer_with_canvas(selected, target.as_deref(), folder, outputs, authoring, densities, canvas);
    }
    mutate_authoring(action, selected, folder, authoring, densities)
}

/// 返回当前预设在场景中的正式输出；首次使用时从目录纯值描述延迟创建。
fn ensure_preset_output(
    preset_id: &str,
    folder: &str,
    outputs: &mut Vec<SceneVegetationLayer>,
    preset_registry: Option<&VegetationPresetRegistry>,
) -> Result<String, String> {
    let exact_existing = outputs
        .iter()
        .find(|output| output.runtime_profile.as_deref() == Some(preset_id)); // 目录尚未就绪时，既有规范 ID 仍可继续增建作者区域。
    let Some(registry) = preset_registry else {
        return exact_existing
            .map(|output| output.id.clone())
            .ok_or_else(|| {
                format!("开发者植被预设目录尚未加载，无法创建预设{preset_id}的首次输出")
            });
    };
    let preset = registry
        .resolve(preset_id)
        .ok_or_else(|| format!("开发者植被预设{preset_id}不存在或最近热更无效"))?;
    ensure_resolved_preset_output(preset, folder, outputs)
}

/// 单层和批量均只重写正式输出引用。作者ID、R8和分组仍由原图层持有。
fn replace_preset_outputs(
    preset: &VegetationPresetDescriptor,
    folder: &str,
    outputs: &mut Vec<SceneVegetationLayer>,
    authoring: &mut SceneVegetationAuthoring,
    indices: &[usize],
) -> Result<usize, String> {
    let output_id = ensure_resolved_preset_output(preset, folder, outputs)?;
    let mut changed = 0;
    for &index in indices {
        let layer = authoring.layers.get_mut(index).ok_or("选择的作者图层不存在")?;
        if layer.output_layer_id != output_id {
            layer.output_layer_id.clone_from(&output_id);
            changed += 1;
        }
    }
    Ok(changed)
}

fn ensure_resolved_preset_output(
    preset: &VegetationPresetDescriptor,
    folder: &str,
    outputs: &mut Vec<SceneVegetationLayer>,
) -> Result<String, String> {
    if let Some(existing) = outputs.iter().find(|output| output_uses_preset(output, preset)) {
        return Ok(existing.id.clone()); // 历史别名输出继续复用，场景不产生同一内容的第二张正式图。
    }
    let candidate = preset.create_scene_layer(folder); // 只从已完整校验的原子目录快照派生场景纯值。
    for output in outputs.iter() {
        if output.id == candidate.id {
            return Err(format!(
                "正式输出ID {} 已被预设 {:?} 占用，无法加入预设 {}",
                candidate.id, output.runtime_profile, preset.id
            ));
        }
        if output.runtime_layer_id == candidate.runtime_layer_id {
            return Err(format!(
                "运行时植被层ID {:?} 已被输出 {} 占用",
                candidate.runtime_layer_id, output.id
            ));
        }
        if candidate.prototype_id.is_some() && output.prototype_id == candidate.prototype_id {
            return Err(format!(
                "Mesh原型ID {:?} 已被输出 {} 占用",
                candidate.prototype_id, output.id
            ));
        }
        if output.density_source_path == candidate.density_source_path
            || output.density_texture_path == candidate.density_texture_path
        {
            return Err(format!(
                "预设 {} 的密度路径与现有输出 {} 冲突",
                preset.id, output.id
            ));
        }
    }
    let output_id = candidate.id.clone();
    outputs.push(candidate); // Vec 数量只受实际内存与 usize 表达范围约束，没有产品常量上限。
    Ok(output_id)
}

fn mutate_authoring(
    action: EditorAction,
    selected: Option<usize>,
    folder: &str,
    authoring: &mut SceneVegetationAuthoring,
    densities: &mut BTreeMap<String, Arc<Vec<u8>>>,
) -> Result<LocalMutation, String> {
    match action {
        EditorAction::VegetationDuplicateLayer => {
            duplicate_layer(require_selected(selected)?, folder, authoring, densities)
        }
        EditorAction::VegetationDeleteSelected => {
            delete_layer(require_selected(selected)?, authoring, densities)
        }
        EditorAction::VegetationMoveUp => move_layer(require_selected(selected)?, -1, authoring),
        EditorAction::VegetationMoveDown => move_layer(require_selected(selected)?, 1, authoring),
        EditorAction::VegetationToggleEnabled => {
            toggle_layer_enabled(require_selected(selected)?, authoring)
        }
        EditorAction::VegetationToggleLocked => {
            toggle_layer_locked(require_selected(selected)?, authoring)
        }
        EditorAction::VegetationNewGroup => new_group(selected, authoring),
        EditorAction::VegetationNextGroup => {
            move_to_next_group(require_selected(selected)?, authoring)
        }
        EditorAction::VegetationCycleGroupMode => {
            change_group(require_selected(selected)?, authoring, GroupChange::Mode)
        }
        EditorAction::VegetationCycleMergeMode => {
            change_group(require_selected(selected)?, authoring, GroupChange::Merge)
        }
        _ => Err("当前按钮不是植被作者图层操作".to_owned()),
    }
}

fn delete_layer(
    index: usize,
    authoring: &mut SceneVegetationAuthoring,
    densities: &mut BTreeMap<String, Arc<Vec<u8>>>,
) -> Result<LocalMutation, String> {
    require_unlocked(authoring, index)?;
    let removed = authoring.layers.remove(index);
    densities.remove(&removed.id); // 文件系统旧源不在交互帧删除，撤销仍可从命令Arc恢复。
    let selected = (!authoring.layers.is_empty()).then(|| index.min(authoring.layers.len() - 1));
    Ok(changed(
        selected,
        format!(
            "已删除作者图层“{}”；旧私有源不会在交互帧破坏性删除",
            removed.label
        ),
    ))
}

fn move_layer(
    index: usize,
    direction: isize,
    authoring: &mut SceneVegetationAuthoring,
) -> Result<LocalMutation, String> {
    require_unlocked(authoring, index)?;
    let target = index as isize + direction;
    if target < 0 || target >= authoring.layers.len() as isize {
        return Ok(unchanged(Some(index), "作者图层已经位于该方向边界"));
    }
    let target = target as usize;
    authoring.layers.swap(index, target);
    Ok(changed(Some(target), "已调整作者图层顺序"))
}

fn toggle_layer_enabled(
    index: usize,
    authoring: &mut SceneVegetationAuthoring,
) -> Result<LocalMutation, String> {
    let layer = authoring
        .layers
        .get_mut(index)
        .ok_or_else(|| "选择的作者图层不存在".to_owned())?;
    layer.enabled = !layer.enabled; // 参与决定正式编译与保存，同时兼容原植被作者工具。
    Ok(changed(
        Some(index),
        format!(
            "作者图层“{}”已{}",
            layer.label,
            if layer.enabled { "参与场景" } else { "停止参与场景" }
        ),
    ))
}

fn toggle_layer_locked(
    index: usize,
    authoring: &mut SceneVegetationAuthoring,
) -> Result<LocalMutation, String> {
    let layer = authoring
        .layers
        .get_mut(index)
        .ok_or_else(|| "选择的作者图层不存在".to_owned())?;
    layer.locked = !layer.locked;
    Ok(changed(
        Some(index),
        format!(
            "作者图层“{}”已{}",
            layer.label,
            if layer.locked { "锁定" } else { "解锁" }
        ),
    ))
}

fn new_group(
    selected: Option<usize>,
    authoring: &mut SceneVegetationAuthoring,
) -> Result<LocalMutation, String> {
    if let Some(index) = selected {
        require_unlocked(authoring, index)?;
    }
    let group = make_group(authoring.groups.len());
    let label = group.label.clone();
    let id = group.id.clone();
    authoring.groups.push(group);
    if let Some(index) = selected {
        authoring.layers[index].group_id = id; // 新组直接接管当前层，避免创建不可见的空组。
    }
    Ok(changed(
        selected,
        format!("已新建作者组“{label}”并接入当前图层"),
    ))
}

fn move_to_next_group(
    index: usize,
    authoring: &mut SceneVegetationAuthoring,
) -> Result<LocalMutation, String> {
    require_unlocked(authoring, index)?;
    if authoring.groups.len() <= 1 {
        return Ok(unchanged(Some(index), "当前只有一个作者组；请先新建分组"));
    }
    let current_id = authoring.layers[index].group_id.clone();
    let current = authoring
        .groups
        .iter()
        .position(|group| group.id == current_id)
        .ok_or_else(|| "当前作者图层引用的组不存在".to_owned())?;
    let next = (current + 1) % authoring.groups.len();
    authoring.layers[index].group_id = authoring.groups[next].id.clone();
    Ok(changed(
        Some(index),
        format!("当前作者图层已移到组“{}”", authoring.groups[next].label),
    ))
}

enum GroupChange {
    Mode,
    Merge,
}

fn change_group(
    index: usize,
    authoring: &mut SceneVegetationAuthoring,
    change: GroupChange,
) -> Result<LocalMutation, String> {
    require_unlocked(authoring, index)?;
    let group_id = authoring.layers[index].group_id.clone();
    let group = authoring
        .groups
        .iter_mut()
        .find(|group| group.id == group_id)
        .ok_or_else(|| "当前作者图层引用的组不存在".to_owned())?;
    match change {
        GroupChange::Mode => group.mode = group.mode.next(),
        GroupChange::Merge => group.output_merge = group.output_merge.next(),
    }
    Ok(changed(
        Some(index),
        format!(
            "组“{}”：{}，跨组{}，容量{:.0}%，覆盖阈值{:.0}%",
            group.label,
            group.mode.label(),
            group.output_merge.label(),
            group.capacity * 100.0,
            group.claim_threshold * 100.0
        ),
    ))
}

fn require_selected(selected: Option<usize>) -> Result<usize, String> {
    selected.ok_or_else(|| "当前没有可操作的植被作者图层".to_owned())
}

fn require_unlocked(authoring: &SceneVegetationAuthoring, index: usize) -> Result<(), String> {
    let layer = authoring
        .layers
        .get(index)
        .ok_or_else(|| "选择的作者图层不存在".to_owned())?;
    if layer.locked {
        return Err(format!("作者图层“{}”已锁定，请先解锁", layer.label));
    }
    Ok(())
}

pub(super) fn changed(selected: Option<usize>, status: impl Into<String>) -> LocalMutation {
    LocalMutation {
        selected,
        status: status.into(),
        changed: true,
    }
}

fn unchanged(selected: Option<usize>, status: impl Into<String>) -> LocalMutation {
    LocalMutation {
        selected,
        status: status.into(),
        changed: false,
    }
}
