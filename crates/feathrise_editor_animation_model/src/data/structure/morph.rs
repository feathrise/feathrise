//! 在原网格和动画二进制之后追加标准形态目标。任一旧权重轨道无法安全扩维时，整次草稿保持原状。

use super::{GlbStructure, index_field, list, object_at, push};
use crate::data::{
    morph::{
        check_morph_extensions, morph_default_name, morph_target_count, read_morph_samples,
        read_weights,
    },
    writer::append_accessor,
};
use bevy::{math::Vec3, mesh::morph::MAX_MORPH_WEIGHTS};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

impl GlbStructure {
    /// 点、边、面选择统一解析为三角图元角上的底层顶点索引。
    pub fn append_triangle_position_morph(
        &mut self,
        node: usize,
        primitive: usize,
        triangle: usize,
        corner_mask: u8,
        delta: Vec3,
    ) -> Result<usize, String> {
        if corner_mask == 0 || corner_mask & !0b111 != 0 {
            return Err("请选择所选三角形的有效顶点、边或面".into());
        }
        let (_, indices) = self.primitive_geometry(node, primitive)?;
        let corners = indices
            .chunks_exact(3)
            .nth(triangle)
            .ok_or("所选三角形已改变")?;
        let vertices: Vec<_> = corners
            .iter()
            .enumerate()
            .filter_map(|(corner, &vertex)| {
                (corner_mask & (1 << corner) != 0).then_some(vertex as usize)
            })
            .collect();
        self.append_position_morph(node, primitive, &vertices, delta)
    }

    /// 新目标在选中图元的指定顶点写入局部位移，网格的其他图元写零位移。
    pub fn append_position_morph(
        &mut self,
        node: usize,
        primitive: usize,
        vertices: &[usize],
        delta: Vec3,
    ) -> Result<usize, String> {
        if vertices.is_empty() || !delta.is_finite() {
            return Err("请先选择顶点并输入有效的局部位移".into());
        }
        let mesh_index = self.node(node)?.mesh.ok_or("所选节点没有网格")?;
        let mesh = object_at(&self.json, "meshes", mesh_index)?;
        let width = morph_target_count(mesh).ok_or("网格图元的形态目标数量不一致")?;
        if width >= MAX_MORPH_WEIGHTS {
            return Err(format!(
                "当前 Bevy 加载与播放每个网格最多支持 {MAX_MORPH_WEIGHTS} 个形态键"
            ));
        }
        let primitives = list(mesh, "primitives")?;
        let selected = primitives.get(primitive).ok_or("所选图元已改变")?;
        if selected
            .pointer("/extensions/KHR_draco_mesh_compression")
            .is_some()
        {
            return Err("无法编辑 Draco 压缩图元的形态目标".into());
        }
        let counts = primitives
            .iter()
            .enumerate()
            .map(|(index, item)| {
                // Bevy 会按索引展开缺少法线的三角图元，但不会同步重排形态位移。
                if item.get("indices").is_some()
                    && item.get("mode").map_or(Some(4), Value::as_u64) == Some(4)
                    && item["attributes"].get("NORMAL").is_none()
                {
                    return Err(format!(
                        "带索引的图元 {index} 缺少顶点法线（NORMAL），当前 Bevy 加载时无法保持形态位移与顶点对应"
                    ));
                }
                let position = index_field(&item["attributes"], "POSITION")?;
                let count = index_field(object_at(&self.json, "accessors", position)?, "count")?;
                if count == 0 {
                    return Err("GLB 图元没有顶点".into());
                }
                Ok(count)
            })
            .collect::<Result<Vec<_>, String>>()?;
        if vertices.iter().any(|&vertex| vertex >= counts[primitive]) {
            return Err("顶点选择已经超出当前图元".into());
        }

        let mut draft = self.json.clone();
        let mut binary = self.binary.to_vec();
        let mut nodes = HashSet::new();
        for (index, item) in list(&self.json, "nodes")?.iter().enumerate() {
            if index_field(item, "mesh").ok() == Some(mesh_index) {
                nodes.insert(index);
                if let Some(weights) = draft["nodes"][index].get_mut("weights") {
                    append_default_weight(weights, width)?;
                }
            }
        }
        let mesh = &mut draft["meshes"][mesh_index];
        if mesh.get("weights").is_none() {
            mesh["weights"] = json!(vec![0.0; width]);
        }
        append_default_weight(&mut mesh["weights"], width)?;
        append_target_name(mesh, width);
        let mut zero_accessors = HashMap::new();
        for (index, count) in counts.into_iter().enumerate() {
            let accessor = if index == primitive {
                append_position_delta(&mut draft, &mut binary, count, vertices, delta)?
            } else if let Some(&accessor) = zero_accessors.get(&count) {
                accessor
            } else {
                let accessor =
                    append_position_delta(&mut draft, &mut binary, count, &[], Vec3::ZERO)?;
                zero_accessors.insert(count, accessor);
                accessor
            };
            push(
                &mut draft["meshes"][mesh_index]["primitives"][index],
                "targets",
                json!({"POSITION": accessor}),
            );
        }
        self.expand_animated_weights(&mut draft, &mut binary, mesh_index, &nodes, width)?;
        draft["buffers"][0]["byteLength"] = json!(binary.len());
        self.json = draft;
        self.binary = binary.into();
        Ok(width)
    }

