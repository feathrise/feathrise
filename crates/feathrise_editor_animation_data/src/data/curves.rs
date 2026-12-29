//! 曲线采样与关键帧结构操作；插入、删除和重排始终以完整关键帧携带三次切线。

use super::types::*;
use bevy::math::{EulerRot, Quat, Vec3, Vec4};
use feathrise_scene_content::humanoid::retarget::{self as sdk, Interpolation, RotationKey, RotationTrack};

impl Keyframe {
    /// glTF 三次旋转的切线是四维导数，长度有意义。放入 SDK 之前只补缺省零值。
    fn rotation_key(&self) -> RotationKey {
        let tangent = |values: &[f32]| match values {
            &[x, y, z, w] => Vec4::new(x, y, z, w),
            _ => Vec4::ZERO,
        };
        RotationKey {
            time: self.time,
            value: Quat::from_slice(&self.value),
            incoming: tangent(&self.in_tangent),
            outgoing: tangent(&self.out_tangent),
        }
    }

    /// glTF 使用 XYZW 每秒导数，曲线手柄使用 XYZ 欧拉角度每秒。先求局部角速度再解三个转轴的贡献。
    pub fn curve_slope(&self, axis: usize, outgoing: bool, rotation: bool) -> Option<f32> {
        let tangent = if outgoing { &self.out_tangent } else { &self.in_tangent };
        if !rotation { return tangent.get(axis).copied(); }
        let q = quat(&self.value);
        let (x,y,_) = q.to_euler(EulerRot::XYZ);
        let dq = Quat::from_slice(tangent) * q.conjugate();
        let omega = Quat::from_rotation_x(-x) * (Vec3::new(dq.x, dq.y, dq.z) * 2.);
        // 万向节重合时 X、Z 不可独立求逆，沿用欧拉分解约定，由 X 显示公共分量。
        let z = if y.cos().abs() < 1e-5 { 0. } else { omega.z / y.cos() };
        let slope = [omega.x - z * y.sin(), omega.y, z][axis].to_degrees();
        slope.is_finite().then_some(slope)
    }
}

impl Channel {
    /// 只在后台导入任务中转换整条轨。普通试播仅把相邻两键借给同一插值器。
    pub fn rotation_track(&self) -> Result<RotationTrack, String> {
        if self.path != "rotation" { return Err("需要骨骼旋转通道".into()); }
        self.validate()?;
        Ok(RotationTrack {
            interpolation: Interpolation::parse(&self.interpolation)?,
            keys: self.keys.iter().map(Keyframe::rotation_key).collect(),
        })
    }

    pub fn from_rotation_track(track: RotationTrack) -> Self {
        let mode = track.interpolation.as_str();
        let tangent = |value: Vec4| {
            if mode == "CUBICSPLINE" || value != Vec4::ZERO { value.to_array().to_vec() } else { Vec::new() }
        };
        let keys = track.keys.into_iter().map(|key| Keyframe {
            time: key.time,
            value: key.value.to_array().to_vec(),
            in_tangent: tangent(key.incoming),
            out_tangent: tangent(key.outgoing),
        }).collect();
        let mut channel = Self::transform("rotation", keys);
        channel.interpolation = mode.into();
        channel
    }

