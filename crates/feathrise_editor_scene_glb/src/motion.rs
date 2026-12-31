//! 主场景动画与 GLB 的转换。打开、保存与目录刷新沿用现有后台任务和同一份外链快照。

mod reader;
mod writer;
#[cfg(test)]
mod tests;

use feathrise_editor_glb_edit::data::{AnimationDocument, CapturedGlb, Clip, GlbExternalSnapshot, GlbStructure};
use feathrise_editor_assets::glb_metadata::split_json;
use feathrise_editor_scene_model::{
    motion::{
        EditableClip, MotionRegion, OWNER, SCENE_ANIMATION_DRAFT_EXTRA, SceneClip, SceneMotionCollider,
        SceneMotionDocument, SceneMotionTiming, SceneMotionTrack, project_channel, valid_clip_text,
    },
    tree::{main_file::MainFile, mounted::MountedFile},
};
use feathrise_scene_content::{
    SCENE_MOTION_MATERIAL_TRACKS_EXTRA as MATERIALS, SceneMotionMaterialTrack, SceneMotionMaterialTracks, ScenePlacementsAsset,
    authoring_io::bytes_hash,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, HashSet}, path::Path, sync::Arc};

const SCENE_ID: &str = "feathrise_scene_id";
const DURATION: &str = "feathrise_duration";
const PLAYBACK: &str = "feathrise_playback";
const AUTO_PLAY: &str = "feathrise_autoplay";
const TRIGGERS: &str = "feathrise_motion_triggers";
const COLLIDER: &str = "feathrise_motion_collider";
const CLIP_ID: &str = "feathrise_clip_id";
const DRAFTS: &str = "feathrise_scene_animation_drafts";

#[derive(Serialize, Deserialize)]
struct EmptySceneAnimation {
    #[serde(default)]
    id: Option<String>,
    name: String,
    #[serde(flatten)]
    timing: SceneMotionTiming,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    regions: Vec<MotionRegion>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    feathrise_material_tracks: feathrise_scene_content::SceneMotionMaterialTracks,
}

/// 生产读取传入已冻结的外链。同步采集仅供夹具和验收使用。
pub trait SceneMotionGlb: Sized {
    #[cfg(any(test, feature = "validation", feature = "test-support"))]
    fn from_glb(path: &Path, bytes: Vec<u8>, placements: &ScenePlacementsAsset) -> Result<Self, String>;

    fn from_glb_frozen(path: &Path, bytes: Vec<u8>, placements: &ScenePlacementsAsset,
        external: GlbExternalSnapshot) -> Result<Self, String>;

    /// 捕获时只认同一次校验的原件和外链，不能凭共享磁盘字节传入可编辑的草稿。
    fn from_captured_glb(source: &CapturedGlb, placements: &ScenePlacementsAsset) -> Result<Self, String>;

    /// 整份场景保存只复制和重写一次 GLB，其他文件动画和原始缓冲按原样带回。
    fn encode_glb(&self, path: &Path, bytes: Vec<u8>, placements: &ScenePlacementsAsset,
        placements_changed: bool) -> Result<(Vec<u8>, Self), String>;

    /// 即使文件没有动画，保存后的节点、网格及灯光目录也必须与实际写出的 GLB 同步。
    fn refresh_file(&self, path: &Path, bytes: &[u8], placements: &ScenePlacementsAsset) -> Result<Self, String>;
}

impl SceneMotionGlb for SceneMotionDocument {
    #[cfg(any(test, feature = "validation", feature = "test-support"))]
    fn from_glb(
        path: &Path,
        bytes: Vec<u8>,
        placements: &ScenePlacementsAsset,
    ) -> Result<Self, String> {
        let external = bevy::tasks::block_on(GlbExternalSnapshot::capture_async(path, Arc::new(bytes.clone())))?;
        Self::from_glb_frozen(path, bytes, placements, external)
    }

    fn from_glb_frozen(
        path: &Path,
        bytes: Vec<u8>,
        placements: &ScenePlacementsAsset,
        external: GlbExternalSnapshot,
    ) -> Result<Self, String> {
        let file = MountedFile::from_scene_bytes(path, &bytes)?;
        let glb = open_frozen(&external, bytes)?;
        reader::read(file, &glb, placements, external)
    }

    fn from_captured_glb(source: &CapturedGlb, placements: &ScenePlacementsAsset) -> Result<Self, String> {
        let glb = source.document();
        let file = MountedFile::from_scene_bytes(glb.source_path(), glb.disk_bytes())?;
        check_writable(glb)?;
        reader::read(file, glb, placements, source.external().clone())
    }

