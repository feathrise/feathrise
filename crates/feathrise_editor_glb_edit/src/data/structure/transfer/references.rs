//! 资源字段只在这里枚举。检查、统计和重排都读取同一条目，字段位置使用相对 JSON Pointer。

use super::*;

mod fields;

const MATERIAL_EXTENSIONS: [(&str, &[&str]); 13] = [
    ("KHR_materials_anisotropy", &["anisotropyTexture"]),
    (
        "KHR_materials_clearcoat",
        &[
            "clearcoatTexture",
            "clearcoatRoughnessTexture",
            "clearcoatNormalTexture",
        ],
    ),
    (
        "KHR_materials_diffuse_transmission",
        &[
            "diffuseTransmissionTexture",
            "diffuseTransmissionColorTexture",
        ],
    ),
    ("KHR_materials_dispersion", &[]),
    ("KHR_materials_emissive_strength", &[]),
    ("KHR_materials_ior", &[]),
    (
        "KHR_materials_iridescence",
        &["iridescenceTexture", "iridescenceThicknessTexture"],
    ),
    (
        "KHR_materials_pbrSpecularGlossiness",
        &["diffuseTexture", "specularGlossinessTexture"],
    ),
    (
        "KHR_materials_sheen",
        &["sheenColorTexture", "sheenRoughnessTexture"],
    ),
    (
        "KHR_materials_specular",
        &["specularTexture", "specularColorTexture"],
    ),
    ("KHR_materials_transmission", &["transmissionTexture"]),
    ("KHR_materials_unlit", &[]),
    ("KHR_materials_volume", &["thicknessTexture"]),
];

const IMAGE_EXTENSIONS: [&str; 2] = ["KHR_texture_basisu", "EXT_texture_webp"];

fn extensions(value: &Value) -> Result<impl Iterator<Item = (&String, &Value)>, String> {
    let fields = value.get("extensions").map(|value| value.as_object().ok_or("扩展表不是对象")).transpose()?;
    Ok(fields.into_iter().flatten())
}

fn resource_pointer(value: &Value) -> bool {
    let Some(text) = value.as_str() else { return false; };
    let Some(path) = text.strip_prefix('#').unwrap_or(text).strip_prefix('/') else { return false; };
    let mut parts = path.split('/');
    parts.next().is_some_and(|key| TABLES.contains(&key))
        && parts.next().is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
}

/// 和 Blender 使用同一份内嵌清单。没有显式声明可重排的字段一律交由专门的引用处理器。
pub(in crate::data::structure) fn transfer_rule(kind: &str, key: &str) -> &'static Value {
    static FIELDS: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        let registry: Value = serde_json::from_str(feathrise_editor_core::GLB_FIELDS_JSON).expect("GLB 字段清单无效");
        assert_eq!(registry["revision"], 1);
        registry
    });
    &FIELDS["owners"][kind][key]
}

/// 已知配方中的序号只在原对象内有意义，修改器基础网格和材质轨道另有显式重映射。
/// 未知结构可能携带另一张表的编号，不能把它原样写入已有资源的目标。
pub(super) fn private_fields(kind: &str, value: &Value) -> Result<(), String> {
    fields::check(kind, value)?;
    let Some(extras) = value.get("extras") else { return Ok(()); };
    if extras.is_null() || extras.is_boolean() || extras.is_string() && !resource_pointer(extras) { return Ok(()); }
    for (key, property) in extras.as_object().ok_or("无法证明私有 /extras 不含文件索引")? {
        let safe = match (kind, key.as_str()) {
            ("accessors", "tag") => property.is_number() || property.is_string(),
            ("meshes", "targetNames") => true,
            (_, key) if key.starts_with("feathrise") || key.starts_with("FEATHRISE_") => {
                let rule = transfer_rule(kind, key);
                if let Some(versions) = rule["versions"].as_array() {
                    // 旧文件存在无版本的缓存记录，仍由原有的资源处理器决定是否可用。
                    let version = if key == "feathrise_scene_version" { Some(property) } else { property.get("version") };
                    if version.is_some_and(|v| !versions.contains(v)) {
                        return Err(format!("无法重映射未知版本 /extras/{key}"));
                    }
                }
                match rule["transfer"].as_str() {
                    Some("local" | "scene") => true,
                    Some("bool") => property.is_boolean(),
                    _ => false,
                }
            }
            _ => property.is_null() || property.is_boolean() || property.is_string() && !resource_pointer(property),
        };
        if !safe { return Err(format!("无法安全重映射私有引用 /extras/{key}")); }
    }
    Ok(())
}

