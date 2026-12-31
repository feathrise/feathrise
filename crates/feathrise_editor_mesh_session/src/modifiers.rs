//! 三种入口共用基础网格与修改器配方，所有步骤成功后才交回文档。
#[cfg(test)]
mod tests;

use super::{MeshEditState, mesh_geometry::native_edit_mesh_checked,
    native_source::apply_topology, types::ModifierAction};
use feathrise_editor_mesh_model::ModifierStep;
use feathrise_editor_scene_model::{mesh_session::input::SurfaceEdit, source_glbs};
use bevy::math::{Mat4, Vec3};
use feathrise_editor_animation_model::data::{GlbStructure, MeshModifierEdit, MeshModifiers};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) fn prepare(state: &mut MeshEditState, ops: &'static feathrise_editor_mesh_model::TopologyOperations,
    action: ModifierAction) -> Result<SurfaceEdit, String> {
    if !state.modifier_available(action) { return Err("当前网格没有可操作的修改器".into()); }
    let source = state.surface_source().cloned().ok_or("修改器来源尚未就绪")?;
    let edit = change(state.modifiers().unwrap_or_default(), action)?;
    let (node, world) = (source.node, source.world);
    state.surface.open = false;
    Ok(Box::new(move |draft, cancel, _| {
        // 内置配方转换及共享网格写时复制可能已分配新的 mesh，身份以本次事务绑定的节点为准。
        let index = draft.node(node)?.mesh.ok_or("修改器目标缺少网格")?;
        draft.edit_mesh_modifiers_cancellable(node, index, edit, cancel, |next, mesh, settings|
            evaluate(ops, next, node, mesh, world, settings, cancel))
    }))
}

fn change(mut options: MeshModifiers, action: ModifierAction) -> Result<MeshModifierEdit, String> {
    match action {
        ModifierAction::Mirror => options.mirror_x = !options.mirror_x,
        ModifierAction::Solidify(delta) => options.solidify_mm = adjust(options.solidify_mm, delta)?,
        ModifierAction::Bevel(delta) => options.bevel_mm = adjust(options.bevel_mm, delta)?,
        ModifierAction::Segments(delta) => {
            options.bevel_segments = adjust(options.bevel_segments, delta)?.max(1);
        }
        ModifierAction::Array(delta) => options.array_count = adjust(options.array_count, delta)?.max(1),
        ModifierAction::Axis => options.array_axis = (options.array_axis + 1) % 3,
        ModifierAction::Spacing(delta) => {
            let step = i32::from(delta) * 100;
            let next = options.spacing_mm.checked_add(step).ok_or("阵列间距超出范围")?;
            // 经过零点时直接切换到反向，避免完全重合的副本。
            options.spacing_mm = if next == 0 { step } else { next };
        }
        ModifierAction::Subdivision(delta) => {
            options.subdivisions = options.subdivisions.checked_add_signed(delta).ok_or("细分级数超出可表示范围")?;
        }
        ModifierAction::ToggleBase => options.show_base = !options.show_base,
        ModifierAction::Remove => return Ok(MeshModifierEdit::Remove),
        ModifierAction::Apply => return Ok(MeshModifierEdit::Apply),
    }
    Ok(MeshModifierEdit::Set(options))
}

fn adjust(value: u32, delta: i8) -> Result<u32, String> {
    if delta < 0 { return Ok(value.saturating_sub(u32::from(delta.unsigned_abs()))); }
    value.checked_add(delta as u32).ok_or_else(|| "修改器参数超出范围".into())
}

/// 内部建模和 Blender 回传共用同一求值顺序、属性插值和拓扑写回。
pub fn evaluate(ops: &feathrise_editor_mesh_model::TopologyOperations, draft: &mut GlbStructure, node: usize, index: usize, world: Mat4, settings: MeshModifiers,
    cancel: &AtomicBool) -> Result<(), String> {
    use ModifierStep::*;
    // 镜像在实体化之前焊接中缝。阵列放在最后，避免接触处改变单件的拓扑与法线。
    let mut step = Vec3::ZERO;
    step[settings.array_axis as usize] = settings.spacing_mm as f32 / 1000.;
    let stages = [
        settings.mirror_x.then_some(Mirror),
        (settings.solidify_mm > 0).then_some(Solidify { thickness: settings.solidify_mm as f32 / 1000. }),
        (settings.bevel_mm > 0).then_some(Bevel { width: settings.bevel_mm as f32 / 1000., segments: settings.bevel_segments }),
    ];
    for edit in stages.into_iter().flatten()
        .chain(std::iter::repeat_n(Subdivision, settings.subdivisions as usize))
        .chain((settings.array_count > 1).then_some(Array { count: settings.array_count, step })) {
        if cancel.load(Ordering::Acquire) { return Err("已取消修改器求值".into()); }
        // 每级按上一级实际写出的图元、拆角和四边面继续计算，避免串联两套属性插值与角号。
        let (mesh_id, parts, offsets, editing) = source_glbs::read_editable_geometry(draft, node, cancel)?;
        if mesh_id != index { return Err("修改器网格身份已变化".into()); }
        let morph = offsets.iter().any(Option::is_some).then_some(offsets.as_slice());
        let mesh = native_edit_mesh_checked(&parts, morph, world, editing, cancel)?;
        let output = (ops.modifier)(&parts, &mesh, world, edit, morph, cancel)?;
        if cancel.load(Ordering::Acquire) { return Err("已取消修改器求值".into()); }
        apply_topology(draft, node, index, &parts, output, cancel)?;
    }
    Ok(())
}