    fn encode_glb(
        &self,
        path: &Path,
        bytes: Vec<u8>,
        placements: &ScenePlacementsAsset,
        placements_changed: bool,
    ) -> Result<(Vec<u8>, Self), String> {
        let input = self.encoding_input();
        let glb = match input.external {
            Some(external) => open_frozen(external, bytes)?,
            None => AnimationDocument::from_glb_bytes(path, bytes)?,
        };
        let ids = placements.placements.iter().map(|record| record.id.as_str()).collect();
        let nodes = placement_nodes(glb.source_structure().json(), &ids);
        check_targets(input.clips, glb.source_structure().json(), &nodes, placements)?;
        let saved = writer::encode(&glb, placements.scene_id.as_str(), input, &nodes, &ids, placements_changed)?;
        let file = MainFile::new_with_previous(MountedFile::from_scene_bytes(path, &saved.bytes)?,
            &nodes, self.main_file().map(Arc::as_ref));
        Ok((saved.bytes, self.with_encoded_motion(file, saved.original, &ids, saved.has_saved_animation)))
    }

    fn refresh_file(&self, path: &Path, bytes: &[u8], placements: &ScenePlacementsAsset) -> Result<Self, String> {
        let (json, _) = split_json(bytes)?;
        let json: Value = serde_json::from_slice(json).map_err(|error| error.to_string())?;
        let ids = placements.placements.iter().map(|record| record.id.as_str()).collect();
        let nodes = placement_nodes(&json, &ids);
        check_targets(self.encoding_input().clips, &json, &nodes, placements)?;
        let file = MainFile::new_with_previous(MountedFile::from_scene_bytes(path, bytes)?,
            &nodes, self.main_file().map(Arc::as_ref));
        Ok(self.with_refreshed_file(file))
    }
}

fn open_frozen(external: &GlbExternalSnapshot, bytes: Vec<u8>) -> Result<AnimationDocument, String> {
    let glb = external.open_document(bytes)?;
    check_writable(&glb)?;
    Ok(glb)
}

fn check_writable(glb: &AnimationDocument) -> Result<(), String> {
    if glb.read_only { return Err("动画需要可写入的 GLB 缓冲".into()); }
    Ok(())
}

fn scene_marker(json: &Value, scene_id: &str) -> Option<usize> {
    let default = usize::try_from(json["scene"].as_u64().unwrap_or(0)).ok()?;
    json["scenes"][default]["nodes"].as_array()?.iter()
        .filter_map(|index| usize::try_from(index.as_u64()?).ok())
        .find(|&index| json["nodes"][index]["extras"][SCENE_ID].as_str() == Some(scene_id))
}

fn default_scene(json: &Value) -> usize {
    json["scene"].as_u64().and_then(|n| usize::try_from(n).ok()).unwrap_or(0)
}

fn placement_nodes(json: &Value, ids: &HashSet<&str>) -> BTreeMap<usize, String> {
    let indices = |list: &Value| list.as_array().into_iter().flatten()
        .filter_map(|i| usize::try_from(i.as_u64()?).ok()).collect::<Vec<_>>();
    let mut pending = indices(&json["scenes"][default_scene(json)]["nodes"]);
    let mut result = BTreeMap::new();
    let mut seen = HashSet::new();
    while let Some(index) = pending.pop() {
        if !seen.insert(index) { continue; }
        let node = &json["nodes"][index];
        pending.extend(indices(&node["children"]));
        let light = node["extensions"]["KHR_lights_punctual"]["light"].as_u64()
            .and_then(|i| usize::try_from(i).ok()).and_then(|i| json["extensions"]["KHR_lights_punctual"]["lights"][i]["type"].as_str());
        // SDK 只把默认场景中的具名网格、可识别灯具或有显式身份的节点读成摆放。
        // 同名空节点、骨骼以及其他场景中复用的节点仍保留原 GLB 身份。
        let id = node["extras"]["feathrise_id"].as_str().map(str::to_owned).or_else(|| {
            let name = node["name"].as_str().filter(|name| !name.is_empty())?;
            (node["mesh"].is_u64() || matches!(light, Some("point" | "spot")))
                .then(|| format!("glb-{}", bytes_hash(name.as_bytes())))
        });
        if let Some(id) = id.filter(|id| ids.contains(id.as_str())) { result.insert(index, id); }
    }
    result
}

fn material_targets<'a>(json: &Value, nodes: &BTreeMap<usize, String>, placements: &'a ScenePlacementsAsset)
    -> HashSet<&'a str>
{
    let mut targets: HashSet<_> = placements.placements.iter().filter(|record| record.supports_scene_motion_material())
        .map(|record| record.id.as_str()).collect();
    let mut seen = HashSet::new();
    for (&index, id) in nodes {
        let node = &json["nodes"][index];
        if !seen.insert(id.as_str()) || !SceneMotionMaterialTrack::supports_node(node["mesh"].is_u64(),
            !node["skin"].is_null(), node["extras"]["feathrise_placement"].as_str())
        {
            targets.remove(id.as_str());
        }
    }
    targets.retain(|id| seen.contains(id));
    targets
}

