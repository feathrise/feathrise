//! 读取冻结的基础色图。绘制只写命中图元的贴图，保留其材质的其他通道、采样器和共享实例。
use super::*;

/// KHR 扩展和材质节点也可能引用同一资源。不能只看当前图元里的基础色槽。
fn references(value: &Value, field: &str, id: usize) -> usize {
    match value {
        Value::Array(items) => items.iter().map(|item| references(item, field, id)).sum(),
        Value::Object(fields) => fields
            .iter()
            .map(|(key, item)| {
                usize::from(key == field && item.as_u64() == Some(id as u64))
                    + references(item, field, id)
            })
            .sum(),
        _ => 0,
    }
}

/// 画笔写入和场景采用都依据完整的材质、纹理、图片和缓冲视图引用链判断归属。
fn owned_image(json: &Value, texture: usize) -> Result<Option<(usize, usize)>, String> {
    if json.pointer("/buffers/0/uri").is_some() || references(&json["materials"], "index", texture) != 1 {
        return Ok(None);
    }
    let image = index_field(object_at(json, "textures", texture)?, "source")?;
    if references(&json["textures"], "source", image) != 1 { return Ok(None); }
    let Some(view) = object_at(json, "images", image)?.get("bufferView").map(index_value).transpose()?
        else { return Ok(None); };
    let target = object_at(json, "bufferViews", view)?;
    if target["buffer"] != 0 || target.get("extensions").is_some() || references(json, "bufferView", view) != 1 {
        return Ok(None);
    }
    Ok(Some((image, view)))
}

/// 仅收回已证实独占的 BIN 区间。保留所有下标和其他字节，镜像跨图元也不会逐笔累积旧图。
/// 遇到共享贴图、重叠视图、外链或绕过 bufferViews 的二进制扩展，回到公共写时复制路径。
fn replace_owned_image(
    json: &mut Value,
    binary: &mut Vec<u8>,
    texture: usize,
    png: &[u8],
) -> Result<bool, String> {
    let Some((image, view)) = owned_image(json, texture)? else { return Ok(false); };
    let target = object_at(json, "bufferViews", view)?;
    let views = list(json, "bufferViews")?;
    let start = target
        .get("byteOffset")
        .map(index_value)
        .transpose()?
        .unwrap_or(0);
    let end = start
        .checked_add(index_field(target, "byteLength")?)
        .ok_or("图像范围溢出")?;
    if end > binary.len() || start % 4 != 0 {
        return Ok(false);
    }
    let tail = end.next_multiple_of(4).min(binary.len());
    let next = start.checked_add(png.len()).ok_or("图像长度溢出")?;
    let next_tail = next.checked_next_multiple_of(4).ok_or("图像对齐长度溢出")?;
    let length = next_tail
        .checked_add(binary.len() - tail)
        .filter(|&n| u32::try_from(n).is_ok())
        .ok_or("图像超出 GLB 缓冲范围")?;
    let mut following = Vec::new();
    let mut embedded = 0;
    for (slot, other) in views.iter().enumerate().filter(|(_, v)| v["buffer"] == 0) {
        embedded += 1;
        if slot == view {
            continue;
        }
        let offset = other
            .get("byteOffset")
            .map(index_value)
            .transpose()?
            .unwrap_or(0);
        if offset >= tail {
            following.push((slot, offset));
        } else if offset
            .checked_add(index_field(other, "byteLength")?)
            .is_none_or(|last| last > start)
        {
            return Ok(false);
        }
    }
    if references(json, "buffer", 0) != embedded {
        return Ok(false);
    }
    let previous = binary.len();
    if length > previous {
        binary
            .try_reserve(length - previous)
            .map_err(|_| "画布贴图空间不足")?;
        binary.resize(length, 0);
    }
    binary.copy_within(tail..previous, next_tail);
    binary.truncate(length);
    binary[start..next].copy_from_slice(png);
    binary[next..next_tail].fill(0);
    for (slot, offset) in following {
        json["bufferViews"][slot]["byteOffset"] = json!(next_tail + (offset - tail));
    }
    json["bufferViews"][view]["byteLength"] = json!(png.len());
    json["images"][image]["mimeType"] = json!("image/png");
    Ok(true)
}

