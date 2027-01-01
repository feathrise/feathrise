//! 建筑预设与院落模板在同一作者锁下互查引用，避免先删后写留下失效的印章。

use std::path::{Path, PathBuf};
use feathrise_editor_assets::files::{publish_json_edit, read_json_for_edit, read_scene_catalog, safe_asset_path};
use feathrise_editor_building_model::preset_reference_names;
use feathrise_editor_assets::preset_catalog::PresetCatalog;
use feathrise_scene_content::{
    COURTYARD_PRESET_CATALOG_ASSET_PATH, CourtyardPresetCatalogAsset, CourtyardPresetDescriptor,
    BUILDING_PRESET_CATALOG_ASSET_PATH, BuildingPresetCatalogAsset,
    BuildingPresetDescriptor, SCENE_SCHEMA_VERSION, ResolvedBuildingPresetCatalog,
    authoring_io::read_json_file,
}; // 目录与场景引用统一复用公共严格格式。

pub(super) const CATALOG: PresetCatalog<BuildingPresetCatalogAsset, BuildingPresetDescriptor> = PresetCatalog {
    kind: "建筑预设",
    path: BUILDING_PRESET_CATALOG_ASSET_PATH,
    entries: |catalog| &mut catalog.presets,
    id: |preset| &preset.id,
    label: |preset| &preset.label,
    validate: |catalog| ResolvedBuildingPresetCatalog::build(catalog).map(|_| ()),
    same: PartialEq::eq,
    validate_edit: None,
    references: scan_references,
};

/// 旧工程可以尚无院落目录。已有目录读取或校验失败时，不能把它当作没有引用。
fn read_courtyards(path: &Path) -> Result<Option<(CourtyardPresetCatalogAsset, Vec<u8>)>, String> {
    let Some((catalog, original)) = read_json_for_edit::<CourtyardPresetCatalogAsset>(path, "院落目录")? else {
        return Ok(None);
    };
    catalog.validate()?;
    Ok(Some((catalog, original)))
}

/// 从未在场景中盖印的院落模板也能单独持有建筑预设，包括旧目录里的历史别名。
fn scan_references(
    root: &Path,
    preset: &BuildingPresetDescriptor,
) -> Result<Vec<String>, String> {
    let catalog = read_scene_catalog(root)?; // 全局场景目录是唯一枚举来源。
    let names = preset_reference_names(preset);
    let matches = |id: Option<&str>| id.is_some_and(|id| names.contains(id));
    let mut references = Vec::new();
    if let Some((library, _)) = read_courtyards(&safe_asset_path(root, COURTYARD_PRESET_CATALOG_ASSET_PATH)?)? {
        for template in library.presets {
            if template.members.iter().any(|member| matches(member.building_preset_id.as_deref())) {
                references.push(format!("院落模板{}({})", template.label, template.id));
            }
        }
    }
    for entry in catalog.scenes {
        let relative = entry.placements_path(); // placements 路径由公共目录规则派生。
        let path = safe_asset_path(root, &relative)?; // 每条仍拒绝目录逃逸。
        let bytes = std::fs::read(&path)
            .map_err(|error| format!("读取场景{}摆放文件失败：{error}", entry.id))?;
        let placements = feathrise_scene_glb::read_scene_placements(&bytes, &relative)
            .map_err(|error| format!("解析场景{}摆放文件失败：{error}", entry.id))?;
        if placements.schema_version != SCENE_SCHEMA_VERSION || placements.scene_id != entry.id {
            return Err(format!(
                "场景{}摆放版本或身份不一致，不能安全删除预设",
                entry.id
            )); // 文件串图失败关闭。
        }
        if placements.placements.iter().any(|record| matches(record.building_preset_id.as_deref())) {
            references.push(format!("{}({})", entry.display_name, entry.id)); // 作者可直接定位场景。
        }
    }
    Ok(references)
}

