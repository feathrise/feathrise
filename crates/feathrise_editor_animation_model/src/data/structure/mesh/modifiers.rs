//! 修改器只保存非显示图元的访问器引用、编辑面和手工缝。标准图元始终是当前可见结果。
//! 求值由建模器提供，切换、求值和配方发布共用一份临时文档，失败时不改原网格。

use super::{GlbStructure, accessor::check_cancel, index_value, list, object_at, polygons, seams};
use super::super::{NodeResource, publish_node_resource};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::atomic::AtomicBool};

pub(in crate::data::structure) const KEY: &str = "feathriseModifiers";
const GEOMETRY: [&str; 4] = ["attributes", "indices", "mode", "targets"];
const MAPPING: [&str; 2] = [polygons::KEY, seams::KEY];

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MeshModifiers {
    pub mirror_x: bool,
    pub subdivisions: u8,
    /// 显示基础网格时，标准图元就是唯一的基础数据，直接编辑后再次求值取最新内容。
    pub show_base: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshModifierEdit {
    Set(MeshModifiers),
    Remove,
    Apply,
}

fn settings(data: &Value) -> Result<MeshModifiers, String> {
    if data["version"] != 1 { return Err("不支持的网格修改器版本".into()); }
    let options = MeshModifiers {
        mirror_x: data["mirrorX"].as_bool().ok_or("镜像参数无效")?,
        subdivisions: u8::try_from(index_value(&data["subdivisions"])?).map_err(|_| "细分级数无效")?,
        show_base: data["showBase"].as_bool().ok_or("基础网格显示参数无效")?,
    };
    if (!options.mirror_x && options.subdivisions == 0)
        || data.get(if options.show_base { "base" } else { "result" }).is_some() {
        return Err("网格修改器配方无效".into());
    }
    Ok(options)
}

fn fields(source: &Value, keys: &[&str]) -> Value {
    Value::Object(keys.iter().filter_map(|&key| source.get(key).map(|v| (key.to_owned(), v.clone()))).collect())
}

/// 材质、名称和其他插件数据始终沿用当前标准网格。镜像和细分不增减图元，也不改材质槽。
pub(super) fn base_geometry(mesh: &Value) -> Result<Value, String> {
    let primitives = list(mesh, "primitives")?.iter().map(|p| fields(p, &GEOMETRY)).collect();
    let mut result = json!({});
    result["primitives"] = Value::Array(primitives);
    result["extras"] = fields(&mesh["extras"], &MAPPING);
    Ok(result)
}

pub(super) fn restore(mesh: &mut Value, base: &Value) -> Result<(), String> {
    let parts = mesh["primitives"].as_array_mut().ok_or("网格缺少图元")?;
    let saved = list(base, "primitives")?;
    if saved.len() != parts.len() { return Err("修改器基础图元数量已变化".into()); }
    let replace = |to: &mut Value, from: &Value, keys: &[&str]| -> Result<(), String> {
        let out = to.as_object_mut().ok_or("网格图元或附加数据无效")?;
        for &key in keys {
            if let Some(data) = from.get(key) { out.insert(key.into(), data.clone()); }
            else { out.remove(key); }
        }
        Ok(())
    };
    for (part, original) in parts.iter_mut().zip(saved) { replace(part, original, &GEOMETRY)?; }
    replace(&mut mesh["extras"], &base["extras"], &MAPPING)
}

impl GlbStructure {
    /// 普通建模、形态键及绑骨写出共用。禁止在求值结果上刷权重后再用旧基础覆盖。
    pub fn check_mesh_modifier_write(mesh: &Value) -> Result<(), String> {
        if let Some(data) = mesh["extras"].get(KEY) && !settings(data)?.show_base {
            return Err("当前显示修改器结果，请先显示基础网格或应用修改器".into());
        }
        Ok(())
    }

    /// 跨文件移植和所选资源另存会重排访问器。按实际属性、索引及形态字节校验，允许重编号，
    /// 同时拦住位置没变但权重、UV 或形态已被外部工具改写的情况。一次校验每个访问器只解码一次。
    fn modifier_hash(&self, options: MeshModifiers, base: &Value, visible: &Value,
        cancel: Option<&AtomicBool>) -> Result<String, String> {
        let mut hash = Sha256::new();
        hash.update([options.mirror_x as u8, options.subdivisions]);
        let mut cache = HashMap::new();
        let mut resolve = |item: &mut Value| -> Result<(), String> {
            let index = index_value(item)?;
            if let std::collections::hash_map::Entry::Vacant(slot) = cache.entry(index) {
                let data = match cancel {
                    Some(token) => self.read_vertex_accessor_cancellable(index, token)?,
                    None => self.read_vertex_accessor(index)?,
                };
                let mut contents = Sha256::new();
                contents.update((data.component_type as u32).to_le_bytes());
                contents.update([data.normalized as u8, data.dimensions as u8]);
                for chunk in data.bytes.chunks(65536) {
                    check_cancel(cancel)?;
                    contents.update(chunk);
                }
                slot.insert(Value::String(polygons::digest_hex(contents)));
            }
            *item = cache[&index].clone();
            Ok(())
        };
        let count = list(visible, "primitives")?.len();
        if count == 0 || list(base, "primitives")?.len() != count { return Err("修改器图元不匹配".into()); }
        for source in [base, visible] {
            for primitive in list(source, "primitives")? {
                let mut part = fields(primitive, &GEOMETRY);
                if part["attributes"].get("POSITION").is_none() { return Err("修改器图元缺少位置".into()); }
                if let Some(indices) = part.get_mut("indices") { resolve(indices)?; }
                let mut attributes = |map: &mut Value| -> Result<(), String> {
                    for id in map.as_object_mut().ok_or("修改器属性无效")?.values_mut() { resolve(id)?; }
                    Ok(())
                };
                attributes(&mut part["attributes"])?;
                if let Some(targets) = part.get_mut("targets") {
                    for target in targets.as_array_mut().ok_or("形态目标无效")? { attributes(target)?; }
                }
                hash.update(part.to_string());
            }
            for key in MAPPING { hash.update(source["extras"][key].to_string()); }
        }
        Ok(polygons::digest_hex(hash))
    }

    pub(super) fn read_modifiers(&self, mesh: &Value, cancel: Option<&AtomicBool>)
        -> Result<Option<MeshModifiers>, String> {
        let Some(data) = mesh["extras"].get(KEY) else { return Ok(None); };
        let options = settings(data)?;
        if !options.show_base && data["hash"] != self.modifier_hash(options, &data["base"], mesh, cancel)? {
            return Err("修改器基础或求值结果已变化，无法安全恢复。可应用以保留当前网格".into());
        }
        Ok(Some(options))
    }

    // 显示基础时的旧结果只作缓存。检查两份实际数据和当前静置权重，任一变化都按新基础重新求值。
    // 即使外部工具删除缓存访问器，也不能阻止作者继续编辑仍然有效的基础网格。
    pub(super) fn reusable_result(&self, node: usize, mesh: &Value, options: MeshModifiers,
        cancel: Option<&AtomicBool>) -> Result<bool, String> {
        let data = &mesh["extras"][KEY];
        let Some(result) = data.get("result") else { return Ok(false); };
        if self.json["nodes"][node].get("weights").unwrap_or(&mesh["weights"]) != &data["weights"] {
            return Ok(false);
        }
        let valid = self.modifier_hash(options, mesh, result, cancel)
            .is_ok_and(|hash| data["hash"] == hash);
        check_cancel(cancel)?;
        Ok(valid)
    }

    pub fn mesh_modifiers(&self, node: usize) -> Result<Option<MeshModifiers>, String> {
        let index = self.node(node)?.mesh.ok_or("节点没有网格")?;
        self.read_modifiers(object_at(&self.json, "meshes", index)?, None)
    }

    pub fn edit_mesh_modifiers(&mut self, node: usize, expected_mesh: usize, edit: MeshModifierEdit,
        evaluate: impl FnOnce(&mut Self, usize, MeshModifiers) -> Result<(), String>) -> Result<bool, String> {
        self.edit_mesh_modifiers_cancellable(node, expected_mesh, edit, &AtomicBool::new(false), evaluate)
    }

    /// 同一后台任务覆盖来源核验、全部修改器求值和最终校验，取消后不发布中间结果。
    pub fn edit_mesh_modifiers_cancellable(&mut self, node: usize, expected_mesh: usize,
        edit: MeshModifierEdit, cancel: &AtomicBool,
        evaluate: impl FnOnce(&mut Self, usize, MeshModifiers) -> Result<(), String>) -> Result<bool, String> {
        use MeshModifierEdit::*;
        check_cancel(Some(cancel))?;
        if self.node(node)?.mesh != Some(expected_mesh) { return Err("修改器目标网格已变化".into()); }
        let source = object_at(&self.json, "meshes", expected_mesh)?;
        let previous = source["extras"].get(KEY);
        // 应用已显示的结果只删除配方，即使配方失效，也绝不通过损坏的引用重新求值。
        let old = if edit == Apply { previous.and_then(|data| settings(data).ok()) }
            else { self.read_modifiers(source, Some(cancel))? };
        let desired = match edit {
            Set(options) if options.mirror_x || options.subdivisions > 0 => Some(options),
            _ => None,
        };
        if (edit == Apply && previous.is_none()) || (edit != Apply && desired == old) { return Ok(false); }
        let mut next = self.clone();
        if self.mesh_is_shared(expected_mesh)? {
            publish_node_resource(&mut next.json, node, expected_mesh, source.clone(), true, NodeResource::Mesh)?;
        }
        let index = next.node(node)?.mesh.ok_or("修改器目标网格已变化")?;
        let mesh = &mut next.json["meshes"][index];
        if mesh.get("extras").is_none() { mesh["extras"] = json!({}); }
        mesh["extras"].as_object_mut().ok_or("网格附加数据无效，无法保存修改器")?.remove(KEY);
        if edit != Apply && old.is_some_and(|v| !v.show_base) {
            restore(mesh, &source["extras"][KEY]["base"])?;
        }
        let mut record = desired.map(|v| json!({"version":1,"mirrorX":v.mirror_x,
            "subdivisions":v.subdivisions,"showBase":v.show_base}));
        let prior = &source["extras"][KEY];
        if let (Some(data), Some(settings), Some(previous)) = (&mut record, desired, old)
            && settings.show_base && !previous.show_base && (MeshModifiers { show_base: false, ..settings }) == previous {
            data["result"] = base_geometry(source)?;
            data["hash"] = prior["hash"].clone();
            data["weights"] = prior["weights"].clone();
        }
        let run = if edit == Apply { old.filter(|v| v.show_base) }
            else { desired.filter(|v| !v.show_base) };
        if let Some(mut options) = run {
            let base = record.as_ref().map(|_| base_geometry(mesh)).transpose()?;
            options.show_base = false;
            check_cancel(Some(cancel))?;
            let reuse = old.is_some_and(|o| o.show_base) && self.reusable_result(node, source, options, Some(cancel))?;
            if reuse {
                restore(mesh, &prior["result"])?;
            } else {
                evaluate(&mut next, index, options)?;
            }
            check_cancel(Some(cancel))?;
            if next.node(node)?.mesh != Some(index) { return Err("求值期间修改器网格被替换".into()); }
            let visible = object_at(&next.json, "meshes", index)?;
            let old_parts = list(source, "primitives")?;
            let new_parts = list(visible, "primitives")?;
            if old_parts.len() != new_parts.len() || visible["extras"].get(KEY).is_some()
                || old_parts.iter().zip(new_parts).any(|(a, b)| a.get("material") != b.get("material")) {
                return Err("修改器不能更换材质槽或嵌套求值".into());
            }
            if let (Some(data), Some(base)) = (&mut record, base) {
                data["hash"] = if reuse { prior["hash"].clone() }
                    else { json!(next.modifier_hash(options, &base, visible, Some(cancel))?) };
                data["weights"] = next.json["nodes"][node].get("weights").unwrap_or(&visible["weights"]).clone();
                data["base"] = base;
            }
        }
        let mesh = &mut next.json["meshes"][index];
        if let Some(data) = record { mesh["extras"][KEY] = data; }
        else if mesh["extras"].as_object().is_some_and(|map| map.is_empty()) {
            mesh.as_object_mut().ok_or("修改器目标网格无效")?.remove("extras");
        }
        check_cancel(Some(cancel))?;
        *self = next;
        Ok(true)
    }
}