pub(super) fn plain_kind(kind: &str, value: &Value) -> Result<(), String> {
    if let Some((name, _)) = extensions(value)?.next() {
        return Err(format!("无法安全重映射扩展 {name}"));
    }
    private_fields(kind, value)
}

/// 场景摆放有自己的身份和配方。文件内检查能读它，移植到另一个文件不能继承该身份。
pub(super) fn portable_node(node: &Value) -> Result<(), String> {
    plain_kind("nodes", node)?;
    if let Some(fields) = node["extras"].as_object() {
        for key in fields.keys() {
            if transfer_rule("nodes", key)["transfer"] == "scene" {
                return Err(format!("场景私有引用 /extras/{key} 无法独立重排"));
            }
        }
    }
    Ok(())
}

pub(super) fn asset(json: &Value) -> Result<(), String> {
    let asset = &json["asset"];
    plain(asset).map_err(|e| format!("asset {e}"))?;
    let fields = asset.as_object().ok_or("asset 不是对象")?;
    for (key, value) in fields {
        match key.as_str() {
            "version" | "minVersion" | "generator" | "copyright" if value.is_string() => {}
            "extras" | "extensions" => {}
            _ => return Err(format!("asset/{key} 字段格式未知，无法安全重映射")),
        }
    }
    Ok(())
}

pub(super) fn plain(value: &Value) -> Result<(), String> { plain_kind("", value) }

fn required(value: &Value, field: &str) -> Result<usize, String> {
    let slot = value.get(field).ok_or_else(|| format!("缺少 {field}"))?;
    index_value(slot).map_err(|_| format!("{field} 需要非负整数索引"))
}

/// 目录统计直接传入单条原始材质。图元是否使用本条材质不影响资源库内的真实引用。
pub fn visit_material_textures(
    material: &Value,
    mut visit: impl FnMut(&str, usize) -> Result<(), String>,
) -> Result<(), String> {
    let mut problem = None;
    let mut fields = |object: &Value, prefix: &str, names: &[&str]| -> Result<(), String> {
        if !object.is_object() {
            problem.get_or_insert(format!("{prefix} 不是材质对象"));
            return Ok(());
        }
        for name in names {
            let Some(info) = object.get(*name) else { continue; };
            let pointer = format!("{prefix}/{name}");
            match required(info, "index") {
                Ok(index) => visit(&format!("{pointer}/index"), index)?,
                Err(e) => { problem.get_or_insert(format!("{pointer} {e}")); }
            }
            if let Err(e) = private_fields("textureInfo", info) { problem.get_or_insert(format!("{pointer} {e}")); }
            let Ok(entries) = extensions(info) else {
                problem.get_or_insert(format!("{pointer}/extensions 不是对象"));
                continue;
            };
            for (extension, transform) in entries {
                if extension != "KHR_texture_transform" || !transform.is_object() {
                    problem.get_or_insert(format!("{pointer} 无法安全重映射扩展 {extension}"));
                } else if let Err(e) = plain_kind(extension, transform) { problem.get_or_insert(format!("{pointer} {e}")); }
            }
        }
        Ok(())
    };
    if let Some(pbr) = material.get("pbrMetallicRoughness") {
        fields(pbr, "/pbrMetallicRoughness", &["baseColorTexture", "metallicRoughnessTexture"])?;
    }
    fields(material, "", &["normalTexture", "occlusionTexture", "emissiveTexture"])?;
    let mut unsupported = None;
    for (name, extension) in extensions(material)? {
        if let Some((_, names)) = MATERIAL_EXTENSIONS.iter().find(|(key, _)| *key == name.as_str()) {
            fields(extension, &format!("/extensions/{name}"), names)?;
            if let Err(e) = plain(extension) { unsupported.get_or_insert(format!("{name} {e}")); }
        } else { unsupported.get_or_insert(format!("无法安全重映射材质扩展 {name}")); }
    }
    plain_kind("pbrMetallicRoughness", &material["pbrMetallicRoughness"])?;
    private_fields("materials", material)?;
    problem.or(unsupported).map_or(Ok(()), Err)
}

