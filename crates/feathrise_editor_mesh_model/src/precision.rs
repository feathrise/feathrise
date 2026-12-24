//! 数值与手柄共用世界空间变换。面板只保留每类工具最近的输入，不保存选区或文档副本。
use crate::ElementTransform;
use bevy::math::{Quat, Vec3};
use feathrise_editor_core::viewport::ViewportMode;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Translate,
    Rotate,
    Scale,
    Coordinates,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Pivot {
    #[default]
    Selection,
    Object,
    World,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Toggle,
    Mode(Mode),
    Apply,
    Reset,
    Pivot(Pivot),
    ReadSelection,
    ReadObject,
    OriginSelection,
    OriginCoordinates,
}

#[derive(Default)]
pub struct Precision {
    pub open: bool,
    pub mode: Mode,
    pub pivot: Pivot,
    translation: Vec3,
    degrees: Vec3,
    scale: Option<Vec3>,
    pub coordinates: Vec3,
}

impl Precision {
    pub fn values(&self) -> Vec3 {
        match self.mode {
            Mode::Translate => self.translation,
            Mode::Rotate => self.degrees,
            Mode::Scale => self.scale.unwrap_or(Vec3::ONE),
            Mode::Coordinates => self.coordinates,
        }
    }

    pub fn set_values(&mut self, value: Vec3) -> Result<(), String> {
        if !value.is_finite() { return Err("请输入有限的 XYZ 数值".into()); }
        match self.mode {
            Mode::Translate => self.translation = value,
            Mode::Rotate => self.degrees = value,
            Mode::Scale if value.min_element() <= 0. => return Err("各轴缩放倍率必须大于零".into()),
            Mode::Scale => self.scale = Some(value),
            Mode::Coordinates => self.coordinates = value,
        }
        Ok(())
    }

    pub fn transform_mode(&self) -> ViewportMode {
        match self.mode {
            Mode::Translate | Mode::Coordinates => ViewportMode::Move,
            Mode::Rotate => ViewportMode::Rotate,
            Mode::Scale => ViewportMode::Scale,
        }
    }

    pub fn transform(&self, center: Vec3, origin: Vec3) -> ElementTransform {
        match self.mode {
            Mode::Translate => ElementTransform::Move(self.translation),
            // 绝对落点始终指去重后的选区中心。自定枢轴不能改变这项操作的含义。
            Mode::Coordinates => ElementTransform::Move(self.coordinates - center),
            Mode::Scale => ElementTransform::Scale { origin, factors: self.values() },
            Mode::Rotate => {
                // 按世界 X、Y、Z 顺序组合，一次性变换方向与形态。单轴保留带符号的整圈角，供比例衰减使用。
                let [x, y, z] = self.degrees.to_array().map(f32::to_radians);
                let (axis, radians) = if y == 0. && z == 0. { (Vec3::X, x) }
                    else if x == 0. && z == 0. { (Vec3::Y, y) }
                    else if x == 0. && y == 0. { (Vec3::Z, z) }
                    else { (Quat::from_rotation_z(z) * Quat::from_rotation_y(y) * Quat::from_rotation_x(x))
                        .normalize().to_axis_angle() };
                ElementTransform::Rotate { origin, axis, radians }
            }
        }
    }
}
