//! 三种交付模式均核对正式场景引用的模型及其外链。只在既有导出清单中寻址，不跟随工程外文件。

use super::{files::{Plan, SourceFile, read_bounded}, paths};
use crate::{build_process::BuildControl, project::Project, startup_document};
use bevy::asset::AssetPath;
use feathrise_editor_assets::{
    files::{decode_gltf_uri, gltf_uri::{self, GltfUri}},
    glb_metadata,
    json_fields::{AuthoredJsonDocument, authored_reference_document, visit_strings},
};
use feathrise_scene_content::{SCENE_CATALOG_ASSET_PATH, SceneCatalogAsset, SceneCatalogEntry, authoring_io::parse_json_bytes};
use std::{collections::{BTreeMap, BTreeSet}, path::Path};

pub(super) fn validate(project: &Project, plan: &Plan, control: &BuildControl) -> Result<(), String> {
    let roots = project.context.asset_roots.iter().map(|root| root.strip_prefix(&project.root)
        .map_err(|_| "资产根不属于工程")).collect::<Result<Vec<_>, _>>()?;
    let lookup = |root: usize, relative: &str| -> Result<&SourceFile, String> {
        paths::relative(Path::new(relative))?;
        let path = roots.get(root).ok_or("模型引用的资产根未登记")?.join(relative);
        plan.files.get(&path).ok_or_else(|| format!("导出清单缺少文件 {}", path.display()))
    };
    let read = |file: &SourceFile| read_bounded(&file.source, file.record.bytes, control);
    let catalog: SceneCatalogAsset = parse_json_bytes(&read(lookup(0, SCENE_CATALOG_ASSET_PATH)?)?)
        .map_err(|e| format!("场景目录不可读：{e}"))?;
    let startup = plan.files.get(Path::new(startup_document::FILE_NAME))
        .map(|file| startup_document::parse(&read(file)?, &project.id)).transpose()?;
    let selected = startup.as_ref().and_then(startup_document::Document::selected);
    let mut pending = BTreeSet::new();
    let mut scenes = BTreeMap::new();
    let mut manifests = BTreeSet::new();
    let by_id: BTreeMap<_, _> = catalog.scenes.iter().map(|scene| (scene.id.as_str(), scene)).collect();
    let queue_scene = |scene: &SceneCatalogEntry, pending: &mut BTreeSet<_>, manifests: &mut BTreeSet<_>, scenes: &mut BTreeMap<_, _>| {
        let path = scene.manifest_path();
        if !manifests.insert(path.clone()) { return; }
        pending.insert(path);
        // 早期空场景可没有摆放 JSON。显式采用 GLB 时不得回退到旧 JSON 或漏掉作品本身。
        let placements = scene.placements_path();
        if scene.placements_glb || lookup(0, &placements).is_ok() {
            scenes.insert(placements.clone(), scene.id.clone());
            pending.insert(placements);
        }
        pending.extend([scene.vegetation_path.clone(), scene.characters_path.clone()].into_iter().flatten());
    };
    for scene in &catalog.scenes {
        if scene.published || selected == Some(scene.id.as_str()) {
            queue_scene(scene, &mut pending, &mut manifests, &mut scenes);
        }
    }

    // 按引用到达的实际文件去重。同一模型的多个图元、材质和摆放共用一次检查，未引用草稿无需可加载。
    let mut visited = BTreeSet::new();
    let cancelled = || control.check().is_err();
    while let Some(reference) = pending.pop_first() {
        control.check()?;
        let asset = AssetPath::try_parse(&reference).map_err(|e| format!("无效工程资产路径 {reference}：{e}"))?;
        let root = match asset.source().as_str() {
            None => 0,
            Some(source) => (1..roots.len()).find(|i| source == format!("root{i}"))
                .ok_or_else(|| format!("资产来源未登记：{reference}"))?,
        };
        let owner = asset.path().to_str().ok_or("模型路径不是 UTF-8")?;
        let file = lookup(root, owner)?;
        if !visited.insert(&file.source) { continue; }
        let manifest = root == 0 && manifests.contains(owner);
        let scene_id = (root == 0).then(|| scenes.get(owner)).flatten();
        let model = gltf_uri::is_model(asset.path());
        let glb = asset.path().extension().is_some_and(|e| e.eq_ignore_ascii_case("glb"));
        let bytes = if scene_id.is_none() && glb {
            // 保留原始 GLB 含所有非标准块。校验只读首个 JSON 块，不解码或重导几何及嵌入贴图。
            paths::checked(&file.source, false)?;
            glb_metadata::json_prefix(&file.source, u64::from(u32::MAX), None)
                .map_err(|e| format!("无法读取模型 {reference}：{e}"))?.0
        } else {
            read(file)?
        };
        let json = if glb && scene_id.is_some() {
            glb_metadata::split_json(&bytes).map_err(|e| format!("无法读取场景 {reference}：{e}"))?.0
        } else { &bytes };
        if glb {
            // 主场景和独立模型共用 SDK 引用规则。交付只核验，禁止修补后改变作者原件或包内字节。
            feathrise_scene_content::validate_glb_json_references(json)
                .map_err(|e| format!("GLB 引用检查失败 {reference}：{e}"))?;
        }
        // 只遍历运行时真正可达的摆放。旧 JSON、内置几何及断开的历史节点按 SDK 同一套读取规则处理。
        if let Some(id) = scene_id {
            let records = feathrise_scene_content::read_scene_placements(&bytes, owner)
                .map_err(|e| format!("场景摆放 {owner} 无效：{e}"))?;
            if &records.scene_id != id { return Err(format!("场景摆放与目录身份不一致：{owner}")); }
            for record in records.placements {
                if let Some(controller) = record.asset_target.animation_controller() { pending.insert(controller.to_owned()); }
                if !record.asset_path.is_empty() { pending.insert(record.asset_path); }
            }
            if !model { continue; }
        }
        let text = std::str::from_utf8(json).map_err(|e| format!("{reference} 不是 UTF-8：{e}"))?;
        let kind = AuthoredJsonDocument::from_path(asset.path());
        visit_strings(text.trim_start_matches('\u{feff}'), None, &cancelled, |pointer, key, value, _| {
            if !model {
                if manifest && pointer.strip_prefix("/subscenes/")
                    .and_then(|tail| tail.strip_suffix("/source_scene_id")).is_some_and(|i| i.parse::<usize>().is_ok()) {
                    // 被引用的完整子场景即使没有独立发布也会装配。继续沿同一队列查找，避免重复读取同源实例。
                    let scene = by_id.get(value).ok_or_else(|| format!("目录缺少子场景 {value}"))?;
                    queue_scene(scene, &mut pending, &mut manifests, &mut scenes);
                } else if !matches!(key, "author_asset_path" | "preview_model") && kind.asset_field(key, pointer).is_some() {
                    let path = Path::new(value.split('#').next().unwrap_or_default());
                    if gltf_uri::is_model(path) || authored_reference_document(path) { pending.insert(value.to_owned()); }
                }
            } else if gltf_uri::is_resource(pointer) {
                if let Some(uri) = GltfUri::parse(owner, value)? {
                    // Bevy 先解码再解析 AssetPath；%23 等文件名不得被误当作子资产并通过交付检查。
                    let runtime = asset.resolve_embed_str(&decode_gltf_uri(value)?).map_err(|e| e.to_string())?;
                    if runtime.source() != asset.source() || runtime.path() != Path::new(&uri.resource) {
                        return Err(format!("模型外链与运行时解析路径不一致：{value}"));
                    }
                    lookup(root, &uri.resource)?;
                }
            }
            Ok(())
        }).map_err(|e| format!("检查模型依赖失败 {reference}：{e}"))?;
    }
    Ok(())
}