/// 主图与可选压缩图是两个真实引用，不能只取运行时偏好的那一份。
pub fn visit_texture_images(
    texture: &Value,
    mut visit: impl FnMut(&str, usize) -> Result<(), String>,
) -> Result<(), String> {
    let mut found = false;
    let mut problem = None;
    let mut image = |value: &Value, path: &str| -> Result<(), String> {
        found = true;
        match required(value, "source") {
            Ok(index) => visit(path, index),
            Err(e) => { problem.get_or_insert(format!("{path} {e}")); Ok(()) }
        }
    };
    if texture.get("source").is_some() { image(texture, "/source")?; }
    let mut unsupported = None;
    for (name, extension) in extensions(texture)? {
        if IMAGE_EXTENSIONS.contains(&name.as_str()) {
            image(extension, &format!("/extensions/{name}/source"))?;
            if let Err(e) = plain_kind(name, extension) { unsupported.get_or_insert(format!("{name} {e}")); }
        } else { unsupported.get_or_insert(format!("无法安全重映射纹理扩展 {name}")); }
    }
    private_fields("textures", texture)?;
    if let Some(problem) = problem.or(unsupported) { return Err(problem); }
    if !found { return Err("纹理缺少图像来源 source".into()); }
    Ok(())
}

/// 清理和依赖检查都要保留未挂接网格的变体引用。跨文件移植另外拒绝未迁移的根变体表。
pub(in crate::data::structure) fn primitive_materials(
    primitive: &Value, prefix: &str, mut visit: impl FnMut(String, usize) -> Result<(), String>,
) -> Result<(), String> {
    let mut problem = None;
    let mut material = |object: &Value, path: String| match required(object, "material") {
        Ok(index) => visit(path, index),
        Err(e) => { problem.get_or_insert(format!("{path} {e}")); Ok(()) }
    };
    if primitive.get("material").is_some() { material(primitive, format!("{prefix}/material"))?; }
    if let Some(variants) = primitive.pointer("/extensions/KHR_materials_variants") {
        let mappings = variants.get("mappings").and_then(Value::as_array).ok_or("材质变体缺少映射")?;
        let mut issue = plain_kind("KHR_materials_variants", variants).err();
        for (i, mapping) in mappings.iter().enumerate() {
            let field = format!("{prefix}/extensions/KHR_materials_variants/mappings/{i}/material");
            material(mapping, field)?;
            if let Err(e) = plain_kind("mappings", mapping) { issue.get_or_insert(format!("mappings[{i}] {e}")); }
        }
        if let Some(e) = issue { return Err(format!("KHR_materials_variants {e}")); }
    }
    problem.map_or(Ok(()), Err)
}

pub(in crate::data::structure) fn animation_pointer(channel: &Value) -> Result<Option<GlbResourceId>, String> {
    let Some(target) = channel.pointer("/target/extensions/KHR_animation_pointer") else { return Ok(None); };
    let path = target["pointer"].as_str().and_then(|s| s.strip_prefix('/')).ok_or("动画指针无效")?;
    let mut parts = path.split('/');
    let table = parts.next().unwrap_or_default();
    let Some(&kind) = TABLES.iter().find(|&&key| key == table) else {
        return Err(format!("无法核对动画指针 /{path}"));
    };
    let raw = parts.next().unwrap_or_default();
    let index = raw.parse::<usize>().ok().filter(|n| n.to_string() == raw)
        .ok_or_else(|| format!("动画指针 /{path} 的资源序号无效"))?;
    Ok(Some(GlbResourceId { kind, index }))
}

pub(super) const TABLES: [&str; 13] = [
    "accessors", "animations", "bufferViews", "buffers", "cameras", "images", "materials",
    "meshes", "nodes", "samplers", "scenes", "skins", "textures",
];

/// 先从不可变条目收集位置，再按位置重写它的副本。仅持有当前条目，复用共享依赖时无需再解析。
#[derive(Default)]
pub(super) struct References {
    pub fields: Vec<(String, GlbResourceId)>,
    // 仍属于源文件的直接引用，但所选另存不会保留对应缓存或闲置采样器。
    pub source_only: HashSet<usize>,
    pub issues: Vec<String>,
    pub extensions: BTreeSet<String>,
}

impl References {
    fn add(&mut self, field: impl Into<String>, kind: &'static str, index: usize) {
        self.fields.push((field.into(), GlbResourceId { kind, index }));
    }

    fn optional(&mut self, value: &Value, key: &str, kind: &'static str) {
        if value.get(key).is_some() { self.slot(format!("/{key}"), kind, &value[key]); }
    }

    fn slot(&mut self, path: String, kind: &'static str, value: &Value) {
        match index_value(value) {
            Ok(id) => self.add(path, kind, id),
            Err(e) => self.issues.push(format!("{path} {e}")),
        }
    }

