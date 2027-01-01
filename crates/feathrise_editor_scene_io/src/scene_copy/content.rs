//! 复制时只重绑场景自己拥有的内容，按结构更新标识及路径。

use super::{
    filesystem::{self, CopyEntry},
    glb, read_file, safe_asset_path,
};
pub(super) use crate::private_roots::same_path;
use crate::private_roots::{
    check_isolation, contains_folder, folder_tail, overlaps, sdk_folder, separate_sdk_folder,
};
use feathrise_editor_assets::json_fields::{
    AuthoredJsonDocument, asset_path_field, authored_reference_document,
    push_pointer_index, push_pointer_key,
};
use feathrise_scene_content::{
    SceneBoundariesAsset, SceneCatalogEntry, SceneId, SceneManifestAsset, ScenePlacementsAsset,
    ScenePortalsAsset, SceneSurfaceAsset, SceneVegetationAsset, SceneVoxelTerrainSource,
    SceneWaterAsset, SparseHeightManifest, authoring_io::{edit_json_bytes, parse_json_bytes},
};
use serde_json::Value;
use std::{fs::File, io::Write, path::Path, sync::atomic::AtomicBool};

pub(super) const SCENE_CHARACTERS_FILE: &str = "characters.map_characters.json";

pub(super) struct RootMapping {
    pub(super) source: String,
    pub(super) target: String,
}

pub(super) struct CopyPaths<'a> {
    pub(super) assets: &'a Path,
    roots: Vec<RootMapping>,
}

impl<'a> CopyPaths<'a> {
    pub(super) fn new(
        assets: &'a Path,
        source: &SceneCatalogEntry,
        target_id: &SceneId,
        name: &str,
    ) -> Result<Self, String> {
        let source_folder = source.folder.trim_end_matches('/');
        let source_sdk = sdk_folder(&source.id);
        let target_sdk = sdk_folder(target_id);
        let source_path = safe_asset_path(assets, source_folder)?;
        filesystem::checked_directory(&source_path)?;
        if contains_folder(source_folder, "scenes") {
            return Err("源场景没有独立的作者目录".into());
        }
        let mut roots = Vec::new();
        // SDK 用场景 ID 寻址稀疏页、体素块与独立地形。旧目录若已共用该根，副本也只保留一个根。
        if same_path(source_folder, &source_sdk) {
            roots.push(RootMapping {
                source: source_folder.into(),
                target: target_sdk,
            });
        } else {
            roots.push(RootMapping {
                source: source_folder.into(),
                target: format!("scenes/{name}"),
            });
            if let Some(source_sdk) = separate_sdk_folder(assets, source)? {
                filesystem::checked_directory(&assets.join(&source_sdk))?;
                roots.push(RootMapping {
                    source: source_sdk,
                    target: target_sdk,
                });
            }
        }
        for root in &roots {
            if roots
                .iter()
                .any(|other| overlaps(&root.source, &other.target))
            {
                return Err("副本目录不能覆盖源场景的私有文件".into());
            }
        }
        Ok(Self { assets, roots })
    }

    pub(super) fn roots(&self) -> &[RootMapping] {
        &self.roots
    }

    pub(super) fn target_folder(&self) -> &str {
        &self.roots[0].target
    }

    pub(super) fn check_scene_isolation(&self, other: &SceneCatalogEntry) -> Result<(), String> {
        check_isolation(
            other,
            self.roots
                .iter()
                .flat_map(|root| [root.source.as_str(), root.target.as_str()]),
        )
    }

    pub(super) fn rebase(&self, value: &str) -> Option<String> {
        // 只替换所属目录的完整路径分量。目录名中的井号属于原名，文件尾部的标签也无需拆解。
        self.roots.iter().find_map(|root| {
            let (prefix, tail) = folder_tail(&root.source, value)?;
            if prefix != root.source {
                // 大小写只作为候选。Windows 上启用大小写敏感的目录仍可包含两个不同目录。
                let same_physical = self.assets.join(prefix).canonicalize().ok()?
                    == self.assets.join(&root.source).canonicalize().ok()?;
                if !same_physical {
                    return None;
                }
            }
            Some(format!("{}{tail}", root.target))
        })
    }

    /// 扩展的引用若仍指向源图私有目录，无法判断是共享还是随副本迁移。普通说明文字无需猜测。
    pub(super) fn reject_private_reference(&self, field: &str, value: &str) -> Result<(), String> {
        if asset_path_field(field) && self.rebase(value).is_some() {
            return Err(format!("无法安全复制指向源场景私有文件的未知字段 {field}：{value}"));
        }
        Ok(())
    }
}

pub(super) fn require_private_file(paths: &CopyPaths, relative: &str) -> Result<(), String> {
    let path = safe_asset_path(paths.assets, relative)?;
    if paths.rebase(relative).is_none() || !filesystem::ordinary(&path)?.is_file() {
        return Err(format!("缺少源场景的私有作者文件：{relative}"));
    }
    Ok(())
}