    fn expand_animated_weights(
        &self,
        draft: &mut Value,
        binary: &mut Vec<u8>,
        mesh: usize,
        nodes: &HashSet<usize>,
        width: usize,
    ) -> Result<(), String> {
        for (clip_index, clip) in list(&self.json, "animations")?.iter().enumerate() {
            let mut remapped = HashMap::new();
            for (channel_index, channel) in list(clip, "channels")?.iter().enumerate() {
                let target = &channel["target"];
                if weight_vector_pointer(target, mesh, nodes) {
                    return Err("无法扩展 KHR_animation_pointer 引用的形态键权重向量".into());
                }
                if target["path"] != "weights"
                    || !index_field(target, "node").is_ok_and(|node| nodes.contains(&node))
                {
                    continue;
                }
                check_morph_extensions(&[clip, channel, target])?;
                let input_sampler = index_field(channel, "sampler")?;
                let sampler_index = if let Some(&sampler) = remapped.get(&input_sampler) {
                    sampler
                } else {
                    let sampler = object_at(clip, "samplers", input_sampler)?;
                    let output = self.expand_weight_sampler(draft, binary, sampler, width)?;
                    let mut sampler = sampler.clone();
                    sampler["output"] = json!(output);
                    let samplers = draft["animations"][clip_index]["samplers"]
                        .as_array_mut()
                        .ok_or("动画缺少采样器")?;
                    let replacement = samplers.len();
                    samplers.push(sampler);
                    remapped.insert(input_sampler, replacement);
                    replacement
                };
                // 旧采样器可能还供其他网格使用。只重绑此次扩维的权重通道。
                draft["animations"][clip_index]["channels"][channel_index]["sampler"] =
                    json!(sampler_index);
            }
        }
        Ok(())
    }

    fn expand_weight_sampler(
        &self,
        draft: &mut Value,
        binary: &mut Vec<u8>,
        sampler: &Value,
        width: usize,
    ) -> Result<usize, String> {
        let vectors_per_key = match sampler.get("interpolation").map(Value::as_str) {
            None | Some(Some("LINEAR" | "STEP")) => 1,
            Some(Some("CUBICSPLINE")) => 3,
            _ => return Err("形态键轨道的插值类型无效".into()),
        };
        let (times, original) =
            read_morph_samples(&self.json, std::slice::from_ref(&self.binary), sampler)?;
        let vectors = times
            .len()
            .checked_mul(vectors_per_key)
            .ok_or("形态键关键帧数量过大")?;
        if width == 0 || vectors.checked_mul(width) != Some(original.len()) {
            return Err("不能扩展输出长度无效的形态键权重通道".into());
        }
        let mut expanded = Vec::new();
        expanded
            .try_reserve_exact(
                vectors
                    .checked_mul(width + 1)
                    .ok_or("扩展后的形态权重数据过大")?,
            )
            .map_err(|_| "无法分配形态权重数据")?;
        for vector in original.chunks_exact(width) {
            expanded.extend_from_slice(vector);
            expanded.push(0.0);
        }
        let replacement = append_accessor(draft, binary, &expanded, 1, false)?;
        let accessor = &self.json["accessors"][index_field(sampler, "output")?];
        let output = &mut draft["accessors"][replacement];
        for key in ["name", "extras"] {
            if let Some(value) = accessor.get(key) {
                output[key] = value.clone();
            }
        }
        if accessor.get("min").is_some() {
            output["min"] = json!([original.iter().copied().fold(0.0, f32::min)]);
        }
        if accessor.get("max").is_some() {
            output["max"] = json!([original.iter().copied().fold(0.0, f32::max)]);
        }
        Ok(replacement)
    }
}

fn append_position_delta(
    json: &mut Value,
    binary: &mut Vec<u8>,
    count: usize,
    vertices: &[usize],
    delta: Vec3,
) -> Result<usize, String> {
    let length = count.checked_mul(3).ok_or("形态目标的顶点数量过大")?;
    let mut values = Vec::new();
    values
        .try_reserve_exact(length)
        .map_err(|_| "无法分配形态目标的顶点位移")?;
    values.resize(length, 0.0);
    for &vertex in vertices {
        values[vertex * 3..vertex * 3 + 3].copy_from_slice(&delta.to_array());
    }
    let accessor = append_accessor(json, binary, &values, 3, false)?;
    let include_basis =
        delta == Vec3::ZERO || values.chunks_exact(3).any(|point| point == [0.0; 3]);
    let (min, max) = if include_basis {
        (delta.min(Vec3::ZERO), delta.max(Vec3::ZERO))
    } else {
        (delta, delta)
    };
    json["accessors"][accessor]["min"] = json!(min.to_array());
    json["accessors"][accessor]["max"] = json!(max.to_array());
    Ok(accessor)
}

fn append_default_weight(value: &mut Value, count: usize) -> Result<(), String> {
    read_weights(value, count).ok_or("GLB 现有默认权重的数量或数值无效")?;
    value
        .as_array_mut()
        .expect("已核对权重数组")
        .push(json!(0.0));
    Ok(())
}

fn append_target_name(mesh: &mut Value, width: usize) {
    if mesh.get("extras").is_none() {
        mesh["extras"] = json!({});
    }
    if let Some(extras) = mesh["extras"].as_object_mut()
        && let Some(names) = extras
            .entry("targetNames")
            .or_insert_with(|| json!([]))
            .as_array_mut()
        && names.len() <= width
    {
        names.extend((names.len()..=width).map(|index| json!(morph_default_name(index))));
    }
}

fn weight_vector_pointer(target: &Value, mesh: usize, nodes: &HashSet<usize>) -> bool {
    let Some(pointer) = target
        .pointer("/extensions/KHR_animation_pointer/pointer")
        .and_then(Value::as_str)
    else {
        return false;
    };
    let mut parts = pointer.split('/');
    let (Some(""), Some(object), Some(index), Some("weights"), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return false;
    };
    index.parse::<usize>().is_ok_and(|index| match object {
        "meshes" => index == mesh,
        "nodes" => nodes.contains(&index),
        _ => false,
    })
}
