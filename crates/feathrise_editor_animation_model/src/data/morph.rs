//! glTF 形态键按网格目标顺序索引。节点可覆盖静置权重，同网格的默认值和名称只保留一份。

use super::{
    reader::{array, index_field, read_accessor},
    types::AnimationDocument,
};
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(super) struct MorphNode {
    pub(super) weights: Arc<[f32]>,
    names: Arc<[String]>,
}

impl AnimationDocument {
    pub fn morph_weights(&self, node: usize) -> Option<&[f32]> {
        Some(&self.source.morph_nodes.get(node)?.as_ref()?.weights)
    }

    pub fn morph_target_names(&self, node: usize) -> Option<&[String]> {
        Some(&self.source.morph_nodes.get(node)?.as_ref()?.names)
    }

    /// 读取源文件显式命名。没有名称时由界面按语言补充标签。
    pub fn morph_target_name(&self, node: usize, index: usize) -> Option<&str> {
        let json = &self.source.json;
        let node = array(json, "nodes").get(node)?;
        let mesh = array(json, "meshes").get(index_field(node, "mesh").ok()?)?;
        target_name(array(&mesh["extras"], "targetNames"), index)
    }
}

pub(super) fn read_morph_nodes(json: &Value) -> Vec<Option<MorphNode>> {
    let meshes: Vec<_> = array(json, "meshes").iter().map(read_mesh).collect();
    array(json, "nodes")
        .iter()
        .map(|node| {
            let mesh = meshes.get(index_field(node, "mesh").ok()?)?.as_ref()?;
            let weights = match node.get("weights") {
                Some(weights) => read_weights(weights, mesh.weights.len())?,
                None => mesh.weights.clone(),
            };
            Some(MorphNode {
                weights,
                names: mesh.names.clone(),
            })
        })
        .collect()
}

fn read_mesh(mesh: &Value) -> Option<MorphNode> {
    let count = morph_target_count(mesh)?;
    if count == 0 {
        return None;
    }
    let weights = match mesh.get("weights") {
        Some(weights) => read_weights(weights, count)?,
        None => Arc::from(vec![0.0; count]),
    };
    let target_names = array(&mesh["extras"], "targetNames");
    let names: Vec<_> = (0..count)
        .map(|index| {
            target_name(target_names, index)
                .map_or_else(|| morph_default_name(index), str::to_owned)
        })
        .collect();
    Some(MorphNode {
        weights,
        names: names.into(),
    })
}

fn target_name(target_names: &[Value], index: usize) -> Option<&str> {
    target_names.get(index).and_then(Value::as_str).filter(|name| !name.trim().is_empty())
}

pub(super) fn morph_default_name(index: usize) -> String {
    format!("形态键 {}", index + 1)
}

/// 一个网格的全部图元共享同一权重向量，因此每个图元必须有相同的目标数量。
pub(super) fn morph_target_count(mesh: &Value) -> Option<usize> {
    let primitives = mesh.get("primitives")?.as_array()?;
    let count = |primitive: &Value| {
        primitive.as_object()?;
        match primitive.get("targets") {
            Some(targets) => Some(targets.as_array()?.len()),
            None => Some(0),
        }
    };
    let first = count(primitives.first()?)?;
    primitives
        .iter()
        .skip(1)
        .all(|primitive| count(primitive) == Some(first))
        .then_some(first)
}

pub(super) fn read_weights(value: &Value, count: usize) -> Option<Arc<[f32]>> {
    let values = value.as_array().filter(|values| values.len() == count)?;
    values
        .iter()
        .map(|value| {
            value
                .as_f64()
                .map(|value| value as f32)
                .filter(|value| value.is_finite())
        })
        .collect::<Option<Vec<_>>>()
        .map(Arc::from)
}

pub(super) fn check_morph_extensions(parts: &[&Value]) -> Result<(), String> {
    if parts.iter().any(|part| {
        part.get("extensions")
            .is_some_and(|ext| ext.as_object().is_none_or(|fields| !fields.is_empty()))
    }) {
        return Err("无法解释形态键动画中的扩展字段".into());
    }
    Ok(())
}

pub(super) fn read_morph_samples(
    json: &Value,
    buffers: &[Arc<[u8]>],
    sampler: &Value,
) -> Result<(Vec<f32>, Vec<f32>), String> {
    let input = index_field(sampler, "input")?;
    let output = index_field(sampler, "output")?;
    check_morph_extensions(&[sampler])?;
    for index in [input, output] {
        let accessor = &json["accessors"][index];
        let view = index_field(accessor, "bufferView")
            .ok()
            .map(|view| &json["bufferViews"][view]);
        check_morph_extensions(&[accessor, view.unwrap_or(&Value::Null)])?;
    }
    Ok((
        read_accessor(json, buffers, input, 1)?,
        read_accessor(json, buffers, output, 1)?,
    ))
}