    pub fn next_interpolation(&self) -> &'static str {
        match self.interpolation.as_str() {
            "LINEAR" => "STEP",
            "STEP" => "CUBICSPLINE",
            _ => "LINEAR",
        }
    }

    /// 拖动期间只抽出所选键两侧的曲线作为临时预览；播放和曲线图复用同一采样器。
    pub fn key_neighbors(&self, key: usize) -> Option<Self> {
        self.keys.get(key)?;
        let start = key.saturating_sub(1);
        let keys = self.keys.get(start..(key + 2).min(self.keys.len()))?.to_vec();
        Some(Self { node: self.node, path: self.path.clone(), node_name: self.node_name.clone(),
            interpolation: self.interpolation.clone(), source_index: self.source_index, keys })
    }

    pub fn preview_tangent(&self, key: usize, axis: usize, outgoing: bool, value: f32) -> Option<Self> {
        let rotation = self.path == "rotation";
        if !value.is_finite() || self.interpolation != "CUBICSPLINE" || axis >= self.dimensions()
            || rotation && axis >= 3 { return None; }
        let mut preview = self.key_neighbors(key)?;
        let current = &mut preview.keys[key.min(1)];
        let old = current.curve_slope(axis, outgoing, rotation)?;
        let tangent = if outgoing { &mut current.out_tangent } else { &mut current.in_tangent };
        if rotation {
            // 只增减所选欧拉轴的导数，不丢失其他轴与原样条的径向分量。
            let q = quat(&current.value);
            let (x,y,_) = q.to_euler(EulerRot::XYZ);
            let dir = match axis {
                0 => Vec3::X,
                1 => Quat::from_rotation_x(x) * Vec3::Y,
                _ => Quat::from_rotation_x(x) * Quat::from_rotation_y(y) * Vec3::Z,
            };
            let delta = Quat::from_xyzw(dir.x, dir.y, dir.z, 0.) * q * (0.5 * (value-old).to_radians());
            let slope = Quat::from_slice(tangent) + delta;
            if !slope.is_finite() { return None; }
            tangent.copy_from_slice(&slope.to_array());
        } else { tangent[axis] = value; }
        Some(preview)
    }

    /// 插帧和数值编辑共用精确秒值，显示为同一帧的相邻键仍是独立目标。
    pub fn key_at(&self, time: f32) -> Option<&Keyframe> {
        self.keys.get(self.keys.partition_point(|key| key.time < time)).filter(|key| key.time == time)
    }

    pub fn dimensions(&self) -> usize {
        match self.path.as_str() {
            "rotation" => 4,
            super::material_animation::ROUGHNESS => 1,
            "weights" => self.keys.first().map_or(0, |key| key.value.len()),
            _ => 3,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.is_material() && self.interpolation != "LINEAR" {
            return Err("材质通道只支持线性插值".into());
        }
        if !self.is_material() && !matches!(self.path.as_str(), "translation" | "rotation" | "scale" | "weights") {
            return Err("不支持此动画通道".into());
        }
        if !matches!(
            self.interpolation.as_str(),
            "STEP" | "LINEAR" | "CUBICSPLINE"
        ) {
            return Err("插值必须为 STEP、LINEAR 或 CUBICSPLINE".into());
        }
        if self.keys.is_empty() && !self.is_material() {
            return Err("动画通道至少需要一个关键帧".into());
        }
        let dimensions = self.dimensions();
        let mut previous = None;
        for key in &self.keys {
            if !key.time.is_finite()
                || key.time < 0.0
                || previous.is_some_and(|time| key.time <= time)
            {
                return Err("关键帧时间须为非负有限数且严格递增，不能存在同一时刻的重复帧".into());
            }
            previous = Some(key.time);
            check_components(&key.value, dimensions)?;
            if self.is_material() && key.value.iter().any(|v| !(0.0..=1.0).contains(v)) {
                return Err("材质颜色和粗糙度必须在 0 到 1 之间".into());
            }
            if self.path == "rotation" {
                check_rotation(&key.value)?;
            }
            if self.interpolation == "CUBICSPLINE" {
                check_components(&key.in_tangent, dimensions)?;
                check_components(&key.out_tangent, dimensions)?;
            }
        }
        Ok(())
    }

    /// 采样节点的局部变换或形态权重；旋转沿用 glTF 的 XYZW 分量顺序。
    pub fn sample(&self, time: f32) -> Vec<f32> {
        let Some(first) = self.keys.first() else {
            return Vec::new();
        };
        if self.keys.len() == 1 || !time.is_finite() || time <= first.time {
            return self.normalized_rotation(first.value.clone());
        }
        let upper = self.keys.partition_point(|key| key.time <= time);
        if upper == self.keys.len() {
            return self.normalized_rotation(self.keys[upper - 1].value.clone());
        }
        let before = &self.keys[upper - 1];
        let after = &self.keys[upper];
        self.sample_segment(before, after, time)
    }

    /// 精简候选和播放共用同一个插值器。候选直接借两端键，避免为每个采样点复制整条轨道。
    pub(super) fn sample_segment(&self, before: &Keyframe, after: &Keyframe, time: f32) -> Vec<f32> {
        if self.path == "rotation" && before.value.len() == 4 && after.value.len() == 4
            && let Ok(mode) = Interpolation::parse(&self.interpolation)
        {
            return sdk::sample_rotation_segment(before.rotation_key(), after.rotation_key(), mode, time)
                .to_array().to_vec();
        }
        if self.interpolation == "STEP" {
            return self.normalized_rotation(before.value.clone());
        }
        let duration = after.time - before.time;
        let amount = (time - before.time) / duration;
        let values = if self.interpolation == "CUBICSPLINE" {
            hermite(before, after, amount, duration, false)
        } else {
            before
                .value
                .iter()
                .zip(&after.value)
                .map(|(before, after)| {
                    (*before as f64 + (*after as f64 - *before as f64) * amount as f64) as f32
                })
                .collect()
        };
        // 极端作者值的 Hermite 过冲可能超出 f32；预览保持上一有效姿态，不能发布 NaN/Inf。
        if values.iter().any(|value| !value.is_finite()) {
            return self.normalized_rotation(before.value.clone());
        }
        self.normalized_rotation(values)
    }

    /// 插入时初始化每秒导数；同一时刻改值会沿用原切线，不产生重复时间。
    pub fn insert_key(&mut self, time: f32, value: Vec<f32>) -> Result<usize, String> {
        if !time.is_finite() || time < 0.0 {
            return Err("关键帧时间必须为非负有限数".into());
        }
        check_components(&value, self.dimensions())?;
        if self.path == "rotation" {
            check_rotation(&value)?;
        }
        let value = self.normalized_rotation(value);
        let index = self.keys.partition_point(|key| key.time < time);
        if self.keys.get(index).is_some_and(|key| key.time == time) {
            self.keys[index].value = value;
            return Ok(index);
        }
        let tangent = if self.interpolation == "CUBICSPLINE" {
            if index > 0 && index < self.keys.len() {
                let before = &self.keys[index - 1];
                let after = &self.keys[index];
                let duration = after.time - before.time;
                // Hermite 细分沿用相邻切线，插入原曲线值时使用原导数以保持轨迹。
                hermite(
                    before,
                    after,
                    (time - before.time) / duration,
                    duration,
                    true,
                )
            } else {
                vec![0.0; self.dimensions()]
            }
        } else {
            Vec::new()
        };
        if self.interpolation == "CUBICSPLINE" {
            check_components(&tangent, self.dimensions())?;
        }
        self.keys.insert(
            index,
            Keyframe {
                time,
                value,
                in_tangent: tangent.clone(),
                out_tangent: tangent,
            },
        );
        Ok(index)
    }

    pub fn delete_key(&mut self, index: usize) -> Result<(), String> {
        if index >= self.keys.len() {
            return Err("关键帧已不存在".into());
        }
        if self.keys.len() == 1 && !self.is_material() {
            return Err("每条通道至少保留一个关键帧".into());
        }
        self.keys.remove(index);
        Ok(())
    }

    pub fn move_key(&mut self, index: usize, time: f32) -> Result<usize, String> {
        super::key_edit::move_key(&mut self.keys, index, time, None)
    }

    /// 从普通曲线切为三次样条时显式补零切线，避免保存不完整输出；切回时保留切线便于撤销。
    pub fn set_interpolation(&mut self, interpolation: &str) -> Result<(), String> {
        if self.is_material() && interpolation != "LINEAR" {
            return Err("材质通道只支持线性插值".into());
        }
        if !matches!(interpolation, "STEP" | "LINEAR" | "CUBICSPLINE") {
            return Err("不支持的插值模式".into());
        }
        if interpolation == "CUBICSPLINE" {
            let dimensions = self.dimensions();
            for key in &mut self.keys {
                if key.in_tangent.len() != dimensions {
                    key.in_tangent = vec![0.0; dimensions];
                }
                if key.out_tangent.len() != dimensions {
                    key.out_tangent = vec![0.0; dimensions];
                }
            }
        }
        self.interpolation = interpolation.into();
        Ok(())
    }

    fn normalized_rotation(&self, mut values: Vec<f32>) -> Vec<f32> {
        if self.path == "rotation" && values.len() == 4 {
            let rotation = quat(&values);
            values.copy_from_slice(&rotation.to_array());
        }
        values
    }
}

