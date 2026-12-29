//! 自动插帧和临时姿势共用的属性与节点草稿，手柄输入和视口状态由调用方持有。

use super::PoseTool;
use bevy::prelude::Transform;
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum PoseProperty {
    Translation,
    Rotation,
    Scale,
}

impl PoseProperty {
    pub fn for_tool(tool: PoseTool) -> Option<Self> {
        match tool {
            PoseTool::Select | PoseTool::Edit | PoseTool::Transform => None,
            PoseTool::Move => Some(Self::Translation),
            PoseTool::Rotate => Some(Self::Rotation),
            PoseTool::Scale => Some(Self::Scale),
        }
    }

    pub const ALL: [Self; 3] = [Self::Translation, Self::Rotation, Self::Scale];

    pub fn from_path(path: &str) -> Option<Self> {
        match path {
            "translation" => Some(Self::Translation),
            "rotation" => Some(Self::Rotation),
            "scale" => Some(Self::Scale),
            _ => None,
        }
    }

    pub fn path(self) -> &'static str {
        match self {
            Self::Translation => "translation",
            Self::Rotation => "rotation",
            Self::Scale => "scale",
        }
    }

    fn bit(self) -> u8 {
        1 << self as u8
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BonePose {
    pub transform: Transform,
    properties: u8,
}

impl BonePose {
    pub fn contains(self, property: PoseProperty) -> bool {
        self.properties & property.bit() != 0
    }
}

/// 同一帧累积各骨局部变换。两节 IK 拖动只更新两个活动骨，避免每帧复制其他已摆好的骨骼。
#[derive(Clone, Debug, Default)]
pub struct PoseDraft {
    settled: Arc<BTreeMap<usize, BonePose>>,
    active: [Option<(usize, BonePose)>; 2],
}

impl PartialEq for PoseDraft {
    fn eq(&self, other: &Self) -> bool {
        // 发布快照共享同一份已完成姿势，逐帧核对无需遍历整个骨骼集合。
        self.active == other.active && Arc::ptr_eq(&self.settled, &other.settled)
    }
}

impl PoseDraft {
    pub fn get(&self, node: usize) -> Option<BonePose> {
        self.active.into_iter().flatten().find(|(index, _)| *index == node).map(|(_, value)| value)
            .or_else(|| self.settled.get(&node).copied())
    }

    pub fn set(&mut self, node: usize, transform: Transform, property: PoseProperty) -> bool {
        let previous = self.get(node);
        let value = BonePose {
            transform,
            properties: previous.map_or(0, |pose| pose.properties) | property.bit(),
        };
        if previous == Some(value) {
            return false;
        }
        if self.active[0].is_none_or(|(previous, _)| previous != node) {
            if let Some((old, pose)) = self.active[1] && old != node {
                Arc::make_mut(&mut self.settled).insert(old, pose);
            }
            self.active[1] = self.active[0];
        }
        self.active[0] = Some((node, value));
        true
    }

    pub fn len(&self) -> usize {
        self.settled.len() + self.active.iter().flatten().filter(|(node, _)| !self.settled.contains_key(node)).count()
    }

    pub fn is_empty(&self) -> bool {
        self.active[0].is_none() && self.settled.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (usize, BonePose)> + '_ {
        self.settled.iter()
            .filter(|(node, _)| !self.active.iter().flatten().any(|(index, _)| *index == **node))
            .map(|(&node, &value)| (node, value))
            .chain(self.active.into_iter().rev().flatten())
    }
}