    // 损坏的一个数组不能遮掉同一对象上其余能定位的引用。写入时仍会拒绝带问题的整个对象。
    fn entries<'a>(&mut self, value: &'a Value, key: &str) -> &'a [Value] {
        list(value, key).unwrap_or_else(|error| { self.issues.push(error); &[] })
    }

    fn array(&mut self, value: &Value, key: &str, kind: &'static str) {
        for (i, slot) in self.entries(value, key).iter().enumerate() {
            self.slot(format!("/{key}/{i}"), kind, slot);
        }
    }

    /// 诊断继续收集可识别的标准字段，移植则在任何未解析字段写入目标前拒绝整个条目。
    pub fn read(kind: &'static str, value: &Value, inspect: Option<&Value>, cancel: &AtomicBool) -> Result<Self, String> {
        active(cancel)?;
        let mut refs = Self::default();
        if let Err(error) = refs.collect(kind, value, inspect, cancel) {
            active(cancel)?;
            refs.issues.push(error);
        }
        Ok(refs)
    }

    fn collect(&mut self, kind: &'static str, value: &Value, inspect: Option<&Value>, cancel: &AtomicBool) -> Result<(), String> {
        if !value.is_object() { return Err("条目不是对象".into()); }
        if !matches!(kind, "materials" | "textures") && let Err(e) = plain_kind(kind, value) {
            self.issues.push(e);
        }
        match kind {
            "scenes" => self.array(value, "nodes", "nodes"),
            "nodes" => {
                self.array(value, "children", "nodes");
                if let Some(anchor) = value["extras"].get("feathrise_detached_anchor") {
                    self.slot("/extras/feathrise_detached_anchor".into(), "nodes", anchor);
                }
                self.optional(value, "skin", "skins");
                self.optional(value, "mesh", "meshes");
                if let Some(mesh) = value["extras"].get("feathrise_builtin_mesh") {
                    self.slot("/extras/feathrise_builtin_mesh".into(), "meshes", mesh);
                    if mesh != &value["mesh"] {
                        self.issues.push("场景配方 /extras/feathrise_builtin_mesh 与 /mesh 不一致".into());
                    }
                }
                self.optional(value, "camera", "cameras");
            }
            "skins" => {
                self.array(value, "joints", "nodes");
                self.optional(value, "skeleton", "nodes");
                self.optional(value, "inverseBindMatrices", "accessors");
            }
            "animations" => self.animation(value, cancel)?,
            "meshes" => {
                self.primitives(value, "", inspect, cancel)?;
                if let Some(recipe) = value["extras"].get(mesh::modifiers::KEY) {
                    for key in ["base", "result"] {
                        if let Some(saved) = recipe.get(key) {
                            let prefix = format!("/extras/{}/{key}", mesh::modifiers::KEY);
                            plain_kind("meshes", saved).map_err(|e| format!("{prefix} {e}"))?;
                            let first = self.fields.len();
                            self.primitives(saved, &prefix, inspect, cancel)
                                .map_err(|e| format!("修改器 {key} 网格无效，需先应用修改器。{e}"))?;
                            if key == "result" && recipe.get("base").is_none() {
                                self.source_only.extend(first..self.fields.len());
                            }
                        }
                    }
                }
            }
            "materials" => visit_material_textures(value, |path, index| {
                self.add(path, "textures", index);
                if value.pointer(path.strip_suffix("/index").unwrap_or(path))
                    .is_some_and(|info| info.pointer("/extensions/KHR_texture_transform").is_some()) {
                    self.extensions.insert("KHR_texture_transform".into());
                }
                Ok(())
            })?,
            "textures" => {
                self.optional(value, "sampler", "samplers");
                visit_texture_images(value, |field, index| {
                    self.add(field, "images", index);
                    Ok(())
                })?;
            }
            "images" => match (value.get("uri"), value.get("bufferView")) {
                (Some(uri), None) if uri.as_str().is_some_and(|s| !s.is_empty()) => {}
                (None, Some(_)) if value["mimeType"].as_str().is_some_and(|s| s.starts_with("image/")) =>
                    self.optional(value, "bufferView", "bufferViews"),
                _ => return Err("图像需提供唯一非空 uri，或嵌入的 bufferView 与有效 mimeType".into()),
            },
            "accessors" => {
                self.optional(value, "bufferView", "bufferViews");
                if let Some(sparse) = value.get("sparse") {
                    if let Err(e) = plain_kind("sparse", sparse) { self.issues.push(format!("/sparse {e}")); }
                    for key in ["indices", "values"] {
                        if let Err(e) = plain_kind(key, &sparse[key]) { self.issues.push(format!("/sparse/{key} {e}")); }
                        self.slot(format!("/sparse/{key}/bufferView"), "bufferViews", &sparse[key]["bufferView"]);
                    }
                }
            }
            "bufferViews" => self.add("/buffer", "buffers", required(value, "buffer")?),
            "buffers" | "samplers" => {}
            "cameras" => {
                for projection in ["perspective", "orthographic"] { plain_kind(projection, &value[projection])?; }
            }
            _ => return Err(format!("不支持的资源表 {kind}")),
        }
        for (name, _) in extensions(value)? { self.extensions.insert(name.clone()); }
        Ok(())
    }

    fn primitives(&mut self, mesh: &Value, prefix: &str, inspect: Option<&Value>, cancel: &AtomicBool) -> Result<(), String> {
        let primitives = mesh.get("primitives").and_then(Value::as_array).filter(|p| !p.is_empty())
            .ok_or("网格缺少图元 primitives")?;
        for (i, primitive) in primitives.iter().enumerate() {
            active(cancel)?;
            let path = format!("{prefix}/primitives/{i}");
            if let Err(error) = primitive_materials(primitive, &path, |field, index| {
                self.add(field, "materials", index);
                Ok(())
            }) { self.issues.push(format!("{path} {error}")); }
            if primitive.get("indices").is_some() {
                self.slot(format!("{path}/indices"), "accessors", &primitive["indices"]);
            }
            if let Err(error) = private_fields("primitives", primitive) { self.issues.push(format!("{path} {error}")); }
            let entries = extensions(primitive).inspect_err(|e| self.issues.push(format!("{path} {e}")));
            for (name, ext) in entries.into_iter().flatten() {
                if name == "KHR_draco_mesh_compression" {
                    self.slot(format!("{path}/extensions/{name}/bufferView"), "bufferViews", &ext["bufferView"]);
                }
                if let Some(root) = inspect && name == "KHR_materials_variants" {
                    let count = root["extensions"][name]["variants"].as_array().map_or(0, Vec::len);
                    for (mapping, value) in self.entries(ext, "mappings").iter().enumerate() {
                        let location = format!("{path}/extensions/{name}/mappings/{mapping}/variants");
                        let variants = self.entries(value, "variants");
                        if variants.is_empty() { self.issues.push(format!("{location} 缺少变体")); }
                        for (slot, index) in variants.iter().enumerate() {
                            if !index_value(index).is_ok_and(|id| id < count) {
                                self.issues.push(format!("{location}/{slot} 根变体 {index} 不存在"));
                            }
                        }
                    }
                } else {
                    self.issues.push(format!("{path} 无法安全重映射扩展 {name}"));
                }
            }
            self.attributes(&primitive["attributes"], &format!("{path}/attributes"));
            for (target, attributes) in self.entries(primitive, "targets").iter().enumerate() {
                self.attributes(attributes, &format!("{path}/targets/{target}"));
            }
        }
        Ok(())
    }

    fn attributes(&mut self, attributes: &Value, prefix: &str) {
        let Some(attributes) = attributes.as_object() else {
            self.issues.push(format!("{prefix} 不是属性表"));
            return;
        };
        for (key, slot) in attributes {
            let escaped = key.replace('~', "~0").replace('/', "~1");
            let path = format!("{prefix}/{escaped}");
            self.slot(path, "accessors", slot);
        }
    }

    fn animation(&mut self, clip: &Value, cancel: &AtomicBool) -> Result<(), String> {
        let samplers = self.entries(clip, "samplers");
        let mut used = HashSet::new();
        for (i, channel) in self.entries(clip, "channels").iter().enumerate() {
            active(cancel)?;
            if let Err(e) = plain_kind("channels", channel) { self.issues.push(format!("channels[{i}] {e}")); }
            match required(channel, "sampler") {
                Ok(sampler) if sampler < samplers.len() => { used.insert(sampler); }
                Ok(sampler) => self.issues.push(format!("channels[{i}].sampler 指向不存在的 samplers[{sampler}]")),
                Err(e) => self.issues.push(format!("channels[{i}] {e}")),
            }
            let pointer = match animation_pointer(channel) {
                Ok(pointer) => pointer,
                Err(e) => { self.issues.push(format!("channels[{i}]/target {e}")); continue; }
            };
            if let Some(id) = pointer {
                self.fields.push((format!("/channels/{i}/target/extensions/KHR_animation_pointer/pointer"), id));
                let target = &channel["target"];
                if let Err(e) = private_fields("target", target) { self.issues.push(format!("channels[{i}]/target {e}")); }
                for (name, object) in extensions(target)? {
                    if name != "KHR_animation_pointer" {
                        self.issues.push(format!("channels[{i}]/target 不支持扩展 {name}"));
                    } else if let Err(e) = plain_kind(name, object) {
                        self.issues.push(format!("channels[{i}]/target/{name} {e}"));
                    }
                }
            } else {
                if let Err(e) = plain_kind("target", &channel["target"]) { self.issues.push(format!("channels[{i}]/target {e}")); }
                self.slot(format!("/channels/{i}/target/node"), "nodes", &channel["target"]["node"]);
            }
        }
        for (i, sampler) in samplers.iter().enumerate() {
            active(cancel)?;
            if let Err(e) = plain_kind("animationSamplers", sampler) { self.issues.push(format!("samplers[{i}] {e}")); }
            let first = self.fields.len();
            for field in ["input", "output"] {
                self.slot(format!("/samplers/{i}/{field}"), "accessors", &sampler[field]);
            }
            if !used.contains(&i) { self.source_only.extend(first..self.fields.len()); }
        }
        for (key, node) in material_targets(clip)? {
            self.add(format!("/extras/{TRACKS}/{key}"), "nodes", node);
        }
        Ok(())
    }
}