fn quat(values: &[f32]) -> Quat {
    let rotation = Quat::from_xyzw(values[0], values[1], values[2], values[3]);
    if rotation.is_finite()
        && rotation.length_squared().is_finite()
        && rotation.length_squared() > 1.0e-12
    {
        rotation.normalize()
    } else {
        Quat::IDENTITY
    }
}

fn check_components(values: &[f32], dimensions: usize) -> Result<(), String> {
    if dimensions == 0 || values.len() != dimensions || values.iter().any(|value| !value.is_finite()) {
        return Err(format!("通道值须为 {dimensions} 个有限浮点数"));
    }
    Ok(())
}

fn check_rotation(values: &[f32]) -> Result<(), String> {
    let length = values.iter().map(|value| value * value).sum::<f32>();
    if !length.is_finite() || length < 1.0e-12 {
        return Err("旋转四元数必须为可归一化的非零值".into());
    }
    Ok(())
}

pub(super) fn hermite(
    before: &Keyframe,
    after: &Keyframe,
    amount: f32,
    duration: f32,
    derivative: bool,
) -> Vec<f32> {
    let [h00, h10, h01, h11] = sdk::hermite_weights(amount, duration, derivative);
    before
        .value
        .iter()
        .zip(&after.value)
        .enumerate()
        .map(|(index, (before_value, after_value))| {
            (*before_value as f64 * h00
                + before.out_tangent.get(index).copied().unwrap_or(0.0) as f64 * h10
                + *after_value as f64 * h01
                + after.in_tangent.get(index).copied().unwrap_or(0.0) as f64 * h11)
                as f32
        })
        .collect()
}

impl Clip {
    /// 删除最后一帧后的空轨回退到静置姿势，不参与覆盖检查或辅助骨烘焙。
    pub fn rotation_channels(&self) -> impl Iterator<Item = &Channel> {
        self.channels.iter().filter(|c| c.path == "rotation" && !c.keys.is_empty())
    }

    pub fn check_rotation_coverage(&self, mapping: &sdk::Mapping) -> Result<(), String> {
        let coverage = mapping.coverage(self.rotation_channels().map(|channel| channel.node))?;
        if !coverage.supports() {
            return Err("该动作片段没有可重定向的骨骼旋转".into());
        }
        Ok(())
    }
}
