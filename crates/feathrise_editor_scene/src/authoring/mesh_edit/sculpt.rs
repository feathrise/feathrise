//! 把当前手势冻结成公共笔段，接收工作网格位移并转换为原文档的候选。

use super::{
    geometry::WorldMesh,
    jobs::check_cancel,
    operation_preview::native_draft,
    selection::MeshSelection,
    types::*,
};
use bevy::prelude::*;
use feathrise_editor_mesh_model::NativePositionTransform;
use feathrise_editor_mesh_model::brush::{BrushOperations, Stroke};
use std::sync::atomic::AtomicBool;

impl SculptBrush {
    pub(super) fn adjust(&mut self, action: SculptAction) -> String {
        match action {
            SculptAction::Toggle => self.active = self.active.is_none().then_some(SculptTip::Raise),
            SculptAction::Exit => self.active = None,
            SculptAction::Tip(tip) => self.active = Some(tip),
            SculptAction::Mask => self.mask = !self.mask,
            SculptAction::Radius(increase) => {
                let radius = self.radius * if increase { 1.25 } else { 0.8 };
                if radius.is_finite() {
                    self.radius = radius.max(1.0);
                }
            }
            SculptAction::Strength(increase) => {
                self.strength = self
                    .strength
                    .saturating_add_signed(if increase { 5 } else { -5 })
                    .clamp(5, 100);
            }
        }
        let Some(tip) = self.active else {
            return "已退出雕刻".into();
        };
        let scope = if self.mask {
            "仅选区"
        } else {
            "可见表面"
        };
        format!(
            "{} · {scope} · 半径 {:.0} px · 力度 {}% · 拖动雕刻，Ctrl 反向，Shift 平滑",
            tip.label(),
            self.radius,
            self.strength
        )
    }

    pub(super) fn freeze(mut self, reverse: bool, smooth: bool) -> Self {
        self.active = match self.active {
            _ if smooth => Some(SculptTip::Smooth),
            Some(SculptTip::Raise) if reverse => Some(SculptTip::Lower),
            Some(SculptTip::Lower) if reverse => Some(SculptTip::Raise),
            tip => tip,
        };
        self
    }
}

pub(super) fn preview(
    operations: &BrushOperations,
    movement: &ElementMove,
    mesh: &WorldMesh,
    kind: MeshElementKind,
    brush: SculptBrush,
    cursor: Vec2,
    cancel: &AtomicBool,
) -> Result<MeshDraft, String> {
    let stroke = Stroke {
        camera: *movement.camera,
        tip: brush.active.ok_or("没有选择雕刻工具")?,
        start: movement.start_cursor.ok_or("缺少笔触起点")?,
        cursor, radius: brush.radius, strength: brush.strength,
        mask: brush.mask.then_some((kind, &movement.selected_elements)),
    };
    let (affected, delta) = (operations.stroke)(mesh, stroke, cancel)?;
    if affected.is_empty() {
        // 离开轮廓时保留这一笔已经画出的部分，不能把此前的有效采样误当作空操作丢弃。
        return if movement.valid {
            Ok(movement.preview.clone())
        } else {
            Err("笔刷内没有可见顶点，请加大半径、检查选区或先细分".into())
        };
    }
    displaced_draft(movement, mesh, &affected, &delta, cancel)
}

/// 雕刻和边环滑移都只提交世界空间位移。冻结稿由手势决定，连续笔触累积，滑移从按下时重算。
pub(super) fn displaced_draft(
    movement: &ElementMove,
    mesh: &WorldMesh,
    affected: &MeshSelection,
    delta: &[Vec3],
    cancel: &AtomicBool,
) -> Result<MeshDraft, String> {
    if affected.is_empty() {
        return Ok(movement.preview.clone());
    }
    if delta.len() != mesh.vertices.len() || !affected.fits(delta.len()) {
        return Err("位移与当前网格的顶点不匹配".into());
    }
    let MeshDraft { source, change, .. } = &movement.preview;
    let inverse = source.world.inverse();
    if !inverse.is_finite() {
        return Err("网格节点变换不可逆".into());
    }
    let mapping = mesh.source_vertices();
    let mut base = 0;
    let mut output = Vec::new();
    let mut transforms = Vec::new();
    for (part, (original, _)) in source.primitives.iter().enumerate() {
        let mut points = match change {
            Some(super::types::NativeChange::Positions(edits)) => edits[part].positions.to_vec(),
            _ => original.clone(),
        };
        let mut ids = Vec::new();
        for (i, point) in points.iter_mut().enumerate() {
            check_cancel(cancel)?;
            let vertex = mapping[base + i];
            if affected.contains(vertex) {
                *point += inverse.transform_vector3(delta[vertex]);
                if !point.is_finite() {
                    return Err("网格位移超出坐标范围".into());
                }
                ids.push(i as u32);
            }
        }
        base += points.len();
        output.push(points);
        // 局部平移不改变形态差分与切线空间。UV 接缝两边共享位移，仍保留各自属性角。
        transforms.push(NativePositionTransform {
            local_linear: Mat3::IDENTITY,
            affected: ids,
            mirrored: Vec::new(),
            weighted: Vec::new(),
        });
    }
    native_draft(source, output, transforms, movement.symmetry_x, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers_are_frozen_for_the_whole_stroke() {
        let mut brush = SculptBrush::default();
        brush.adjust(SculptAction::Toggle);
        assert_eq!(brush.freeze(true, false).active, Some(SculptTip::Lower));
        assert_eq!(brush.freeze(true, true).active, Some(SculptTip::Smooth));
        assert_eq!(brush.active, Some(SculptTip::Raise));
    }
}