/// 后台重新读取真实目录并追加，不以可能过期的内存快照覆盖外部修改。
pub(super) fn write_courtyard(
    root: PathBuf,
    mut descriptor: CourtyardPresetDescriptor,
) -> Result<(), String> {
    let _lock = feathrise_scene_content::ContentAuthorLock::acquire(&root)?;
    // 点击后到取得锁前，预设可能已删除或换了模型。只复核本次新增的建筑，纯装饰不依赖建筑目录。
    if descriptor.members.iter().any(|member| member.building_preset_id.is_some()) {
        let path = safe_asset_path(&root, BUILDING_PRESET_CATALOG_ASSET_PATH)?;
        let buildings = ResolvedBuildingPresetCatalog::build(&read_json_file(&path)?)?;
        for member in &mut descriptor.members {
            let Some(id) = &mut member.building_preset_id else { continue; };
            let building = buildings.resolve(id)
                .ok_or_else(|| format!("院落成员{}引用的建筑预设{id}不存在", member.id))?;
            if member.asset_path != building.asset_path || member.asset_target != building.asset_target {
                return Err(format!("院落成员{}与建筑预设{id}的模型来源不一致", member.id));
            }
            id.clone_from(&building.id);
        }
    }
    if descriptor.members.iter().any(|member| !member.collision_layer.is_world()) {
        let layers = feathrise_scene_content::CollisionCatalog::read(&root)?;
        for member in &descriptor.members {
            if layers.layer(member.collision_layer).is_none() { return Err(format!("院落成员 {} 的碰撞层已删除", member.id)); }
        }
    }
    let path = safe_asset_path(&root, COURTYARD_PRESET_CATALOG_ASSET_PATH)?;
    let (mut catalog, original) = read_courtyards(&path)?.ok_or_else(|| format!("找不到院落目录{}", path.display()))?;
    catalog.presets.push(descriptor); // 从最新磁盘版本追加，保留外部新增项。
    catalog.validate()?; // 同名 ID 或容量冲突整份拒绝。
    publish_json_edit(&path, Some(&original), &catalog)
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_building_model::{BuildingCatalogMutation, BuildingCatalogWriteResult};
    use feathrise_editor_assets::files::atomic_write_json;
    use feathrise_scene_content::{
        BUILDING_PRESET_SCHEMA_VERSION, COURTYARD_PRESET_SCHEMA_VERSION, CourtyardMemberDescriptor,
        SCENE_CATALOG_ASSET_PATH, SceneCatalogAsset, ScenePlacementAssetTarget,
    };

    /// 构造一个完整合法建筑预设。
    fn preset(id: &str) -> BuildingPresetDescriptor {
        BuildingPresetDescriptor::from_asset(
            id.to_owned(),                        // 规范身份由测试控制。
            format!("建筑{id}"),                  // 名称保持非空。
            "gltf/buildings/test.glb".to_owned(), // 公共校验接受的相对 GLB。
            ScenePlacementAssetTarget::Scene0,      // 基线使用完整场景。
        )
    }

    #[test]
    fn editing_preserves_identity_and_delete_removes_only_target() {
        let baseline = BuildingPresetCatalogAsset {
            schema_version: BUILDING_PRESET_SCHEMA_VERSION, // 当前首版协议。
            presets: vec![preset("house-a"), preset("house-b")], // 两项验证原位语义。
        };
        let mut renamed = preset("other"); // 制造非法稳定 ID 变化。
        renamed.label = "新名称".to_owned(); // 显示名本身合法。
        assert!(
            CATALOG.mutate(
                baseline.clone(),
                &BuildingCatalogMutation::Upsert {
                    original_id: Some("house-a".to_owned()),
                    descriptor: renamed,
                },
            )
            .is_err()
        ); // 编辑不得偷换场景引用身份。
        let deleted = CATALOG.mutate(
            baseline,
            &BuildingCatalogMutation::Delete {
                id: "house-a".to_owned(),
            },
        )
        .expect("删除一个无引用项后目录仍应合法");
        assert_eq!(deleted.presets.len(), 1); // 只保留另一项。
        assert_eq!(deleted.presets[0].id, "house-b"); // 作者顺序保持稳定。
    }

    struct Fixture {
        root: PathBuf,
        baseline: BuildingPresetCatalogAsset,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            // 只清理本次 create_dir 成功认领的临时根。
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("feathrise-building-{name}-{}", std::process::id()));
            std::fs::create_dir(&root).expect("创建独占的建筑预设回归目录");
            let mut building = preset("house-a");
            building.aliases.push("old-a".into());
            let fixture = Self { root, baseline: BuildingPresetCatalogAsset {
                schema_version: BUILDING_PRESET_SCHEMA_VERSION,
                presets: vec![building, preset("house-b")],
            } };
            atomic_write_json(&fixture.root.join(BUILDING_PRESET_CATALOG_ASSET_PATH), &fixture.baseline).unwrap();
            atomic_write_json(&fixture.root.join(SCENE_CATALOG_ASSET_PATH), &SceneCatalogAsset::default()).unwrap();
            fixture
        }

        fn delete(&self, id: &str) -> Result<BuildingCatalogWriteResult, String> {
            (crate::OPERATIONS.write_catalog)(self.root.clone(), self.baseline.clone(),
                BuildingCatalogMutation::Delete { id: id.into() }, 1, None)
                .map_err(|failure| failure.detail)
        }

        fn courtyards(&self, presets: Vec<CourtyardPresetDescriptor>) -> PathBuf {
            let path = self.root.join(COURTYARD_PRESET_CATALOG_ASSET_PATH);
            atomic_write_json(&path, &CourtyardPresetCatalogAsset {
                schema_version: COURTYARD_PRESET_SCHEMA_VERSION, presets,
            }).unwrap();
            path
        }
    }

    fn courtyard(building: Option<&str>) -> CourtyardPresetDescriptor {
        CourtyardPresetDescriptor {
            id: "yard-a".into(), label: "小院".into(),
            members: vec![CourtyardMemberDescriptor {
                id: "front".into(), building_preset_id: building.map(String::from),
                asset_path: preset("house-a").asset_path, asset_target: ScenePlacementAssetTarget::Scene0,
                collision_layer: Default::default(), mesh_lod: None, local_translation: [0.; 3],
                local_yaw_degrees: 0., scale: [1.; 3], height_mode: Default::default(), terrain_offset: 0.,
            }],
        }
    }

    #[test]
    fn catalog_delete_can_retry_after_the_content_author_lock_is_released() {
        let fixture = Fixture::new("catalog-lock");
        let path = fixture.root.join(BUILDING_PRESET_CATALOG_ASSET_PATH);
        let before = std::fs::read(&path).unwrap();
        let held = feathrise_scene_content::ContentAuthorLock::acquire(&fixture.root).unwrap();
        let error = fixture.delete("house-a").unwrap_err();
        assert!(error.contains("另一作者正在修改"), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        drop(held);
        assert!(fixture.delete("house-a").unwrap().deleted); // 旧工程没有院落目录仍可删除。
        let disk: BuildingPresetCatalogAsset = read_json_file(&path).unwrap();
        assert_eq!(disk.presets, fixture.baseline.presets[1..]);
    }

    #[test]
    fn unstamped_courtyard_protects_only_its_building_including_historical_aliases() {
        let fixture = Fixture::new("courtyard-references");
        let path = fixture.root.join(BUILDING_PRESET_CATALOG_ASSET_PATH);
        let before = std::fs::read(&path).unwrap();
        let library = fixture.courtyards(vec![]);
        std::fs::write(&library, b"{").unwrap();
        assert!(fixture.delete("house-a").unwrap_err().contains("解析院落目录"));
        for id in ["house-a", "old-a"] {
            fixture.courtyards(vec![courtyard(Some(id))]);
            let error = fixture.delete("house-a").unwrap_err();
            assert!(error.contains("院落模板小院(yard-a)"), "{error}");
            assert_eq!(std::fs::read(&path).unwrap(), before);
        }
        assert!(fixture.delete("house-b").unwrap().deleted); // 使用相同模型的另一预设不受影响。
    }

    #[test]
    fn courtyard_write_rechecks_deleted_building_but_decoration_needs_no_catalog() {
        let fixture = Fixture::new("deleted-before-stamp");
        let library = fixture.courtyards(vec![]);
        let before = std::fs::read(&library).unwrap();
        let pending = courtyard(Some("house-a"));
        assert!(fixture.delete("house-a").unwrap().deleted);
        let error = (crate::OPERATIONS.write_courtyard)(fixture.root.clone(), pending).unwrap_err();
        assert!(error.contains("建筑预设house-a不存在"), "{error}");
        assert_eq!(std::fs::read(&library).unwrap(), before);
        std::fs::remove_file(fixture.root.join(BUILDING_PRESET_CATALOG_ASSET_PATH)).unwrap();
        (crate::OPERATIONS.write_courtyard)(fixture.root.clone(), courtyard(None)).unwrap();
        assert_eq!(read_courtyards(&library).unwrap().unwrap().0.presets, [courtyard(None)]);
    }

    #[test]
    fn courtyard_append_preserves_bom_and_refuses_unknown_member_fields() {
        let fixture = Fixture::new("courtyard-extensions");
        let library = fixture.courtyards(vec![]);
        let mut bytes = b"\xef\xbb\xbf".to_vec();
        bytes.extend(std::fs::read(&library).unwrap());
        std::fs::write(&library, &bytes).unwrap();
        write_courtyard(fixture.root.clone(), courtyard(None)).unwrap();
        let saved = std::fs::read_to_string(&library).unwrap();
        assert!(saved.starts_with('\u{feff}'));

        let extended = saved.replacen("\"asset_path\"", "\"vendor\":42,\"asset_path\"", 1);
        assert_ne!(extended, saved);
        std::fs::write(&library, &extended).unwrap();
        let mut addition = courtyard(None);
        addition.id = "yard-b".into();
        addition.label = "别院".into();
        assert!(write_courtyard(fixture.root.clone(), addition).unwrap_err().contains("vendor"));
        assert_eq!(std::fs::read_to_string(library).unwrap(), extended);
    }

    #[test]
    fn courtyard_write_rechecks_the_asset_and_publishes_only_the_canonical_id() {
        let fixture = Fixture::new("courtyard-identity");
        let library = fixture.courtyards(vec![]);
        let mut request = courtyard(Some("old-a"));
        request.members[0].asset_path = "gltf/other.glb".into();
        let error = (crate::OPERATIONS.write_courtyard)(fixture.root.clone(), request).unwrap_err();
        assert!(error.contains("模型来源不一致"), "{error}");
        (crate::OPERATIONS.write_courtyard)(fixture.root.clone(), courtyard(Some("old-a"))).unwrap();
        assert_eq!(read_courtyards(&library).unwrap().unwrap().0.presets, [courtyard(Some("house-a"))]);
    }
}