pub(super) use feathrise_scene_content::SCENE_MOTION_MATERIAL_TRACKS_EXTRA as TRACKS;

/// 场景按摆放 ID 保存的材质轨道不会出现在模型通道中，跨文件传递时不能静默丢弃。
pub(in crate::data) fn check_transfer_metadata(kind: &str, value: &Value) -> Result<(), String> {
    plain_kind(kind, value)?;
    if kind == "animations" && let Some(tracks) = value["extras"].get(TRACKS) {
        let nodes = material_targets(value)?;
        if tracks.as_object().is_none_or(|table| table.len() != nodes.len())
            || nodes.iter().any(|(key, node)| *key != format!("node:{node}"))
        {
            return Err("材质轨道含场景摆放或非标准节点编号，无法独立迁移".into());
        }
    }
    Ok(())
}

pub(super) fn material_targets(clip: &Value) -> Result<Vec<(&str, usize)>, String> {
    let Some(tracks) = clip["extras"].get(TRACKS) else { return Ok(Vec::new()); };
    let tracks = tracks.as_object().ok_or("材质动画轨道表无效")?;
    tracks.keys().filter_map(|key| key.strip_prefix("node:").map(|raw| {
        raw.parse::<usize>().map(|node| (key.as_str(), node)).map_err(|_| format!("材质轨道 {key} 的节点号无效"))
    })).collect()
}

