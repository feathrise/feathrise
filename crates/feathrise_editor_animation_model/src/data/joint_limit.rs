//! 单轴关节以静置局部坐标为准。限制只约束作者写入的姿势，已有动画仍按原曲线播放。

use super::AnimationDocument;
use bevy::prelude::{Quat, Vec3};
use serde_json::{Value, json};

const KEY: &str = "feathriseJointLimit";
const AXES: [&str; 3] = ["X", "Y", "Z"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointLimit {
    pub axis: usize,
    pub min: f32,
    pub max: f32,
}

impl JointLimit {
    fn valid(self) -> bool {
        self.axis < 3 && -180. <= self.min && self.min <= self.max && self.max <= 180.
    }

    fn read(value: &Value) -> Option<Self> {
        // 不接管其他版本或附有未知信息的配方，保留原文直至作者处理源文件。
        if value.as_object()?.len() != 3 {
            return None;
        }
        let limit = Self {
            axis: AXES.iter().position(|&name| value["axis"] == name)?,
            min: value["min"].as_f64()? as f32,
            max: value["max"].as_f64()? as f32,
        };
        limit.valid().then_some(limit)
    }

    /// 关节限制和骨链扭转分配共用四元数投影。绕垂直轴纯半转时没有唯一扭转角。
    pub(crate) fn twist_radians(delta: Quat, axis: Vec3) -> Option<f32> {
        let along = delta.xyz().dot(axis);
        (along * along + delta.w * delta.w >= 1e-12).then(|| 2. * along.atan2(delta.w))
    }

    fn project(self, rest: Quat, rotation: Quat) -> Quat {
        let axis = Vec3::AXES[self.axis];
        let degrees = Self::twist_radians(rest.inverse() * rotation, axis).map_or(0., |angle| {
            // 以区间中点为中心展开一周，q 与 -q 始终落到相同方向，跨 ±180° 选最近的端点。
            let start = (self.min + self.max) * 0.5 - 180.;
            (angle.to_degrees() - start).rem_euclid(360.) + start
        });
        let angle = degrees.clamp(self.min, self.max).to_radians();
        (rest * Quat::from_axis_angle(axis, angle)).normalize()
    }
}

impl AnimationDocument {
    pub fn joint_limit(&self, node: usize) -> Option<JointLimit> {
        self.joint_limits
            .get(&node)
            .copied()
            .unwrap_or_else(|| JointLimit::read(&self.source.json["nodes"][node]["extras"][KEY]))
    }

    pub fn constrain_rotation(&self, node: usize, rotation: Quat) -> Quat {
        let Some(limit) = self.joint_limit(node) else {
            return rotation;
        };
        limit.project(self.nodes[node].rest_transform().rotation, rotation)
    }

    pub fn can_limit_joint(&self, node: usize) -> bool {
        self.source.animation_nodes.binary_search(&node).is_ok()
    }

    pub(crate) fn set_joint_limit(
        &mut self,
        node: usize,
        expected: Option<JointLimit>,
        next: Option<JointLimit>,
    ) -> Result<(), String> {
        if !self.can_limit_joint(node) || self.joint_limit(node) != expected {
            return Err("目标关节或限制已改变，请重新选择".into());
        }
        if next.is_some_and(|limit| !limit.valid()) {
            return Err("角度应在 -180° 到 180° 之间，最小角不能大于最大角".into());
        }
        let extras = &self.source.json["nodes"][node]["extras"];
        let saved = JointLimit::read(&extras[KEY]);
        if (!extras.is_null() && !extras.is_object())
            || (extras.get(KEY).is_some() && saved.is_none())
        {
            return Err("关节扩展数据格式不兼容，已保留源数据".into());
        }
        if saved == next {
            self.joint_limits.remove(&node);
        } else {
            self.joint_limits.insert(node, next);
        }
        Ok(())
    }

    /// 和动画曲线共用一次 GLB 编码。只改指定节点自己的字段，其他作者元数据原样保留。
    pub(super) fn write_joint_limits(&self, json: &mut Value) -> Result<bool, String> {
        for (&node, limit) in &self.joint_limits {
            let target = json["nodes"]
                .get_mut(node)
                .ok_or("限制所指的骨骼已不存在")?;
            if let Some(limit) = limit {
                target["extras"][KEY] =
                    json!({"axis":AXES[limit.axis],"min":limit.min,"max":limit.max});
            } else if let Some(extras) = target["extras"].as_object_mut() {
                extras.remove(KEY);
                if extras.is_empty() {
                    target.as_object_mut().unwrap().remove("extras");
                }
            }
        }
        Ok(!self.joint_limits.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{test_document, test_scene};
    use super::*;
    use crate::resources::Edit;

    #[test]
    fn hinge_uses_rest_axes_and_nearest_allowed_twist() {
        let limit = JointLimit {
            axis: 0,
            min: -15.,
            max: 115.,
        };
        let rest = Quat::from_rotation_z(0.7);
        for (input, expected) in [(65_f32, 65_f32), (-32., -15.), (160., 115.), (-175., 115.)] {
            let q = rest * Quat::from_rotation_y(0.55) * Quat::from_rotation_x(input.to_radians());
            let want = rest * Quat::from_rotation_x(expected.to_radians());
            for sample in [q, -q] {
                assert!(limit.project(rest, sample).abs_diff_eq(want, 1e-5));
            }
        }
        assert!(
            limit
                .project(rest, rest * Quat::from_rotation_y(std::f32::consts::PI))
                .abs_diff_eq(rest, 1e-5)
        );
    }

    #[test]
    fn joint_limit_survives_save_undo_redo_without_rewriting_tracks_or_other_extras() {
        let mut doc = test_document();
        let before = doc.encode().unwrap();
        let limit = JointLimit {
            axis: 1,
            min: -32.5,
            max: 90.,
        };
        let edit = Edit::JointLimit {
            node: 1,
            before: None,
            after: Some(limit),
        };
        edit.apply(&mut doc, true).unwrap();
        assert!(edit.apply(&mut doc, true).is_err());
        let mut saved = doc.from_frozen_bytes(doc.encode().unwrap()).unwrap();
        assert_eq!(saved.joint_limit(1), Some(limit));
        assert_eq!(
            saved.source.json["animations"],
            doc.source.json["animations"]
        );
        edit.apply(&mut doc, false).unwrap();
        assert_eq!(doc.encode().unwrap(), before);
        edit.apply(&mut saved, false).unwrap();
        let reopened = saved.from_frozen_bytes(saved.encode().unwrap()).unwrap();
        assert_eq!(reopened.joint_limit(1), None);
        assert_eq!(reopened.source.json["extras"], doc.source.json["extras"]);
        edit.apply(&mut saved, true).unwrap();
        assert_eq!(saved.joint_limit(1), Some(limit));
    }

    #[test]
    fn invalid_limits_and_foreign_node_metadata_do_not_change_the_glb() {
        let mut doc = test_scene(&json!({"asset":{"version":"2.0"},"nodes":[
            {"name":"a","extras":{"feathriseJointLimit":{"unknown":2}}},
            {"name":"b","extras":"vendor"},{"name":"c","extras":{"vendor":42}}]}));
        let before = doc.encode().unwrap();
        let limit = JointLimit {
            axis: 2,
            min: -45.,
            max: 90.,
        };
        for i in [0, 1, 3] {
            assert!(doc.set_joint_limit(i, None, Some(limit)).is_err());
        }
        for invalid in [
            JointLimit { axis: 3, ..limit },
            JointLimit { min: 100., ..limit },
            JointLimit {
                max: f32::NAN,
                ..limit
            },
        ] {
            assert!(doc.set_joint_limit(2, None, Some(invalid)).is_err());
        }
        assert_eq!(before, doc.encode().unwrap());
        doc.set_joint_limit(2, None, Some(limit)).unwrap();
        let saved = doc.from_frozen_bytes(doc.encode().unwrap()).unwrap();
        assert_eq!(saved.source.json["nodes"][2]["extras"]["vendor"], 42);
    }
}
