//! 整件副本保留 GLB 原字节与同目录相对路径。预览、独占发布、加载后回填共用一份原件和外链票据。

use bevy::{asset::{AssetPath, uuid::Uuid}, tasks::AsyncComputeTaskPool};
use feathrise_editor_animation_model::data::{GlbExternalSnapshot, file_matches_bytes};
use feathrise_editor_assets::{
    files::{AssetFileSnapshot, atomic_create, decode_gltf_uri, gltf_uri::GltfUri, read_source_bytes, safe_asset_path},
    glb_metadata::split_json,
    json_fields::{placement_asset_field, visit_strings},
};
use feathrise_editor_scene_files::{check_frozen_source, source_path};
use feathrise_editor_scene_model::source_glbs::OriginalGlb;
use feathrise_scene_content::{ContentAuthorLock, ScenePlacementAssetTarget, unique_json::UniqueValue};
use feathrise_scene_glb::references::validate_document;
use serde_json::Value;
use std::{collections::BTreeMap, path::{Path, PathBuf}, sync::{Arc, atomic::{AtomicBool, Ordering}}};

pub(super) struct Plan {
    root: PathBuf,
    source: String,
    pub(super) destination: String,
    original: OriginalGlb,
    external: GlbExternalSnapshot,
    authored: Vec<AssetFileSnapshot>,
}

/// 在读取外链前核对资产根。Bevy 解码后再解析子资产标签，不能把两种寻址不同的路径当作同一份外链。
fn inspect(
    bytes: &[u8], source: &str, target: &ScenePlacementAssetTarget, cancel: &AtomicBool,
) -> Result<BTreeMap<String, bool>, String> {
    let (json, _) = split_json(bytes)?;
    let UniqueValue(document) = serde_json::from_slice(json).map_err(|error| format!("GLB JSON 无效：{error}"))?;
    validate_document(&document)?;
    check_binding(&document, target)?;
    let owner = AssetPath::from(PathBuf::from(source));
    // 标准 URI 已由 GlbExternalSnapshot 冻结。仅额外冻结不属于该协议的作者外链。
    let mut shared = BTreeMap::new();
    for field in ["buffers", "images"] {
        for entry in document[field].as_array().into_iter().flatten() {
            current(cancel)?;
            let Some(value) = entry.get("uri") else { continue; };
            let uri = value.as_str().ok_or("GLB 外链 URI 不是字符串")?;
            let Some(link) = GltfUri::parse(source, uri)? else { continue; };
            let runtime = owner.resolve_embed_str(&decode_gltf_uri(uri)?).map_err(|error| error.to_string())?;
            if runtime.source() != owner.source() || runtime.path() != Path::new(&link.resource) {
                return Err(format!("模型外链与运行时解析路径不一致：{uri}"));
            }
            shared.insert(link.resource, false);
        }
    }
    if let Some(controller) = target.animation_controller() { shared.entry(controller.to_owned()).or_insert(true); }
    for node in document["nodes"].as_array().into_iter().flatten() {
        current(cancel)?;
        let Some(fields) = node["extras"].get("feathrise_placement") else { continue; };
        let fields = fields.as_str().ok_or("摆放附加字段不是 JSON 字符串，无法核对外链")?;
        visit_strings(fields, None, &|| cancel.load(Ordering::Acquire), |field, _, path, _| {
            if placement_asset_field(field).is_some() && !path.is_empty() {
                // 摆放的子资产目标是独立字段。这里始终是实体路径，包括文件名中的井号。
                shared.entry(path.to_owned()).or_insert(true);
            }
            Ok(())
        })?;
    }
    Ok(shared)
}

/// 网格与图元的材质槽来自摆放，允许覆盖原材质。只核对原编号能否加载，绝不降级为 Scene0。
fn check_binding(document: &Value, target: &ScenePlacementAssetTarget) -> Result<(), String> {
    use ScenePlacementAssetTarget::{Mesh, Primitive, Scene};
    target.validate()?;
    let check = |mesh: u32, primitive: usize, material: Option<u32>| {
        let entry = &document["meshes"][mesh as usize]["primitives"][primitive];
        if !entry.is_object() { return Err(format!("找不到网格 {mesh} 的图元 {primitive}")); }
        let attributes = &entry["attributes"];
        if attributes.get("JOINTS_0").is_some() || attributes.get("WEIGHTS_0").is_some() {
            return Err(format!("网格 {mesh} 的图元 {primitive} 带有蒙皮，不能作为静态图元独立加载"));
        }
        if let Some(index) = material && !document["materials"][index as usize].is_object() {
            return Err(format!("网格 {mesh} 的图元 {primitive} 找不到材质 {index}"));
        }
        Ok(())
    };
    match target {
        Scene { .. } if !document["scenes"][0].is_object() => Err("外链模型缺少摆放绑定的 Scene0".into()),
        Scene { .. } => Ok(()),
        Primitive { mesh, primitive, material, .. } => check(*mesh, *primitive as usize, *material),
        Mesh { mesh, materials, .. } => {
            if document["meshes"][*mesh as usize]["primitives"].as_array().map(Vec::len) != Some(materials.as_slice().len()) {
                return Err(format!("网格 {mesh} 的图元和摆放材质槽数量不一致"));
            }
            materials.as_slice().iter().enumerate().try_for_each(|(index, material)| check(*mesh, index, *material))
        }
        _ => Err("内置几何没有可复制的外链 GLB".into()),
    }
}