#[test]
fn registry_keeps_scene_ids_local_and_refuses_unknown_reference_formats() {
    use serde_json::json;
    let scene = json!({"extras":{"feathrise_scene_version":2,"feathrise_id":"box"}});
    assert!(private_fields("nodes", &scene).is_ok());
    assert!(portable_node(&scene).is_err());
    let anchored = json!({"extras":{"feathrise_detached_anchor":2}});
    assert!(private_fields("nodes", &anchored).is_ok());
    assert!(portable_node(&anchored).is_err());
    let order = json!({"slots":{"old":1},"created_extras":true});
    for scene in [json!({"extras":{"feathrise_detached_order":order}}), json!({"extras":{"feathrise_detached_nodes":true}})] {
        assert!(private_fields("scenes", &scene).is_ok());
    }
    assert!(portable_node(&json!({"extras":{"feathrise_joint":true,"feathrise_folder":true}})).is_ok());
    assert!(portable_node(&json!({"extras":{"feathrise_folder":1}})).is_err());
    assert!(private_fields("nodes", &json!({"extras":{"feathrise_scene_version":3}})).is_err());
    assert!(private_fields("nodes", &json!({"extras":{"feathriseFuture":"value"}})).is_err());
    assert!(private_fields("meshes", &json!({"extras":{"feathriseJoint":"Hips"}})).is_err());
    for version in [1, 2, 3] {
        let mesh = json!({"extras":{"feathriseModifiers":{"version":version}}});
        assert_eq!(private_fields("meshes", &mesh).is_ok(), version <= 2);
    }
}
