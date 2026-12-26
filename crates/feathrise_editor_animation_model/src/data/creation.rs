//! 从当前 GLB 的静置姿态准备可插帧的动画草稿，沿用源节点和 GLB 片段索引。

use super::types::*;
use super::reader::{array, index_field};
use crate::types::PoseProperty;
use std::collections::HashSet;

impl AnimationDocument {
    pub fn can_animate_node(&self, index: usize) -> bool {
        !self.read_only && array(&self.source.json, "nodes").get(index)
            .is_some_and(|node| node.get("matrix").is_none())
    }

    /// 在后台创建本次确实编辑的缺失属性轨道。拒绝覆盖解析器保留的只读原通道。
    pub fn create_pose_tracks(
        &self, clip: &Clip, targets: &[(usize, PoseProperty)],
    ) -> Result<Vec<Channel>, String> {
        if targets.is_empty() {
            return Ok(Vec::new());
        }
        let (start, mut occupied) = self.occupied_targets(clip);
        targets.iter().enumerate().map(|(offset, &(index, property))| {
            if !self.can_animate_node(index) {
                return Err("目标骨骼的变换不可写入动画".into());
            }
            let node = &self.nodes[index];
            if !occupied.insert((index, property.path())) {
                return Err(format!("{}的{}通道已存在或只读，整组姿势未插入", node.name, property.path()));
            }
            let value = match property {
                PoseProperty::Translation => node.translation.to_vec(),
                PoseProperty::Rotation => node.rotation.to_vec(),
                PoseProperty::Scale => node.scale.to_vec(),
            };
            // 为新轨道保留第零帧的原静置值；在第零帧插键时由正式插帧逻辑覆盖。
            Ok(Channel {
                node: index,
                path: property.path().into(),
                node_name: node.name.clone(),
                interpolation: "LINEAR".into(),
                keys: vec![Keyframe { time: 0.0, value, in_tangent: Vec::new(), out_tangent: Vec::new() }],
                source_index: start + offset,
            })
        }).collect()
    }

    /// 新轨道从静置权重起步；同一节点的全部形态键共用一条标准 glTF 通道。
    pub fn create_morph_track(&self, clip: &Clip, node: usize) -> Result<Channel, String> {
        if !self.can_animate_node(node) {
            return Err("当前节点无法写入动画通道".into());
        }
        let weights = self.morph_weights(node).ok_or("当前节点没有有效的形态键")?;
        let (source_index, occupied) = self.occupied_targets(clip);
        if occupied.contains(&(node, "weights")) {
            return Err("当前节点已有形态键权重通道或原通道只读".into());
        }
        Ok(Channel {
            node,
            path: "weights".into(),
            node_name: self.nodes[node].name.clone(),
            interpolation: "LINEAR".into(),
            keys: vec![Keyframe {
                time: 0.0, value: weights.to_vec(), in_tangent: Vec::new(), out_tangent: Vec::new(),
            }],
            source_index,
        })
    }

    fn occupied_targets<'a>(&'a self, clip: &'a Clip) -> (usize, HashSet<(usize, &'a str)>) {
        let preserved = self.preserved_channel_counts.get(clip.source_index).copied().unwrap_or(0);
        let start = preserved.max(clip.standard_channels().next_back().map_or(0, |channel| channel.source_index + 1));
        (start, self.clip_targets(clip).collect())
    }

    /// 建轨查重和整段删除共用目标枚举，覆盖保留的只读原通道与尚未落盘的新增通道。
    pub(crate) fn clip_targets<'a>(&'a self, clip: &'a Clip) -> impl Iterator<Item = (usize, &'a str)> + 'a {
        let preserved = self.preserved_channel_counts.get(clip.source_index).copied().unwrap_or(0);
        let source = self.original_clip(clip.source_index).map(|(_, animation)| animation);
        source.into_iter()
            .flat_map(move |animation| array(animation, "channels").iter().take(preserved))
            .filter_map(|channel| {
                let target = &channel["target"];
                let path = target["path"].as_str()?;
                // 指针通道只读保留在原文件中。材质等非节点指针不占用关节轨道。
                if path == "pointer" { return super::structure::pointer_node(channel).ok().flatten(); }
                Some((index_field(target, "node").ok()?, path))
            })
            .chain(clip.channels.iter().map(|channel| (channel.node, channel.path.as_str())))
    }

    /// 候选节点已在后台解析时确定，属性面板只读取常量时间的资格。
    pub fn can_create_clip(&self) -> bool {
        !self.read_only && !self.source.animation_nodes.is_empty()
    }

    /// 在后台构造首尾静置键，留出一秒区间供播放头定位和插帧。
    pub fn create_clip(&self) -> Result<Clip, String> {
        if !self.can_create_clip() {
            return Err("当前 GLB 没有可写入动画的节点".into());
        }
        let source_index = self.next_clip_index();
        let mut channels = Vec::new();
        for &index in &self.source.animation_nodes {
            let node = &self.nodes[index];
            for (path, value) in [
                ("translation", node.translation.as_slice()),
                ("rotation", node.rotation.as_slice()),
                ("scale", node.scale.as_slice()),
            ] {
                channels.push(Channel {
                    node: index,
                    path: path.into(),
                    node_name: node.name.clone(),
                    interpolation: "LINEAR".into(),
                    keys: [0.0, 1.0].map(|time| Keyframe {
                        time,
                        value: value.to_vec(),
                        in_tangent: Vec::new(),
                        out_tangent: Vec::new(),
                    }).into(),
                    source_index: channels.len(),
                });
            }
        }
        Ok(Clip {
            events: Default::default(),
            name: self.unique_clip_name(&format!("动画 {}", source_index + 1)),
            channels,
            source_index,
        })
    }
}