impl GlbStructure {
    /// 表面事务通常只追加资源。画笔可原位覆盖独占材质和 PNG，PNG 长度变化会移动其后所有视图。
    /// 按引用链和实际视图字节复核，避免共享材质串色或把其他对象的顶点一起改掉。
    pub(in crate::data::structure) fn verify_surface_assets(&self, next: &Self, mesh: usize) -> Result<(), String> {
        let prefix = |key| -> Result<bool, String> {
            Ok(list(&next.json, key)?.starts_with(list(&self.json, key)?))
        };
        for key in ["textures", "accessors", "samplers"] {
            if !prefix(key)? { return Err(format!("表面操作改写了已有的 {key}")); }
        }
        let appended = next.binary.starts_with(&self.binary) && prefix("bufferViews")? && prefix("images")?;
        if appended && prefix("materials")? { return Ok(()); }
        if self.mesh_is_shared(mesh)? { return Err("共享网格的表面资源必须写时复制".into()); }
        let parts = list(object_at(&self.json, "meshes", mesh)?, "primitives")?;
        let mut owned_images = BTreeMap::new();
        for (id, material) in list(&self.json, "materials")?.iter().enumerate() {
            let updated = object_at(&next.json, "materials", id)?;
            if material == updated && appended { continue; }
            let owned = parts.iter().any(|p| p["material"].as_u64() == Some(id as u64))
                && references(&self.json, "material", id) == 1;
            if material != updated && !owned { return Err("表面操作改写了共享或无关材质".into()); }
            if owned && !appended
                && let Some(texture) = material.pointer("/pbrMetallicRoughness/baseColorTexture/index")
                && let Some((image, view)) = owned_image(&self.json, index_value(texture)?)? {
                owned_images.insert(image, view);
            }
        }
        if appended { return Ok(()); }
        for (i, image) in list(&self.json, "images")?.iter().enumerate() {
            let updated = object_at(&next.json, "images", i)?;
            if image == updated { continue; }
            let mut expected = image.clone();
            if owned_images.contains_key(&i) { expected["mimeType"] = json!("image/png"); }
            if &expected != updated { return Err("表面操作改写了无关图片".into()); }
        }
        for (i, view) in list(&self.json, "bufferViews")?.iter().enumerate() {
            let updated = object_at(&next.json, "bufferViews", i)?;
            if view["buffer"] != 0 {
                if updated != view { return Err("表面操作改写了外链视图".into()); }
                continue;
            }
            let range = |item: &Value| -> Result<std::ops::Range<usize>, String> {
                let start = item.get("byteOffset").map(index_value).transpose()?.unwrap_or(0);
                let end = start.checked_add(index_field(item, "byteLength")?).ok_or("缓冲视图溢出")?;
                Ok(start..end)
            };
            let mut expected = view.clone();
            if let Some(offset) = updated.get("byteOffset") { expected["byteOffset"] = offset.clone(); }
            let old_bytes = self.binary.get(range(view)?).ok_or("原缓冲视图越界")?;
            let new_bytes = next.binary.get(range(updated)?).ok_or("新缓冲视图越界")?;
            if owned_images.values().any(|&id| id == i) {
                expected["byteLength"] = updated["byteLength"].clone();
            } else if old_bytes != new_bytes { return Err("表面操作改变了无关缓冲内容".into()); }
            if &expected != updated { return Err("表面操作改写了无关缓冲视图".into()); }
        }
        Ok(())
    }

    fn painted_primitive(
        &self,
        node: usize,
        expected: usize,
        part: usize,
    ) -> Result<&Value, String> {
        if self.node(node)?.mesh != Some(expected) {
            return Err("纹理目标的网格已变化".into());
        }
        object_at(
            object_at(&self.json, "meshes", expected)?,
            "primitives",
            part,
        )
    }

