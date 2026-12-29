//! 主场景目录只占用顶级 extras。与旧 JSON 共用模型的字段读写和父子关系校验。
use feathrise_editor_assets::glb_metadata::{split_json, write_json_prefix};
use feathrise_editor_scene_model::placement_folders::{PlacementFolders, read_fields, write_fields};
use serde_json::{Value, json};

pub fn read_glb(bytes: &[u8]) -> Result<PlacementFolders, String> {
    let (raw, _) = split_json(bytes)?;
    let json: Value = serde_json::from_slice(raw).map_err(|error| error.to_string())?;
    read_root(&json)
}

/// 已打开的主场景直接借用原始 JSON，只有字节输入需要解包。
pub fn read_root(json: &Value) -> Result<PlacementFolders, String> {
    read_fields(&json["extras"])
}

pub fn write_glb(bytes: &[u8], folders: &PlacementFolders) -> Result<Vec<u8>, String> {
    let (raw, tail) = split_json(bytes)?;
    let mut json: Value = serde_json::from_slice(raw).map_err(|error| error.to_string())?;
    let extras = &mut json["extras"];
    if extras.is_null() {
        *extras = json!({});
    }
    let extras = extras
        .as_object_mut()
        .ok_or("场景 GLB 的 extras 不是可写入的对象")?;
    write_fields(extras, folders);
    let mut output = Vec::with_capacity(bytes.len());
    write_json_prefix(&mut output, &json, tail.len() as u64)?;
    output.extend_from_slice(tail);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::gltf::gltf::binary::Glb;
    use feathrise_editor_scene_model::placement_folders::{read_json, write_json};
    use feathrise_scene_content::ScenePlacementsAsset;
    use feathrise_scene_glb::{read_scene_placements, write_scene_placements_glb};
    use std::{borrow::Cow, sync::Arc};

    #[test]
    fn folders_round_trip_without_changing_gltf_placement_and_legacy_identities() {
        // 无成员的声明依然需要落盘并重开。
        let source = ScenePlacementsAsset {
            scene_id: feathrise_scene_content::SceneId("TEST-FOLDERS".to_owned()),
            ..Default::default()
        };
        let asset_path = "scenes/test/scene.glb";
        let glb = write_scene_placements_glb(&source, asset_path, None).unwrap();
        let mut names = Arc::new(PlacementFolders::default());
        let movement = names.prepare_move("独立模型", Some("小院")).unwrap().unwrap();
        movement.apply(&mut names, false).unwrap();
        assert!(read_glb(&glb).unwrap().is_empty());
        let modified = write_glb(&glb, &names).unwrap();
        assert_eq!(read_glb(&modified).unwrap(), *names);
        let adopted = read_scene_placements(&modified, asset_path).unwrap();
        assert_eq!(adopted.scene_id, source.scene_id);
        assert_eq!(adopted.placements, source.placements);
        let legacy = serde_json::to_vec(&write_json(&adopted, &names).unwrap()).unwrap();
        assert_eq!(read_json(&legacy).unwrap(), *names);
        assert!(serde_json::from_slice::<ScenePlacementsAsset>(&legacy).is_ok());
    }

    #[test]
    fn folder_edits_preserve_vendor_extras_scene_geometry_and_bin() {
        let scene: ScenePlacementsAsset = serde_json::from_value(json!({
            "schema_version": feathrise_scene_content::SCENE_SCHEMA_VERSION, "scene_id": "SCENE-folders",
            "placements": [{"id": "gate", "asset_target": {
                "kind": "cuboid", "size_mm": [1000, 1000, 1000], "color_srgb": [100, 120, 140],
                "roughness_milli": 500, "collision": true
            }, "translation": [0, 0, 0], "yaw_degrees": 0, "scale": [1, 1, 1]}]
        })).unwrap();
        let path = "scenes/小院/scene.glb";
        let bytes = write_scene_placements_glb(&scene, path, None).unwrap();
        let mut glb = Glb::from_slice(&bytes).unwrap();
        let mut original: Value = serde_json::from_slice(&glb.json).unwrap();
        original["extras"]["vendor"] = json!({"keep": [1, "原件"]});
        glb.json = Cow::Owned(serde_json::to_vec(&original).unwrap());
        let mut source = glb.to_vec().unwrap();
        // GLB 允许在 BIN 后保留应用自有块。目录变更不能移除第三方数据。
        let vendor = b"\x04\0\0\0VEND\x01\x02\x03\x04";
        source.extend_from_slice(vendor);
        let length = source.len() as u32;
        source[8..12].copy_from_slice(&length.to_le_bytes());
        let mut moved = Arc::new(PlacementFolders::default());
        let movement = moved.prepare_move("门楼", Some("小院")).unwrap().unwrap();
        movement.apply(&mut moved, false).unwrap();
        let changed = write_glb(&source, &moved).unwrap();
        assert_eq!(read_glb(&changed).unwrap(), *moved);
        assert_eq!(
            read_scene_placements(&changed, path).unwrap().placements,
            read_scene_placements(&source, path).unwrap().placements,
        );
        let restored = write_glb(&changed, &PlacementFolders::default()).unwrap();
        assert!(glb.bin.as_deref().is_some_and(|bin| !bin.is_empty()));
        for file in [&changed, &restored] {
            assert_eq!(Glb::from_slice(file).unwrap().bin, glb.bin);
            assert!(file.ends_with(vendor));
        }
        // 删除最后一条目录关系后，连同第三方扩展在内的整份 JSON 应恢复。
        let output = Glb::from_slice(&restored).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&output.json).unwrap(), original);
        original["extras"] = json!(["非对象"]);
        glb.json = Cow::Owned(serde_json::to_vec(&original).unwrap());
        assert!(write_glb(&glb.to_vec().unwrap(), &moved).is_err());
    }
}