pub(super) struct Documents<'a> {
    pub(super) paths: &'a CopyPaths<'a>,
    pub(super) source: &'a SceneCatalogEntry,
    pub(super) target: &'a SceneCatalogEntry,
    roles: Option<&'a str>,
}

impl<'a> Documents<'a> {
    pub(super) fn new(
        paths: &'a CopyPaths<'a>,
        source: &'a SceneCatalogEntry,
        target: &'a SceneCatalogEntry,
        roles: Option<&'a str>,
    ) -> Self {
        Self {
            paths,
            source,
            target,
            roles,
        }
    }

    pub(super) fn copy_file(
        &self,
        entry: &CopyEntry,
        cancelled: &AtomicBool,
    ) -> Result<(), String> {
        let destination = self.paths.assets.join(&entry.target);
        let absolute = self.paths.assets.join(&entry.source);
        let mut output = filesystem::open_output(&destination)?;
        let is_scene_glb =
            self.source.placements_glb && same_path(&entry.source, &self.source.placements_path());
        let extension = absolute
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("");
        let result = if self
            .roles
            .is_some_and(|role| same_path(role, &entry.source))
            || self.is_known_scene_document(entry)
            || extension.eq_ignore_ascii_case("json") && authored_reference_document(&absolute)
        {
            self.copy_json(entry, &destination, &mut output)
        } else if extension.eq_ignore_ascii_case("glb") {
            glb::copy(self, entry, &mut output, is_scene_glb, cancelled)
        } else if extension.eq_ignore_ascii_case("gltf") {
            self.copy_gltf(entry, &destination, &mut output, cancelled)
        } else {
            self.copy_bytes(entry, &mut output, cancelled)
        };
        result.map_err(|error| {
            let kind = if same_path(&entry.source, &self.source.portals_path()) {
                "场景传送点文件"
            } else {
                "场景文件"
            };
            format!("复制{kind} {} 失败：{error}", absolute.display())
        })?;
        sync_file(&destination, &output)
    }

    fn copy_bytes(
        &self,
        entry: &CopyEntry,
        output: &mut File,
        cancelled: &AtomicBool,
    ) -> Result<(), String> {
        let source =
            File::open(self.paths.assets.join(&entry.source)).map_err(|error| error.to_string())?;
        filesystem::stream(source, output, entry.length, cancelled)
    }

    fn copy_gltf(
        &self,
        entry: &CopyEntry,
        destination: &Path,
        output: &mut File,
        cancelled: &AtomicBool,
    ) -> Result<(), String> {
        if let Ok((mut document, original)) = self.read_json(&entry.source)
            && glb::rewrite_uris(self.paths, entry, &mut document)?
        {
            return write_json(destination, output, &original, &document);
        }
        // 普通素材的未知格式或非必要改写仍走原始字节，保留制作中的外部资产。
        self.copy_bytes(entry, output, cancelled)
    }

    fn is_known_scene_document(&self, entry: &CopyEntry) -> bool {
        let known = [
            self.source.surface_path.as_deref(),
            self.source.vegetation_path.as_deref(),
            self.source.water_path.as_deref(),
            self.source.boundary_path.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|declared| same_path(declared, &entry.source));
        known
            || same_path(&self.source.manifest_path(), &entry.source)
            || same_path(&self.source.portals_path(), &entry.source)
            || (!self.source.placements_glb
                && same_path(&self.source.placements_path(), &entry.source))
    }