fn current(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) { Err("已取消创建摆放副本".into()) } else { Ok(()) }
}

impl Plan {
    pub(super) async fn preview(
        root: PathBuf, source: String, target: ScenePlacementAssetTarget, cancel: Arc<AtomicBool>,
    ) -> Result<(Self, Vec<String>), String> {
        current(&cancel)?;
        let path = source_path(&root, &source)?;
        let canonical = path.canonicalize().map_err(|error| format!("无法打开源 GLB：{error}"))?;
        let bytes = Arc::new(read_source_bytes(&path, "摆放源 GLB")?);
        let input = bytes.clone();
        let owner = source.clone();
        let signal = cancel.clone();
        let shared = AsyncComputeTaskPool::get().spawn(async move { inspect(&input, &owner, &target, &signal) }).await?;
        let asset_root = root.canonicalize().map_err(|error| format!("无法解析资产根：{error}"))?;
        let mut authored = Vec::new();
        for (relative, &needs_snapshot) in &shared {
            current(&cancel)?;
            let actual = safe_asset_path(&root, relative)?.canonicalize()
                .map_err(|error| format!("无法打开外链 {relative}：{error}"))?;
            if !actual.starts_with(&asset_root) { return Err(format!("模型外链越出资产根：{relative}")); }
            if needs_snapshot { authored.push(AssetFileSnapshot::capture(&root, relative.clone())?); }
        }
        current(&cancel)?;
        let external = GlbExternalSnapshot::capture_async(&path, bytes.clone()).await?;
        // 同名的缺失引用也不能被动接上此副本。预览生成唯一短后缀，确认后绝不静默换名。
        let stem = path.file_stem().and_then(|name| name.to_str()).ok_or("源 GLB 文件名无效")?;
        let filename = format!("{stem}_copy_{:08x}.glb", Uuid::new_v4().as_u128() as u32);
        let destination = Path::new(&source).with_file_name(filename).to_string_lossy().replace('\\', "/");
        let plan = Self { root, source, destination, original: OriginalGlb { canonical, bytes }, external, authored };
        plan.verify_source(&cancel)?;
        Ok((plan, shared.into_keys().collect()))
    }

    fn verify_source(&self, cancel: &AtomicBool) -> Result<(), String> {
        current(cancel)?;
        let path = source_path(&self.root, &self.source)?;
        for file in &self.authored {
            current(cancel)?;
            if &AssetFileSnapshot::capture(&self.root, file.relative().to_owned())? != file {
                return Err(format!("摆放外链已变化：{}", file.relative()));
            }
        }
        check_frozen_source(&path, &self.original, &self.external)?;
        current(cancel)
    }

    pub(super) fn publish(&self, cancel: &AtomicBool) -> Result<(), String> {
        current(cancel)?;
        let _lock = ContentAuthorLock::acquire(&self.root)?;
        let destination = safe_asset_path(&self.root, &self.destination)?;
        let source = source_path(&self.root, &self.source)?;
        if source.canonicalize().ok().as_ref() != Some(&self.original.canonical) {
            return Err("源 GLB 的所在目录已变化".into());
        }
        // 预览和确认之间可能有其他程序占用同名文件。最后的独占创建仍由 atomic_create 保证。
        if destination.try_exists().map_err(|error| error.to_string())? {
            return Err(format!("副本目标已被占用：{}", self.destination));
        }
        atomic_create(&destination, &self.original.bytes, || self.verify_source(cancel))
    }

    pub(super) fn verify_loaded(&self, cancel: &AtomicBool) -> Result<(), String> {
        self.verify_source(cancel)?;
        let path = source_path(&self.root, &self.destination)?;
        if !file_matches_bytes(&path, &self.original.bytes).map_err(|error| error.to_string())? {
            return Err("副本在加载期间已被外部修改".into());
        }
        current(cancel)
    }
}
