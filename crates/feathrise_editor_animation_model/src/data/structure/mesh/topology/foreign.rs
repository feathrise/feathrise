//! 按图元身份展开新面所需的少量跨图元角，不复制其他图元的整张顶点表。

use super::{AtomicBool, check_cancel, AttributeData, GlbStructure, PrimitiveTopologyEdit, Value, Vec3, VertexSource, index_value};
use std::collections::{BTreeSet, HashMap};

pub(super) struct Foreign<'a> {
    cancel: &'a AtomicBool,
    pub positions: Vec<Vec3>,
    pub weights: Vec<Vec<(usize, f64)>>,
    extra: Vec<(usize, usize)>,
}

impl<'a> Foreign<'a> {
    pub(super) fn new(edit: &PrimitiveTopologyEdit<'_>, edits: &[PrimitiveTopologyEdit<'_>], cancel: &'a AtomicBool) -> Result<Self, String> {
        let mut positions = edit.expected_positions.to_vec();
        let mut weights = Vec::with_capacity(edit.vertices.len());
        let mut extra = Vec::new();
        let mut mapped = HashMap::new();
        for vertex in edit.vertices {
            check_cancel(Some(cancel))?;
            let sources = match vertex {
                VertexSource::Beveled(corner) => {
                    let source = &corner.source;
                    let input = edits.iter().find(|input| input.primitive == source.primitive)
                        .ok_or("新面来源图元没有冻结的完整拓扑")?;
                    let values = VertexSource::Interpolated(source.weights.clone()).weights(input.expected_positions.len())?;
                    values.into_iter().map(|(i, weight)| (source.primitive, i, weight)).collect::<Vec<_>>()
                }
                VertexSource::Refined { weights, .. } => {
                    if weights.iter().any(|&(_,_,w)| !w.is_finite() || w < 0.0)
                        || (weights.iter().map(|&(_,_,w)| w).sum::<f64>() - 1.0).abs() > 1e-9 {
                        return Err("细分曲面顶点来源无效".into());
                    }
                    weights.to_vec()
                }
                VertexSource::Welded(sources) => {
                    if sources.len() < 2 { return Err("合并至少需要两个顶点".into()); }
                    let weight = 1.0 / sources.len() as f64;
                    sources.iter().map(|&(p, i)| (p, i, weight)).collect()
                }
                _ => {
                    weights.push(vertex.weights(edit.expected_positions.len())?);
                    continue;
                }
            };
            let mut resolved = Vec::with_capacity(sources.len());
            for (primitive, index, weight) in sources {
                check_cancel(Some(cancel))?;
                let position = edits.iter().find(|input| input.primitive == primitive)
                    .and_then(|input| input.expected_positions.get(index)).ok_or("新顶点来源已失效")?;
                let index = if primitive == edit.primitive { index } else {
                    let key = (primitive, index);
                    if let Some(&index) = mapped.get(&key) { index } else {
                        let index = positions.len();
                        positions.push(*position);
                        extra.push(key);
                        mapped.insert(key, index);
                        index
                    }
                };
                resolved.push((index, weight));
            }
            weights.push(resolved);
        }
        Ok(Self { cancel, positions, weights, extra })
    }

    /// 不能在目标图元没有对应槽位时静默丢掉来源的离散属性或骨骼影响。
    pub(super) fn check_schema(&self, primitives: &[Value], own: &Value) -> Result<(), String> {
        let attributes = own.get("attributes").and_then(Value::as_object).ok_or("倒角目标缺少属性")?;
        let targets = own.get("targets").and_then(Value::as_array).map_or(0, Vec::len);
        for primitive in self.extra.iter().map(|&(primitive, _)| primitive).collect::<BTreeSet<_>>() {
            let source = primitives.get(primitive).ok_or("倒角来源图元已变化")?;
            let other = source.get("attributes").and_then(Value::as_object).ok_or("倒角来源缺少属性")?;
            if source.get("targets").and_then(Value::as_array).map_or(0, Vec::len) != targets {
                return Err("倒角来源图元的形态目标数量不一致".into());
            }
            let skin = |name: &str| name.starts_with("JOINTS_") || name.starts_with("WEIGHTS_");
            if attributes.keys().any(|name| skin(name)) != other.keys().any(|name| skin(name)) {
                // 对完全未蒙皮的图元补全零权重会改变旧顶点的渲染，不能当作缺少附加槽位。
                return Err("倒角来源和目标的蒙皮状态不同，无法保留原图元变形".into());
            }
            for name in other.keys().filter(|name| skin(name)) {
                let (joint, suffix) = if let Some(suffix) = name.strip_prefix("JOINTS_") {
                    (true, suffix)
                } else { (false, name.strip_prefix("WEIGHTS_").expect("已筛选蒙皮通道")) };
                if suffix.parse::<usize>().is_err()
                    || !other.contains_key(&format!("{}{suffix}", if joint { "WEIGHTS_" } else { "JOINTS_" })) {
                    return Err(format!("倒角来源蒙皮通道 {name} 缺少对应项"));
                }
            }
            if let Some(targets) = source.get("targets").and_then(Value::as_array) {
                for target in targets {
                    for name in ["NORMAL", "TANGENT"] {
                        if target.get(name).is_some() && !attributes.contains_key(name) {
                            return Err(format!("倒角来源的形态 {name} 在目标图元缺少基础属性"));
                        }
                    }
                }
            }
            for name in other.keys() {
                if name != "POSITION" && !matches!(name.as_str(), "NORMAL" | "TANGENT")
                    && !name.starts_with("TEXCOORD_") && !name.starts_with("COLOR_")
                    && !skin(name) && !attributes.contains_key(name) {
                    return Err(format!("倒角目标缺少来源属性 {name}"));
                }
            }
        }
        Ok(())
    }

    /// 无颜色属性等价于白色，可为目标图元补齐来源的颜色通道。
    pub(super) fn color_accessors(&self, primitives: &[Value]) -> Result<HashMap<String, usize>, String> {
        let mut result = HashMap::new();
        for &(primitive, _) in &self.extra {
            check_cancel(Some(self.cancel))?;
            let attributes = primitives.get(primitive).and_then(|part| part.get("attributes"))
                .and_then(Value::as_object).ok_or("倒角来源缺少属性")?;
            for (name, value) in attributes.iter().filter(|(name, _)| name.starts_with("COLOR_")) {
                result.entry(name.clone()).or_insert(index_value(value)?);
            }
        }
        Ok(result)
    }

    /// 保留所有来源的关节槽位；目标或来源不存在的成对槽位按零影响填充。
    pub(super) fn skin_accessors(&self, primitives: &[Value]) -> Result<HashMap<String, usize>, String> {
        let mut result = HashMap::new();
        for &(primitive, _) in &self.extra {
            check_cancel(Some(self.cancel))?;
            let attributes = primitives.get(primitive).and_then(|part| part.get("attributes"))
                .and_then(Value::as_object).ok_or("倒角来源缺少属性")?;
            for (name, value) in attributes.iter().filter(|(name, _)| name.starts_with("JOINTS_") || name.starts_with("WEIGHTS_")) {
                result.entry(name.clone()).or_insert(index_value(value)?);
            }
        }
        Ok(result)
    }

    pub(super) fn target_accessors(&self, primitives: &[Value], target: usize) -> Result<HashMap<String, usize>, String> {
        let mut result = HashMap::new();
        for &(primitive, _) in &self.extra {
            check_cancel(Some(self.cancel))?;
            let target = primitives.get(primitive).and_then(|primitive| primitive.get("targets"))
                .and_then(Value::as_array).and_then(|targets| targets.get(target))
                .and_then(Value::as_object).ok_or("倒角来源形态目标已变化")?;
            for (name, value) in target { result.entry(name.clone()).or_insert(index_value(value)?); }
        }
        Ok(result)
    }

    /// 标准属性转为浮点以兼容图元间不同量化格式；自定义属性仅接受可逐字保留的编码。
    pub(super) fn attribute(&self, glb: &GlbStructure, primitives: &[Value], own: AttributeData,
        name: &str, target: Option<usize>, overridden: bool,
    ) -> Result<AttributeData, String> {
        if self.extra.is_empty() { return Ok(own); }
        let joint = name.starts_with("JOINTS_");
        let skin_weight = name.starts_with("WEIGHTS_");
        let color = target.is_none() && name.starts_with("COLOR_");
        let numeric = joint || skin_weight
            || target.is_some() && matches!(name, "POSITION" | "NORMAL" | "TANGENT")
            || matches!(name, "NORMAL" | "TANGENT") || name.starts_with("TEXCOORD_")
            || name.starts_with("COLOR_");
        let mut cache = HashMap::<usize, Option<AttributeData>>::new();
        validate_skin_format(&own, joint, skin_weight)?;
        let mut dimensions = own.dimensions;
        if color && !matches!(dimensions, 3 | 4) { return Err("倒角颜色属性维度无效".into()); }
        for &(primitive, _) in &self.extra {
            check_cancel(Some(self.cancel))?;
            if cache.contains_key(&primitive) { continue; }
            let part = primitives.get(primitive).ok_or("倒角来源图元已变化")?;
            let value = if let Some(target) = target {
                part.get("targets").and_then(Value::as_array).and_then(|targets| targets.get(target))
                    .and_then(|target| target.get(name))
            } else { part.get("attributes").and_then(|attributes| attributes.get(name)) };
            let data = value.map(|value| glb.read_vertex_accessor_cancellable(index_value(value)?, self.cancel)).transpose()?;
            if let Some(data) = &data { validate_skin_format(data, joint, skin_weight)?; }
            if data.as_ref().is_some_and(|data| if color {
                !matches!(data.dimensions, 3 | 4)
            } else { data.dimensions != own.dimensions }) {
                return Err(format!("倒角来源属性 {name} 的维度不一致"));
            }
            if color && let Some(data) = &data { dimensions = dimensions.max(data.dimensions); }
            if data.is_none() && target.is_none() && !overridden && !name.starts_with("COLOR_")
                && !name.starts_with("JOINTS_") && !name.starts_with("WEIGHTS_") {
                return Err(format!("倒角来源图元缺少属性 {name}"));
            }
            if !numeric && data.as_ref().is_some_and(|data|
                data.component_type != own.component_type || data.normalized != own.normalized) {
                return Err(format!("倒角自定义属性 {name} 的编码不一致"));
            }
            cache.insert(primitive, data);
        }
        let mut bytes = Vec::new();
        let mut append = |source: Option<(&AttributeData, usize)>| -> Result<(), String> {
            check_cancel(Some(self.cancel))?;
            if !numeric {
                let (source, index) = source.ok_or("自定义属性缺少来源")?;
                bytes.extend_from_slice(source.element(index)?);
                return Ok(());
            }
            for component in 0..dimensions {
                let value = if let Some((source, index)) = source {
                    if color && component >= source.dimensions { 1.0 }
                    else { source.component(source.element(index)?, component)? }
                } else if color { 1.0 } else { 0.0 };
                if joint {
                    if value < 0.0 || value > u16::MAX as f64 || value.fract() != 0.0 {
                        return Err("倒角来源关节编号无效".into());
                    }
                    bytes.extend_from_slice(&(value as u16).to_le_bytes());
                } else {
                    let value = value as f32;
                    if !value.is_finite() { return Err(format!("倒角属性 {name} 超出浮点范围")); }
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
            }
            Ok(())
        };
        for index in 0..own.count { append(Some((&own, index)))?; }
        for &(primitive, index) in &self.extra {
            let source = cache.get(&primitive).and_then(Option::as_ref);
            // 被新面几何覆盖的方向和 UV 不依赖其他图元是否提供对应通道。
            append(source.map(|source| (source, index)).or_else(|| overridden.then_some((&own, 0))))?;
        }
        Ok(AttributeData {
            component_type: if numeric { if joint { 5123 } else { 5126 } } else { own.component_type },
            normalized: if numeric { false } else { own.normalized },
            dimensions, count: own.count + self.extra.len(), bytes,
        })
    }
}

fn validate_skin_format(data: &AttributeData, joint: bool, weight: bool) -> Result<(), String> {
    if (joint || weight) && (data.dimensions != 4
        || joint && (!matches!(data.component_type, 5121 | 5123) || data.normalized)
        || weight && !matches!((data.component_type, data.normalized), (5121 | 5123, true) | (5126, false))) {
        return Err("倒角来源蒙皮通道格式无效".into());
    }
    Ok(())
}