    fn copy_json(
        &self,
        entry: &CopyEntry,
        destination: &Path,
        output: &mut File,
    ) -> Result<(), String> {
        let (mut document, original) = self.read_json(&entry.source)?;
        let path = &entry.source;
        let is_portals = same_path(path, &self.source.portals_path());
        let is_placements =
            !self.source.placements_glb && same_path(path, &self.source.placements_path());
        // 已识别的私有作者文档按各自 SDK 版本校验。只改原文中的归属和引用，绝不借复制强制升版。
        let registered = |declared: &Option<String>| {
            declared.as_deref().is_some_and(|p| same_path(p, path))
        };
        let invalid = |e: serde_json::Error| e.to_string();
        if is_portals {
            parse_json_bytes::<ScenePortalsAsset>(&original).map_err(invalid)?;
        } else if is_placements {
            parse_json_bytes::<ScenePlacementsAsset>(&original).map_err(invalid)?;
        } else if registered(&self.source.surface_path) || path.ends_with(".scene_surface.json") {
            parse_json_bytes::<SceneSurfaceAsset>(&original).map_err(invalid)?;
        } else if registered(&self.source.vegetation_path) || path.ends_with(".scene_vegetation.json") {
            parse_json_bytes::<SceneVegetationAsset>(&original).map_err(invalid)?;
        } else if registered(&self.source.water_path) || path.ends_with(".scene_water.json") {
            parse_json_bytes::<SceneWaterAsset>(&original).map_err(invalid)?;
        } else if registered(&self.source.boundary_path) || path.ends_with(".scene_boundaries.json") {
            parse_json_bytes::<SceneBoundariesAsset>(&original).map_err(invalid)?;
        } else if path.ends_with(".scene_height_manifest.json") {
            parse_json_bytes::<SparseHeightManifest>(&original).map_err(invalid)?.validate()?;
        } else if path.ends_with(".scene_voxel_source.json") {
            parse_json_bytes::<SceneVoxelTerrainSource>(&original).map_err(invalid)?.validate()?;
        }
        if same_path(path, &self.source.manifest_path()) {
            parse_json_bytes::<SceneManifestAsset>(&original).map_err(invalid)?.validate_structure()?;
            self.set_owner(&mut document, "id")?;
            document["display_name"] = Value::String(self.target.display_name.clone());
        } else if self.roles.is_some_and(|role| same_path(role, path)) {
            // RPG 私有文档只通过目录协议标识。角色模板、点位和自定义字段继续按原含义保存。
            self.set_owner(&mut document, "map_id")?;
            return write_json(destination, output, &original, &document);
        } else if document.get("scene_id").is_some() || self.is_known_scene_document(entry) {
            self.set_owner(&mut document, "scene_id")?;
        }
        if is_portals {
            let portals = document
                .get_mut("portals")
                .and_then(Value::as_array_mut)
                .ok_or("场景传送文件缺少传送表")?;
            for portal in portals {
                let target = portal
                    .get_mut("target")
                    .and_then(Value::as_object_mut)
                    .and_then(|target| target.get_mut("scene_id"))
                    .ok_or("场景传送点缺少目标场景")?;
                let target_id = target.as_str().ok_or("传送目标场景 ID 无效")?;
                SceneId::parse(target_id)?;
                if target_id == self.source.id.as_str() {
                    // 只重绑该副本自己的回路，跨场景传送和原图的入向引用都保持原义。
                    *target = Value::String(self.target.id.to_string());
                }
            }
        }
        let document_kind = if is_placements {
            AuthoredJsonDocument::ScenePlacements
        } else {
            AuthoredJsonDocument::from_path(Path::new(path))
        };
        self.rewrite_paths(&mut document, document_kind)?;
        write_json(destination, output, &original, &document)
    }

    fn read_json(&self, relative: &str) -> Result<(Value, Vec<u8>), String> {
        let bytes = read_file(&self.paths.assets.join(relative))?;
        let document = parse_json_bytes(&bytes)
            .map_err(|error| format!("解析 {relative} 失败：{error}"))?;
        Ok((document, bytes))
    }

    pub(super) fn set_owner(&self, document: &mut Value, field: &str) -> Result<(), String> {
        let owner = document
            .get_mut(field)
            .ok_or_else(|| format!("缺少源场景归属字段 {field}"))?;
        if owner.as_str() != Some(self.source.id.as_str()) {
            return Err(format!(
                "源场景归属字段 {field} 与目录场景 {} 不一致",
                self.source.id
            ));
        }
        *owner = Value::String(self.target.id.to_string());
        Ok(())
    }

    pub(super) fn rewrite_paths(&self, data: &mut Value, kind: AuthoredJsonDocument) -> Result<(), String> {
        self.rewrite_path_fields(data, "", &mut String::new(), kind)
    }

    fn rewrite_path_fields(
        &self,
        data: &mut Value,
        field: &str,
        pointer: &mut String,
        kind: AuthoredJsonDocument,
    ) -> Result<(), String> {
        // 通用文档只依赖字段名。正式摆放或控制器沿同一遍历提供结构位置。
        let needs_pointer = !matches!(kind, AuthoredJsonDocument::Generic);
        let depth = pointer.len();
        match data {
            Value::Object(fields) => {
                for (field, value) in fields {
                    if needs_pointer {
                        push_pointer_key(pointer, field);
                    }
                    self.rewrite_path_fields(value, field, pointer, kind)?;
                    pointer.truncate(depth);
                }
            }
            Value::Array(values) => {
                for (index, value) in values.iter_mut().enumerate() {
                    if needs_pointer {
                        push_pointer_index(pointer, index);
                    }
                    self.rewrite_path_fields(value, field, pointer, kind)?;
                    pointer.truncate(depth);
                }
            }
            Value::String(value)
                if kind.asset_field(field, pointer).is_some() || field == "asset_roots" =>
            {
                if let Some(rebased) = self.paths.rebase(value) {
                    *value = rebased;
                }
            }
            Value::String(value) => self.paths.reject_private_reference(field, value)?,
            _ => {}
        }
        Ok(())
    }
}

fn write_json(path: &Path, output: &mut File, original: &[u8], document: &Value) -> Result<(), String> {
    // 调整 ID 和路径不应改变未知字段的数字精度或原有字节序标记。
    output
        .write_all(&edit_json_bytes(path, original, document)?)
        .map_err(|error| format!("写入 {} 失败：{error}", path.display()))
}

fn sync_file(path: &Path, file: &File) -> Result<(), String> {
    file.sync_all()
        .map_err(|error| format!("刷新 {} 失败：{error}", path.display()))
}