    /// 仅后台调用。无图时由画笔按基础色初始化。外链只读文档的冻结版本，写回始终内嵌。
    pub fn base_paint_source(
        &self,
        node: usize,
        mesh: usize,
        part: usize,
    ) -> Result<(Option<Vec<u8>>, [f32; 4], [u32; 2]), String> {
        let primitive = self.painted_primitive(node, mesh, part)?;
        let material = primitive
            .get("material")
            .map(index_value)
            .transpose()?
            .map(|i| object_at(&self.json, "materials", i))
            .transpose()?;
        let pbr = material.and_then(|m| m.get("pbrMetallicRoughness"));
        let color = pbr
            .and_then(|m| m.get("baseColorFactor"))
            .map(|v| serde_json::from_value::<[f32; 4]>(v.clone()).map_err(|e| e.to_string()))
            .transpose()?
            .unwrap_or([1.; 4]);
        let mut wrap = [10497; 2]; // glTF 未指定采样器时使用 REPEAT。
        let Some(info) = pbr.and_then(|m| m.get("baseColorTexture")) else {
            return Ok((None, color, wrap));
        };
        if info.get("texCoord").is_some_and(|v| v != 0) || info.get("extensions").is_some() {
            return Err("暂只支持未变换的 UV0 基础色贴图".into());
        }
        let texture = object_at(&self.json, "textures", index_field(info, "index")?)?;
        if texture.get("extensions").is_some() {
            return Err("该纹理扩展不能直接写入 PNG".into());
        }
        if let Some(slot) = texture.get("sampler") {
            let sampler = object_at(&self.json, "samplers", index_value(slot)?)?;
            for (value, key) in wrap.iter_mut().zip(["wrapS", "wrapT"]) {
                if let Some(raw) = sampler.get(key) {
                    *value = u32::try_from(index_value(raw)?).map_err(|_| "无效的采样器")?;
                }
            }
        }
        let image = object_at(&self.json, "images", index_field(texture, "source")?)?;
        let bytes = if let Some(uri) = image["uri"].as_str() {
            if uri.starts_with("data:") {
                super::super::preview::image_data_uri(uri)?.1
            } else {
                crate::data::external::frozen_resource(&self.external, uri)?
                    .0
                    .to_vec()
            }
        } else {
            let view = object_at(&self.json, "bufferViews", index_field(image, "bufferView")?)?;
            let offset = view
                .get("byteOffset")
                .map(index_value)
                .transpose()?
                .unwrap_or(0);
            let end = offset
                .checked_add(index_field(view, "byteLength")?)
                .ok_or("图片长度溢出")?;
            self.buffer(index_field(view, "buffer")?)?
                .get(offset..end)
                .ok_or("图片缓冲越界")?
                .to_vec()
        };
        Ok((Some(bytes), color, wrap))
    }

    /// 一笔跨多个图元也只发布一次工作网格。共享材质和共享网格分别按需写时复制。
    pub fn paint_base_textures(
        &mut self,
        node: usize,
        expected_mesh: usize,
        parts: Vec<(usize, Vec<u8>, bool)>,
    ) -> Result<bool, String> {
        if parts.is_empty() {
            return Ok(false);
        }
        let shared = self.mesh_is_shared(expected_mesh)?;
        let mut mesh = object_at(&self.json, "meshes", expected_mesh)?.clone();
        let mut draft = self.json.clone();
        let mut output = self.append_output()?;
        for (part, png, erased) in parts {
            let primitive = self.painted_primitive(node, expected_mesh, part)?;
            if primitive["attributes"].get("TEXCOORD_0").is_none() {
                return Err("请先展开 UV".into());
            }
            let slot = primitive.get("material").map(index_value).transpose()?;
            let mut material = slot
                .map(|i| object_at(&self.json, "materials", i).cloned())
                .transpose()?
                .unwrap_or_else(
                    || json!({"name":"手绘材质","pbrMetallicRoughness":{"metallicFactor":0.0}}),
                );
            let exclusive =
                slot.filter(|&index| !shared && references(&self.json, "material", index) == 1);
            let info = &material["pbrMetallicRoughness"]["baseColorTexture"];
            let previous = info.get("index").map(index_value).transpose()?;
            if crate::data::external::image_mime("", &png) != Some("image/png") {
                return Err("手绘贴图需要 PNG".into());
            }
            let texture = match previous {
                Some(index)
                    if exclusive.is_some()
                        && replace_owned_image(&mut draft, &mut output.bytes, index, &png)? =>
                {
                    index
                }
                _ => {
                    let texture = add_base_texture(&mut draft, &mut output.bytes, &png)?;
                    if let Some(sampler) = previous
                        .and_then(|i| self.json["textures"][i].get("sampler"))
                        .cloned()
                    {
                        draft["textures"][texture]["sampler"] = sampler;
                    }
                    texture
                }
            };
            let pbr = &mut material["pbrMetallicRoughness"];
            pbr["baseColorTexture"]["index"] = json!(texture);
            // 已把基础色乘入画布像素。旧的程序节点不再能重建手绘后的结果。
            pbr["baseColorFactor"] = json!([1, 1, 1, 1]);
            if erased && material["alphaMode"].as_str().unwrap_or("OPAQUE") == "OPAQUE" {
                material["alphaMode"] = json!("BLEND");
            }
            if let Some(extras) = material.get_mut("extras").and_then(Value::as_object_mut) {
                extras.remove("feathriseMaterialNodes");
            }
            let index = if let Some(index) = exclusive {
                draft["materials"][index] = material;
                index
            } else {
                let index = list(&draft, "materials")?.len();
                push(&mut draft, "materials", material);
                index
            };
            mesh["primitives"][part]["material"] = json!(index);
        }
        publish_node_mesh(&mut draft, node, expected_mesh, mesh, shared)?;
        self.adopt_output(draft, output)?;
        Ok(true)
    }
}
