//! 材质键沿用场景片段的 extras 和采样单位。模型以节点定位，不能把共享材质的其他实例一起改掉。

use super::{AnimationDocument, Channel, Clip, Keyframe, MaterialSlot};
use bevy::prelude::Color;
use feathrise_scene_content::{
    SCENE_MOTION_MATERIAL_TRACKS_EXTRA as TRACKS, SceneMotionKey, SceneMotionMaterialTrack,
};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

const COLOR: &str = "baseColorFactor";
const ROUGHNESS: &str = "roughnessFactor";

fn node_index(id: &str) -> Option<usize> { id.strip_prefix("node:")?.parse().ok() }

/// 复制子树或另存选中动作时，材质键与变换键必须跟随同一份节点映射。
pub(super) fn remap_material_tracks(animation: &mut Value, nodes: &HashMap<usize, usize>) {
    let Some(extras) = animation.get_mut("extras").and_then(Value::as_object_mut) else { return; };
    let Some(entries) = extras.get_mut(TRACKS).and_then(Value::as_object_mut) else { return; };
    for (id, track) in std::mem::take(entries) {
        if let Some(old) = node_index(&id) {
            if let Some(node) = nodes.get(&old) { entries.insert(format!("node:{node}"), track); }
        } else {
            entries.insert(id, track);
        }
    }
    if entries.is_empty() { extras.remove(TRACKS); }
}

impl Channel {
    pub fn is_material(&self) -> bool { matches!(self.path.as_str(), COLOR | ROUGHNESS) }
}

impl AnimationDocument {
    /// 节点的未插帧分量从首个图元的当前材质槽取默认值。只读一个槽，拖动数字时不扫描模型。
    pub fn channel_value(&self, channel: &Channel, time: f32) -> Vec<f32> {
        if !channel.is_material() || !channel.keys.is_empty() { return channel.sample(time); }
        let slot = MaterialSlot { node: channel.node, primitive: 0 };
        let pbr = self.slot_material(slot).flatten()
            .and_then(|index| self.source.json.get("materials")?.get(index)?.get("pbrMetallicRoughness"));
        let value = pbr.and_then(|pbr| pbr.get(&channel.path));
        if channel.path == ROUGHNESS {
            return vec![value.and_then(Value::as_f64).unwrap_or(1.0) as f32];
        }
        // glTF 的基础色是线性 RGB，公用面板和场景材质轨道使用 sRGB。
        let Some(value) = value else { return vec![1.0; 3]; };
        let [r, g, b] = [0, 1, 2].map(|i| value.get(i).and_then(Value::as_f64).unwrap_or(1.0) as f32);
        let color = Color::linear_rgb(r, g, b).to_srgba();
        vec![color.red, color.green, color.blue]
    }

    pub(super) fn read_material_channels(&mut self) -> Result<(), String> {
        for clip in &mut self.clips {
            let Some(entries) = self.source.json["animations"][clip.source_index]["extras"][TRACKS].as_object()
                else { continue; };
            for (id, value) in entries {
                // 场景用摆放 ID，其轨道仍由场景文档绑定。模型只认自己写入的节点地址。
                let Some(node) = node_index(id) else { continue; };
                let Some(target) = self.nodes.get(node).filter(|_| self.source.json["nodes"][node]["mesh"].is_u64())
                    else { return Err(format!("材质动画的目标节点 {node} 不存在或没有网格")); };
                let track: SceneMotionMaterialTrack = serde_json::from_value(value.clone())
                    .map_err(|e| format!("材质动画 {id} 无效：{e}"))?;
                track.validate()?;
                for (path, keys) in [(COLOR, track.color), (ROUGHNESS, track.roughness)] {
                    if keys.is_empty() { continue; }
                    let keys = keys.into_iter().map(|key| Keyframe {
                        time: key.time,
                        value: if path == COLOR { key.value.to_vec() } else { vec![key.value[0]] },
                        in_tangent: Vec::new(), out_tangent: Vec::new(),
                    }).collect();
                    clip.channels.push(Channel { node, node_name: target.name.clone(), ..Channel::transform(path, keys) });
                }
            }
        }
        Ok(())
    }

    /// 载入、导入或给新网格追加首条轨道时，空材质行随同一批编辑一起建立和撤销。
    /// 空行不参与采样，也不产生磁盘通道。已有通道的索引必须保持不变。
    pub fn prepare_material_channels(&self, existing: &[Channel], added: &mut Vec<Channel>) {
        if added.is_empty() { return; }
        let mut seen = HashSet::new();
        let material: HashSet<_> = existing.iter().chain(added.iter()).filter(|c| c.is_material())
            .map(|c| (c.node, c.path.as_str())).collect();
        let mut rows = Vec::new();
        for channel in added.iter() {
            let node = channel.node;
            if !seen.insert(node) || self.material_slot_count(node) == 0 { continue; }
            for path in [COLOR, ROUGHNESS] {
                if material.contains(&(node, path)) { continue; }
                rows.push(Channel { node, node_name: channel.node_name.clone(), ..Channel::transform(path, Vec::new()) });
            }
        }
        added.extend(rows);
    }
}

impl Clip {
    // 材质行没有 glTF sampler 编号。后加的形态键和变换通道仍须连续编号。
    pub(super) fn standard_channels(&self) -> impl DoubleEndedIterator<Item = &Channel> {
        self.channels.iter().filter(|channel| !channel.is_material())
    }

    pub(super) fn write_material_channels(&self, animation: &mut Value) -> Result<bool, String> {
        let mut tracks = BTreeMap::<usize, SceneMotionMaterialTrack>::new();
        for channel in self.channels.iter().filter(|c| c.is_material()) {
            channel.validate()?;
            let track = tracks.entry(channel.node).or_default();
            let keys = if channel.path == COLOR { &mut track.color } else { &mut track.roughness };
            for key in &channel.keys {
                let mut value = [0.0; 3];
                value[..key.value.len()].copy_from_slice(&key.value);
                keys.push(SceneMotionKey { time: key.time, value });
            }
        }
        let mut changed = false;
        for (node, track) in tracks {
            let id = format!("node:{node}");
            let old = &animation["extras"][TRACKS][&id];
            if track.is_empty() && old.is_null() { continue; }
            let mut next = serde_json::to_value(&track).map_err(|e| e.to_string())?;
            if let Some(fields) = old.as_object() {
                for (key, value) in fields {
                    if !matches!(key.as_str(), "color" | "roughness") { next[key] = value.clone(); }
                }
            }
            if *old == next { continue; }
            if !animation["extras"].is_null() && !animation["extras"].is_object()
                || !animation["extras"][TRACKS].is_null() && !animation["extras"][TRACKS].is_object()
            {
                return Err("片段扩展属性不是对象，无法写入材质轨道".into());
            }
            if next.as_object().is_some_and(|entry| entry.is_empty()) {
                let entries = animation["extras"][TRACKS].as_object_mut().expect("已核对材质轨道");
                entries.remove(&id);
                if entries.is_empty() { animation["extras"].as_object_mut().unwrap().remove(TRACKS); }
            } else {
                animation["extras"][TRACKS][&id] = next;
            }
            changed = true;
        }
        Ok(changed)
    }
}