fn check_targets(clips: &[SceneClip], json: &Value, nodes: &BTreeMap<usize, String>, placements: &ScenePlacementsAsset)
    -> Result<(), String>
{
    // 目标已移出活动场景或出现重复 ID 时，不能跳过关键帧，也不能任意选一个同名对象。
    let mut unique = HashSet::new();
    let mut duplicate = HashSet::new();
    for id in nodes.values().map(String::as_str) {
        if !unique.insert(id) { duplicate.insert(id); }
    }
    let mut targets = None;
    for track in clips.iter().flat_map(|item| item.tracks()) {
        let id = track.placement_id.as_str();
        if track.has_transform_keys() && (!unique.contains(id) || duplicate.contains(id)) {
            return Err(format!("场景动画的变换目标 {id} 不存在或重复，请恢复摆放或先处理引用它的关键帧"));
        }
        if track.material.is_empty() { continue; }
        let targets = targets.get_or_insert_with(|| material_targets(json, nodes, placements));
        check_material(id, &track.material, targets)?;
    }
    Ok(())
}

fn check_material(id: &str, material: &SceneMotionMaterialTrack, targets: &HashSet<&str>) -> Result<(), String> {
    if !targets.contains(id) {
        return Err(format!("场景动画的材质目标 {id} 不存在、重复或不支持材质动画"));
    }
    material.validate().map_err(|error| format!("摆放 {id}：{error}"))
}

fn placement_channel<'a>(channel: &Value, nodes: &'a BTreeMap<usize, String>) -> Option<(&'a String, &'static str)> {
    let target = &channel["target"];
    let id = nodes.get(&usize::try_from(target["node"].as_u64()?).ok()?)?;
    let path = ["translation", "rotation", "scale"].into_iter().find(|&path| target["path"] == path)?;
    Some((id, path))
}

fn read_binding(json: &Value, source_index: usize, nodes: &BTreeMap<usize, String>) -> EditableClip {
    let clip = &json["animations"][source_index];
    let channels = clip["channels"].as_array().into_iter().flatten().map(|channel| {
        // 只有活动摆放的 TRS 可按稳定 ID 重绑。其他场景、骨骼和扩展通道连同原节点号一起核对。
        let id = placement_channel(channel, nodes).map(|(id, _)| id);
        let fingerprint = if id.is_some() {
            let mut normalized = channel.clone();
            normalized["target"]["node"] = Value::Null;
            normalized.to_string()
        } else {
            channel.to_string()
        };
        (id.cloned(), Sha256::digest(fingerprint).into())
    }).collect();
    EditableClip {
        source_index,
        name: clip["name"].as_str().map(Arc::from),
        owned: clip["extras"][OWNER].as_bool() == Some(true),
        samplers: Sha256::digest(clip["samplers"].to_string()).into(),
        channels,
    }
}

#[test]
fn vendor_chunk_without_bin_preserves_scene_selection_on_open_and_refresh() {
    let path = Path::new("scenes/fixture/scene.glb");
    let placements = ScenePlacementsAsset::default();
    let json = json!({
        "asset":{"version":"2.0"}, "scene":1, "scenes":[{"nodes":[0]},{"nodes":[1]}],
        "nodes":[{"name":"引用节点"},{"name":"主场景节点"}]
    });
    // 省略 BIN 后，厂商块直接跟在 JSON 后面。目录仍须保留原始字节的统计摘要。
    let vendor = b"\x04\0\0\0VEND\x01\x02\x03\x04";
    let mut bytes = Vec::new();
    feathrise_editor_assets::glb_metadata::write_json_prefix(&mut bytes, &json, vendor.len() as u64).unwrap();
    bytes.extend_from_slice(vendor);
    let check = |file: &MountedFile, scene| {
        let index = &file.index;
        assert!(index.disk_summary.is_some());
        assert_eq!(index.get(index.scene_zero().start).unwrap().index, scene);
        assert!(index.is_scene_zero_row(index.node_row(scene).unwrap()));
    };
    check(&MountedFile::from_bytes(path, &bytes).unwrap(), 0);
    let mut motion = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    check(&motion.main_file().unwrap().file, 1);
    motion.create("待保存").unwrap();
    let refreshed = motion.refresh_file(path, &bytes, &placements).unwrap();
    check(&refreshed.main_file().unwrap().file, 1);
    assert_eq!(refreshed.clip_name(), Some("待保存"));
    assert!(refreshed.dirty);
}
