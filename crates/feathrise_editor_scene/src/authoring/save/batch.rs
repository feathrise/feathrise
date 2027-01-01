//! 场景草稿的完整事务保存批次构建。
//!
//! 【功能设计】本模块先验证全部输入并收集全部目标，再把编码器和冻结输入交给事务逐项
//! stage；大型KTX2/GLB不会同时驻留，任一编码失败仍发生在正式目标开始提交之前。

use feathrise_editor_scene_files::{check_scene_file, verify_placement_glb_hash};
use feathrise_editor_scene_glb::motion::SceneMotionGlb;
use std::collections::BTreeSet; // 摆放实例稳定ID在首次stage前完成确定性去重。
use std::path::Path; // 所有正式目标必须位于受检资产根。
use std::sync::{Arc, Mutex}; // 保存身份共享不可变句柄，延迟纹理编码在同一事务间传递完整结果。

use bevy::math::Rect; // 保存前使用清单受检XZ范围复用公共摆放变换校验。
use feathrise_scene_content::{
    SCENE_MANIFEST_FILE_NAME,
    SCENE_PORTALS_FILE_NAME, SCENE_SCHEMA_VERSION, SCENE_SURFACE_FILE_NAME, SCENE_SURFACE_SCHEMA_VERSION,
    SCENE_VEGETATION_FILE_NAME, SceneId, ScenePlacementsAsset,
    SceneSurfaceAsset, SurfaceSourceSaveIdentity, WORLD_ENVIRONMENT_ASSET_PATH, WorldEnvironmentAsset,
}; // 场景协议固定目标与成功结果身份。

use super::super::files::{safe_asset_path, workspace_asset_root}; // 所有自定义输出继续受assets根约束。
use super::super::image_io::is_png_path;
use feathrise_editor_scene_model::io::encode_density_png; // PNG作者源逐项编码到stage。
use super::super::ktx2::{encode_r8, encode_surface_maps}; // GPU纹理派生逐项生成并立即释放。
use super::super::resources::EditorSceneDraft; // 后台任务冻结的完整作者草稿。
use super::output_paths::collect_reserved_asset_paths; // 全批目标先做跨域碰撞预检。
use super::transaction::PreparedWrite;
#[cfg(test)]
use super::transaction::{commit_prepared_writes, commit_prepared_writes_checked};
use feathrise_editor_scene_model::io::{SceneIo, save::SaveBatch, publish::placement_documents_equal};
use super::write_helpers::{
    prepare_optional_catalog_bytes, resolve_water_json_output_path,
}; // R16编码、自定义water JSON与目录新快照。
use feathrise_scene_content::SceneTerrainKind; // Clipmap三维补片和地表写入共用地形类型约束。

/// 在任何stage或正式文件替换前完整验证摆放文档及院落引用。
#[cfg(test)]
fn validate_placements(
    document: &ScenePlacementsAsset, // 即将进入事务stage的完整摆放文档。
    scene_id: &SceneId,                // 当前草稿场景身份。
    world_bounds: Rect,            // 当前清单已经确认有效的世界XZ范围。
) -> Result<(), String> {
    validate_placements_by_source(document, scene_id, world_bounds, None)
}
pub(in crate::authoring) fn validate_placements_by_source(document: &ScenePlacementsAsset, scene_id: &SceneId, world_bounds: Rect,
    objects: Option<&[feathrise_scene_content::SceneTerrainObject]>) -> Result<(),String> {
    if document.schema_version != SCENE_SCHEMA_VERSION || document.scene_id != *scene_id {
        return Err(format!("场景{scene_id}摆放文档的版本或场景身份不一致")); // 错图或旧格式不能进入同一场景的原子保存批次。
    }
    document
        .validate_courtyards()
        .map_err(|error| format!("场景{scene_id}的院落成员文档无效：{error}"))?; // 同一副本的预设、锚点与成员身份必须在任何保存stage前一致。
    let mut placement_ids = BTreeSet::new(); // 确保同一场景的摆放实例身份唯一。
    let mut terrain_patches = 0;
    let mut terrain_holes = 0;
    for placement in &document.placements {
        if placement.id.trim().is_empty() || !placement_ids.insert(placement.id.as_str()) {
            return Err(format!("场景{scene_id}包含空白或重复的摆放实例ID")); // 运行时根和场景树都依赖唯一placement id。
        }
        let bounds = if let Some(patch) = &placement.terrain_patch && let Some(objects) = objects {
            let id = patch.terrain_id.clone().unwrap_or_else(feathrise_scene_content::TerrainId::legacy);
            let source = objects.iter().find(|object| object.id == id && object.terrain.kind == SceneTerrainKind::SparseClipmap)
                .ok_or_else(|| format!("三维地形{}关联的Clipmap不存在",placement.id))?;
            Rect::from_corners(source.world_min.into(), source.world_max.into())
        } else { world_bounds };
        placement.validated_transform(scene_id, bounds)?; // bounds只校验关联地形切洞，普通摆放不受容器范围约束。
        // 一个雕刻根可带多个洞口；按受检的完整列表累计，避免根数合法却保存出超过运行时容量的文档。
        terrain_holes += placement.terrain_cutouts(bounds)?.len();
        if terrain_holes > feathrise_scene_content::MAX_TERRAIN_CUTOUTS {
            return Err("场景三维地形洞口超过32项预算".into());
        }
        terrain_patches += usize::from(placement.terrain_patch.is_some());
        if terrain_patches > feathrise_scene_content::MAX_TERRAIN_CUTOUTS {
            return Err("场景三维地形实例超过32项预算".into());
        }
    }
    Ok(())
}

pub(crate) use feathrise_editor_scene_model::io::save::{DraftSaveError, DraftSaveSuccess};

/// 完整待写集合与各类内容变化证据必须来自同一次后台预检。
struct PreparedDraftWrites<'a> {
    domain_hash: Option<String>, // 只有外部脏文档进入事务才有新基线。
    motion: Option<crate::authoring::scene_motion::SceneMotionDocument>,
    writes_motion: bool,
    writes: Vec<PreparedWrite<'a>>,  // 仍由唯一跨文件事务统一stage、发布和回滚。
    placements_changed: bool,        // false时批次中完全没有placements目标。
    adopted_placements: Option<ScenePlacementsAsset>, // 与场景 GLB 候选同源的摆放身份。
    placement_glb_hash: Option<String>,
    placement_json_hash: Option<String>,
    surface_definition_changed: bool, // false时批次中完全没有地表JSON目标。
    surface_weights_changed: bool,   // false时批次中完全没有RGBA作者源和权重KTX2目标。
    water_changed: bool, // 后台比较小型水JSON；正文排版和其他作者域变化不要求无关水画布重建。
}

pub(super) async fn save_draft_with_volumes(
    io: SceneIo,
    terrain: feathrise_editor_scene_queries::terrain::TerrainTools,
    draft: &mut EditorSceneDraft,
    global_environment: Option<&WorldEnvironmentAsset>,
    volumes: super::volume::FrozenVolumes,
    file_access: Option<crate::ui::file_manager::SceneSaveReservation>,
    glb_backend: Option<super::super::source_glbs::deletion::GlbDeletionBackend>,
    deleted: std::collections::HashSet<String>,
    report: Option<&super::report::SceneBatchReport>,
) -> Result<DraftSaveSuccess, DraftSaveError> {
    let verified_volumes = volumes.verify_async().await?; // CPU等值面校验完成前不持有作者IO锁，不创建stage。
    let (terrain_manifest, object_drafts, terrain_saved) = super::terrain_documents::prepare(draft, terrain).await?;
    let root = workspace_asset_root();
    let _author_lock = feathrise_scene_content::ContentAuthorLock::acquire(&root)?; // 与AI及预设删除同源串行保护引用。
    draft.source_glb_edits.verify_scene(&draft.placements_path(), draft.placement_glb_hash.as_deref())
        .map_err(|message| DraftSaveError::from(message).with_conflict(&root.join(draft.placements_path())))?;
    (io.check_references)(&root, &draft.manifest, &draft.placements)?;
    let source_guard = super::domain_files::DraftSourceSaveGuard::prepare(&root, draft)?;
    let path = root.join(&draft.folder).join(SCENE_MANIFEST_FILE_NAME);
    let manifest = terrain_manifest.as_ref().unwrap_or(&draft.manifest);
    let (manifest_write, manifest_hash) =
        manifest_write(path, source_guard.manifest_source.as_deref(), manifest)?;
    let glb_deletions = super::super::source_glbs::deletion::preflight(&root, draft, glb_backend)?;
    let mut prepared = collect_draft_writes(io, &root, draft, global_environment, &deleted, Some(manifest_write))?;
    let mut terrain_reload_paths = Vec::new();
    let mut terrain_water_changed = std::collections::BTreeSet::new();
    let mut active_terrain_surface_changes = None;
    let mut surface_source_identity = surface_save_identity(draft, prepared.surface_definition_changed, prepared.surface_weights_changed)?;
    for object in &object_drafts {
        let object_writes = collect_draft_writes(io, &root, object, None, &Default::default(), None)?;
        if object_writes.water_changed && let Some(active) = &object.terrain_documents.active {
            terrain_water_changed.insert(active.definition.id.clone());
        } // 删除但为撤销保留的脏画布仍交接正式文件；冻结的runtime_required阻止等待不存在的实例。
        if object.terrain_documents.active.as_ref().map(|active| &active.definition.id)
            == draft.terrain_documents.active.as_ref().map(|active| &active.definition.id) {
            active_terrain_surface_changes = Some((object_writes.surface_definition_changed, object_writes.surface_weights_changed));
            surface_source_identity = surface_save_identity(object, object_writes.surface_definition_changed, object_writes.surface_weights_changed)?;
        } // 根容器没有地表写项，当前画布仍必须按它实际提交的四槽源武装保存交接门。
        terrain_reload_paths.extend(object_writes.writes.iter().filter_map(|write| write.path.strip_prefix(&root).ok()
            .map(|relative| relative.to_string_lossy().replace('\\', "/"))));
        prepared.writes.extend(object_writes.writes);
    }
    if terrain_manifest.is_some() || draft.scene_name_pending() {
        // 投影资源必须先于引用它的清单，目录仍由原事务在最后发布。
        let path = root.join(&draft.folder).join(SCENE_MANIFEST_FILE_NAME);
        let index = prepared.writes.iter().position(|write| write.path == path).ok_or("场景批次缺少清单")?;
        let write = prepared.writes.remove(index);
        prepared.writes.push(write);
    }
    let generated = volumes.prepare_verified(&root, draft, &verified_volumes)?;
    prepared.writes.splice(0..0, generated); // 生成GLB先于引用它的placement JSON提交，回滚仍覆盖同一批。
    // 多源拖动、安全重命名和节点变换同场景一起暂存，任何一份过期都拒绝这批保存。
    let mut source_glbs = super::super::source_glbs::SourceGlbSave::prepare_checked(&root, &draft.source_glb_edits)?;
    prepared.writes.append(&mut source_glbs.writes);
    let writes = std::mem::take(&mut prepared.writes);
    super::output_paths::validate_preserved_document_outputs(&root, draft, &writes, prepared.domain_hash.is_some())?;
    // 私有画布和体积生成写项在此已全部合并，不能绕过根文档保留路径的零写入拒绝门。
    let relative = draft.placements_path();
    let placement_path = safe_asset_path(&root, &relative)?;
    // 没有主文件写项时，清单发布前也要检查暂存期间是否发生了外部改名。
    let name_target = if draft.scene_name_pending() {
        Some(root.join(feathrise_scene_content::SCENE_CATALOG_ASSET_PATH))
    } else if draft.scene_index_name.is_some() && prepared.placement_glb_hash.is_none() {
        Some(root.join(&draft.folder).join(SCENE_MANIFEST_FILE_NAME))
    } else { None };
    // SDK 钩子按即将替换的目标回调；目录或主 GLB 守卫可能拒绝的是另一个依赖。
    let check_source = |path: &Path| {
        source_guard.check(path)?;
        source_glbs.check_source(path)?;
        if path == placement_path && let Some(expected) = &draft.placement_glb_hash {
            check_scene_file(&draft.source_glb_edits, &relative, path, expected)?;
        }
        if name_target.as_deref() == Some(path) {
            // 目录最后发布。主文件可能没有写项，也可能已在本批变更，按本批实际结果核验。
            let expected = prepared.placement_glb_hash.as_ref().or(draft.placement_glb_hash.as_ref())
                .ok_or("场景名称没有主 GLB 来源版本")?;
            let actual = feathrise_scene_content::authoring_io::file_hash(&placement_path)
                .map_err(|e| source_guard.remember(DraftSaveError::from(e).with_read_failure(&placement_path)))?;
            verify_placement_glb_hash(expected, &actual)
                .map_err(|e| source_guard.remember(DraftSaveError::from(e).with_conflict(&placement_path)))?;
        }
        Ok(())
    };
    let placement_basis = prepared.placement_glb_hash.as_ref().map(|_| super::super::source_glbs::MainPlacementBasis::capture(
        prepared.adopted_placements.as_ref().unwrap_or(&draft.placements), &draft.object_folders,
    )).transpose()?;
    let batch = SaveBatch { root: &root, writes, deletions: &glb_deletions, access: file_access.as_ref(), check_source: &check_source };
    if let Some(report) = report {
        report.running(draft, &batch);
    }
    (io.commit)(batch).map_err(|error| source_guard.failure(error))?;
    let glb_deletions = glb_backend.map_or_else(Default::default, |backend| (backend.finish)(&root, glb_deletions));
    let source_glb_reload_paths = std::mem::take(&mut source_glbs.paths);
    drop(source_glbs); // 解除本批源文件的借用后再移交场景摆放数组。
    let domain_hash = prepared.domain_hash.take();
    let motion = prepared.motion.take();
    let motion_written = prepared.writes_motion;
    let placement_glb_hash = prepared.placement_glb_hash.take().zip(placement_basis);
    let placement_json_hash = prepared.placement_json_hash.take();
    let adopted_placements = prepared.adopted_placements.take();
    let (placements_changed, surface_definition_changed, surface_weights_changed, water_changed) = (
        prepared.placements_changed, prepared.surface_definition_changed,
        prepared.surface_weights_changed, prepared.water_changed,
    );
    drop(prepared); // 释放借用草稿的写入准备，成功回执再接管原摆放数组。
    // 高度作者源由分页文档保存；模型继续使用普通 scene.glb 摘要守卫。
    let terrain_digests = Vec::new();
    Ok(DraftSaveSuccess {
        source_glb_reload_paths,
        glb_deletions,
        domain_hash, // 成功之后才更新主世界外部文档磁盘基线。
        motion,
        motion_written,
        root_water_changed: water_changed,
        scene_id: draft.scene_id.clone(),              // 主线程只接纳同票据同作者修订结果。
        placements_changed, // 发布决策与实际事务目标严格同源。
        placements_snapshot: adopted_placements.as_ref().cloned().unwrap_or_else(|| std::mem::take(&mut draft.placements)),
        adopted_placements,
        placement_glb_hash,
        placement_json_hash,
        manifest_hash,
        surface_definition_changed, // 只发布本批真正替换的地表JSON。
        surface_weights_changed, // 只重载本批真正替换的权重纹理。
        active_terrain_surface_changes,
        surface_source_identity,
        global_environment_saved: global_environment.is_some(), // 成功返回即证明全局与场景属于同一次完整提交。
        terrain_manifest, terrain_saved, terrain_reload_paths, terrain_digests, terrain_water_changed,
    })
}

/// 仍在原有保存worker内冻结定义与本批像素摘要；成功主帧只移动Arc，不重新扫描四槽画布。
fn surface_save_identity(draft: &EditorSceneDraft, definition_changed: bool, pixels_changed: bool) -> Result<Option<Arc<SurfaceSourceSaveIdentity>>, String> {
    if draft.terrain_manifest().terrain.kind != SceneTerrainKind::SparseClipmap || (!definition_changed && !pixels_changed) {
        return Ok(None);
    }
    let Some(surface) = draft.surface.as_ref() else { return Ok(None); };
    let identity = if pixels_changed {
        let indices = draft.surface_indices.as_deref().ok_or("保存地表缺少索引内容证据")?;
        let weights = draft.surface_weights.as_deref().ok_or("保存地表缺少权重内容证据")?;
        SurfaceSourceSaveIdentity::for_author_buffers(surface, indices, weights)
    } else { SurfaceSourceSaveIdentity::for_definition(surface) };
    Ok(Some(Arc::new(identity)))
}

fn manifest_write<'a>(
    path: std::path::PathBuf,
    original: Option<&[u8]>,
    manifest: &feathrise_scene_content::SceneManifestAsset,
) -> Result<(PreparedWrite<'a>, String), DraftSaveError> {
    let bytes = match original {
        Some(original) => feathrise_scene_content::authoring_io::edit_manifest_bytes(&path, original, manifest)?,
        None => super::transaction::encode_json_bytes(&path, manifest)?,
    };
    // 恢复和下一次保存必须认实际发布的字节，包括 BOM、原有扩展和本次显式升级。
    let manifest_hash = feathrise_scene_content::authoring_io::bytes_hash(&bytes);
    Ok((PreparedWrite::new(path, bytes), manifest_hash))
}

#[cfg(test)]
fn prepare_draft_writes<'a>(
    io: SceneIo,
    root: &Path,
    draft: &'a EditorSceneDraft,
    global_environment: Option<&'a WorldEnvironmentAsset>,
    deleted: &std::collections::HashSet<String>,
) -> Result<PreparedDraftWrites<'a>, DraftSaveError> {
    let manifest = if draft.terrain_documents.detached {
        None
    } else {
        let path = root.join(&draft.folder).join(SCENE_MANIFEST_FILE_NAME);
        let original = match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.to_string().into()),
        };
        Some(manifest_write(path, original.as_deref(), &draft.manifest)?.0)
    };
    collect_draft_writes(io, root, draft, global_environment, deleted, manifest)
}

fn collect_draft_writes<'a>(
    io: SceneIo,
    root: &Path,
    draft: &'a EditorSceneDraft,
    global_environment: Option<&'a WorldEnvironmentAsset>,
    deleted: &std::collections::HashSet<String>,
    manifest: Option<PreparedWrite<'a>>,
) -> Result<PreparedDraftWrites<'a>, DraftSaveError> {
    let canvas_only = draft.terrain_documents.detached;
    if canvas_only { draft.terrain_canvas_snapshot().validate_paths(root, &draft.folder)?; }
    feathrise_scene_content::validate_terrain_objects(&draft.manifest)?;
    let relative_folder = draft.folder.trim_end_matches('/');
    // 只拦截不安全的路径分量，合法目录名中的连续点仍应沿原作者路径保存。
    safe_asset_path(root, relative_folder)
        .map_err(|error| format!("场景{}私有目录无效：{error}", draft.scene_id))?;
    let folder = root.join(relative_folder);

    draft.manifest.environment.validate()?; // 非有限参数和伪天空路径不得进入权威清单。
    let placement_bounds = draft
        .manifest
        .world_bounds()
        .ok_or_else(|| format!("场景{}清单世界范围无效", draft.scene_id))?; // 摆放变换不能借用损坏清单伪造边界。
    validate_placements_by_source(&draft.placements, &draft.scene_id, placement_bounds, draft.manifest.terrains.as_deref())?;
    if draft.manifest.terrains.is_none() && draft.manifest.legacy_terrain().kind != SceneTerrainKind::SparseClipmap
        && draft
            .placements
            .placements
            .iter()
            .any(|record| record.terrain_patch.is_some())
    {
        return Err("三维地形洞口只允许保存到 Clipmap 场景".into());
    }

    let mut writes: Vec<PreparedWrite<'a>> = Vec::new();
    let domain_hash = if canvas_only { None } else {
        super::domain_files::prepare_domain_write(&root, draft, &mut writes)?
    }; // 对象投影不能写另一份外部文档。
    if let Some(global_environment) = global_environment {
        global_environment.validate()?; // 无效全局草稿在任何场景或全局 stage 前失败关闭。
        writes.push(PreparedWrite::edited_json(
            root.join(WORLD_ENVIRONMENT_ASSET_PATH), // 唯一全局目标与场景文件进入同一跨目录回滚事务。
            global_environment,
        ));
    }
    if !canvas_only { writes.push(manifest.ok_or("场景批次缺少清单")?); }
    let (placements_changed, placement_hash, motion, adopted_placements) = if canvas_only {
        (false, None, None, None) // 对象投影没有独立摆放文档。
    } else {
        prepare_placements_write(root, draft, &mut writes, deleted)?
    };
    // 两种格式只会写入其中一个。旧 JSON 不得进入 GLB 绑定、动画或换源路径。
    let (placement_glb_hash, placement_json_hash) = if draft.placement_glb_hash.is_some() {
        (placement_hash, None)
    } else { (None, placement_hash) };
    let writes_motion = motion.is_some() && placement_glb_hash.is_some();
    if !canvas_only { writes.push(PreparedWrite::edited_json(
        folder.join(SCENE_PORTALS_FILE_NAME),
        &draft.portals,
    )); }

    if let Some(boundaries) = draft.boundaries.as_ref() {
        let world_bounds = draft
            .manifest
            .world_bounds()
            .ok_or_else(|| "场景世界范围无效，无法保存区域边界".to_owned())?;
        boundaries.validate(&draft.scene_id, world_bounds)?; // 未闭合或越界草稿在任何暂存前拒绝。
        writes.push(PreparedWrite::edited_json(
            safe_asset_path(root, &draft.boundary_asset_path())?,
            boundaries,
        ));
    }

    let (surface_definition_changed, surface_weights_changed, water_changed) =
        prepare_canvas_writes(io, root, draft, &mut writes)?;
    if !canvas_only && let Some((catalog_path, catalog_bytes)) = prepare_optional_catalog_bytes(&root, draft)? {
        writes.push(PreparedWrite::new(catalog_path, catalog_bytes)); // 目录始终是本批最后一个可见目标。
    }
    super::output_paths::validate_preserved_document_outputs(root, draft, &writes, domain_hash.is_some())?;
    // 根批次先拒绝领域正文与普通目标的别名，后续清单重编码不能移除真实领域写项后冒用它的权限。
    Ok(PreparedDraftWrites {
        domain_hash,
        motion,
        writes_motion,
        writes,                     // transaction会在创建首个stage前再次拒绝任何目标路径别名。
        placements_changed,         // 主线程据此决定是否建立正式placement交接门。
        adopted_placements,
        placement_glb_hash,
        placement_json_hash,
        surface_definition_changed, // 主线程据此决定是否发布唯一正式地表定义句柄。
        surface_weights_changed,    // 主线程据此决定是否显式重载权重KTX2。
        water_changed,
    })
}

/// 预览只取同一批延迟写项的目标，不执行图像派生、创建 stage 或重新编码场景模型。
pub(super) fn prepare_canvas_writes<'a>(
    io: SceneIo,
    root: &Path,
    draft: &'a EditorSceneDraft,
    writes: &mut Vec<PreparedWrite<'a>>,
) -> Result<(bool, bool, bool), DraftSaveError> {
    let canvas_only = draft.terrain_documents.detached;
    let container = draft.manifest.terrains.is_some() && !canvas_only;
    let root_water = super::super::terrain_documents::root_water::source(draft);
    let folder = root.join(draft.folder.trim_end_matches('/'));
    let water_json_path = resolve_water_json_output_path(
        &root,
        &draft.folder,
        root_water.asset_path,
        root_water.water.is_some(),
    )?; // 旧场景自定义water_path继续写回目录实际声明的私有文件。
    let reserved_asset_paths = collect_reserved_asset_paths(&root, draft)?;
    let water_files = (io.prepare_water)(
        &root,
        &draft.scene_id,
        &draft.folder,
        root_water.water,
        root_water.dirty_layers,
        root_water.masks,
        &reserved_asset_paths,
    )?; // 水域正式格式、运行时预算、输出路径与R8长度全部先纯验收。
    let mut surface_definition_changed = false; // 未声明地表的场景不制造定义写入或资产事件。
    let mut surface_weights_changed = false; // 高度等无关保存不能误触发权重纹理重载。
    if !container && let Some(surface) = draft.surface.as_ref() {
        if surface.schema_version != SCENE_SURFACE_SCHEMA_VERSION
            || surface.scene_id != draft.scene_id
            // 空层表是删除最后一层后的合法状态；像素完整性由配对编码验证。
            || surface.layers.iter().any(|layer| {
                layer.id.trim().is_empty()
                    || layer.label.trim().is_empty()
                    || layer.preset_id.trim().is_empty()
            })
        {
            return Err(format!(
                "场景{}的地表版本、身份或预设引用无效",
                draft.scene_id
            ).into());
        }
        let mut layer_ids = BTreeSet::new();
        if surface
            .layers
            .iter()
            .any(|layer| !layer_ids.insert(layer.id.as_str()))
        {
            return Err(format!("场景{}包含重复地表层 ID", draft.scene_id).into());
        }
        let surface_path = folder.join(SCENE_SURFACE_FILE_NAME); // 比较与正式事务必须指向同一权威JSON。
        let saved_surface_bytes = std::fs::read(&surface_path).ok(); // 有界后台保存任务只读取这一份小型定义。
        (surface_definition_changed, surface_weights_changed) =
            surface_write_changes(saved_surface_bytes.as_deref(), surface, draft.surface_dirty); // 定义与权重发布证据必须和本批目标由同一纯决定产生。
        if surface_definition_changed {
            writes.push(PreparedWrite::edited_json(surface_path, surface)); // 原件损坏时拒绝整批，不把解析失败当作新建。
        }
        if draft.surface_dirty {
            let weights = draft
                .surface_weights
                .as_ref()
                .ok_or_else(|| "地表标记为已修改但缺少 RGBA8 权重作者源".to_owned())?;
            let indices = draft
                .surface_indices
                .as_ref()
                .ok_or_else(|| "地表标记为已修改但缺少 RGBA32 索引作者源".to_owned())?;
            validate_grid_len("地表RGBA8作者源", weights.len(), surface.resolution, 4)?;
            validate_grid_len("地表RGBA32索引源", indices.len(), surface.resolution, 16)?;
            let weight_source_path = safe_asset_path(&root, &surface.weight_source_path)?;
            let index_source_path = safe_asset_path(&root, &surface.index_source_path)?;
            let weight_texture_path = safe_asset_path(&root, &surface.weight_texture_path)?;
            let index_texture_path = safe_asset_path(&root, &surface.index_texture_path)?;
            writes.push(PreparedWrite::borrowed(
                index_source_path,
                indices.as_slice(),
            ));
            writes.push(PreparedWrite::borrowed(
                weight_source_path,
                weights.as_slice(),
            ));
            let resolution = surface.resolution;
            let layer_count = u32::try_from(surface.layers.len())
                .map_err(|_| "场景地表层数量超出 u32 可表达范围".to_owned())?;
            let pending_weight_texture = Arc::new(Mutex::new(None::<Vec<u8>>));
            let pending_weight_for_index = Arc::clone(&pending_weight_texture);
            writes.push(PreparedWrite::deferred(index_texture_path, move || {
                let (index_texture, weight_texture) =
                    encode_surface_maps(indices, weights, resolution, layer_count)?;
                *pending_weight_for_index
                    .lock()
                    .map_err(|_| "地表派生纹理临时槽被破坏".to_owned())? = Some(weight_texture);
                Ok(index_texture)
            })); // 同一次聚合保证两张纹理各级 Mip 严格匹配。
            writes.push(PreparedWrite::deferred(weight_texture_path, move || {
                pending_weight_texture
                    .lock()
                    .map_err(|_| "地表派生纹理临时槽被破坏".to_owned())?
                    .take()
                    .ok_or_else(|| "地表索引 Mip 未先完成，无法发布匹配权重".to_owned())
            })); // 索引 stage 完成后只短暂保留一张权重 KTX2，不重算全图。
        }
    }

    let vegetation_source = if container {
        super::super::terrain_documents::root_vegetation::source(draft)
    } else {
        Some(super::super::terrain_documents::root_vegetation::VegetationSource::active(draft))
    };
    if let Some(source) = vegetation_source.filter(|source| !container || source.has_document()) {
        prepare_vegetation_writes(root, &draft.folder, &source, writes)?;
    }

    if !container { super::super::puddles::prepare_writes(&root, draft, writes)?; }
    let mut water_changed = false;
    if let Some(water) = root_water.water {
        let path = water_json_path.expect("存在水域资产时上方已解析权威JSON路径");
        water_changed = !water_files.is_empty() || (!container && draft.terrain_dirty)
            || root_water.registration_required
            || !std::fs::read(&path).ok().is_some_and(|bytes| saved_water_bytes_match(&bytes, water));
        for prepared in water_files {
            let resolution = prepared.resolution;
            let texture_mask = prepared.mask.clone();
            writes.push(PreparedWrite::shared(prepared.source_path, prepared.mask));
            writes.push(PreparedWrite::deferred(prepared.texture_path, move || {
                encode_r8(texture_mask.as_slice(), resolution)
            })); // 每个最大水层KTX2完成stage后即释放，再编码下一层。
        }
        if water_changed || !canvas_only && !container {
            writes.push(PreparedWrite::edited_json(path, water));
        } // 独立画布仅其他作者域变化时不重发相同水JSON；真实水改动仍与R8/KTX2共用唯一事务。
    }
    Ok((surface_definition_changed, surface_weights_changed, water_changed))
}

/// 仅确实缺失的摆放文档按新建处理。原有目录、扩展和未编辑的条目共同进入同一候选。
fn prepare_placements_write<'a>(
    root: &Path,
    draft: &'a EditorSceneDraft,
    writes: &mut Vec<PreparedWrite<'a>>,
    deleted: &std::collections::HashSet<String>,
) -> Result<(bool, Option<String>, Option<crate::authoring::scene_motion::SceneMotionDocument>, Option<ScenePlacementsAsset>), DraftSaveError> {
    let relative = draft.placements_path();
    let path = safe_asset_path(root, &relative)?;
    let Some(expected) = &draft.placement_glb_hash else {
        use feathrise_scene_content::authoring_io::{bytes_hash, edit_json_bytes, parse_json_bytes};
        let previous = match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(DraftSaveError::from(format!("读取摆放 {} 失败：{e}", path.display())).with_read_failure(&path)),
        };
        // 生成候选和发布时分别核对。即使外部写手稍后还原磁盘，也不能把中途读到的扩展写回。
        if let Some(expected) = &draft.placement_json_hash {
            let actual = previous.as_deref().map(bytes_hash);
            feathrise_scene_content::authoring_io::compare_content_hash(expected, actual.as_deref().unwrap_or("missing"))
                .map_err(|e| DraftSaveError::from(e).with_conflict(&path))?;
        }
        let (placements_changed, folders_changed) = json_changes(previous.as_deref(), draft)
            .map_err(|e| DraftSaveError::from(format!("摆放 {}：{e}", path.display())).with_read_failure(&path))?;
        let hash = if placements_changed || folders_changed {
            let mut bytes = match previous {
                Some(original) if placements_changed => edit_json_bytes(&path, &original, &draft.placements)?,
                Some(original) => original,
                None => super::transaction::encode_json_bytes(&path, &draft.placements)?,
            };
            if folders_changed {
                let mut document: serde_json::Value = parse_json_bytes(&bytes).map_err(|e| e.to_string())?;
                let fields = document.as_object_mut().ok_or("场景摆放目录格式无效")?;
                super::super::placement_folders::write_fields(fields, &draft.object_folders);
                bytes = edit_json_bytes(&path, &bytes, &document)?;
            }
            let hash = bytes_hash(&bytes);
            writes.push(PreparedWrite::new(path, bytes));
            Some(hash)
        } else { None };
        return Ok((placements_changed, hash, None, None));
    };
    let previous = std::fs::read(&path).map_err(|error| {
        let failure = DraftSaveError::from(format!("读取场景 GLB {} 失败：{error}", path.display()));
        if error.kind() == std::io::ErrorKind::NotFound { failure.with_conflict(&path) } else { failure.with_read_failure(&path) }
    })?;
    let (placements_changed, hash, motion, adopted, bytes) = prepare_main_glb_write(
        &path, &previous, MainGlbDraft {
            display_name: &draft.manifest.display_name,
            relative: &relative, expected, placements: &draft.placements, folders: &draft.object_folders,
            motion: &draft.motion, edits: &draft.source_glb_edits, deleted,
        },
    )?;
    if let Some(bytes) = bytes { writes.push(PreparedWrite::new(path, bytes)); }
    Ok((placements_changed, hash, motion, adopted))
}

/// 普通保存与 Blender 交接使用同一个主 GLB 候选，写入者只决定本批有哪些目标文件。
pub(in crate::authoring) struct MainGlbDraft<'a> {
    pub display_name: &'a str,
    pub relative: &'a str,
    pub expected: &'a str,
    pub placements: &'a ScenePlacementsAsset,
    pub folders: &'a super::super::placement_folders::PlacementFolders,
    pub motion: &'a crate::authoring::scene_motion::SceneMotionDocument,
    pub edits: &'a super::super::source_glbs::SourceGlbEdits,
    pub deleted: &'a std::collections::HashSet<String>,
}

pub(in crate::authoring) fn prepare_main_glb_write(
    path: &Path, previous: &[u8], draft: MainGlbDraft<'_>,
) -> Result<(bool, Option<String>, Option<crate::authoring::scene_motion::SceneMotionDocument>,
    Option<ScenePlacementsAsset>, Option<Vec<u8>>), DraftSaveError> {
    use feathrise_scene_content::authoring_io::bytes_hash;
    use feathrise_scene_glb::{read_scene_placements, replace_scene_author_placements};
    let MainGlbDraft { relative, display_name, expected, placements, folders, motion, edits, deleted } = draft;
    let conflict = |message: String| DraftSaveError::from(message).with_conflict(path);
    verify_placement_glb_hash(expected, &bytes_hash(&previous)).map_err(conflict)?;
    let original = read_scene_placements(previous, relative)?;
    let standard = feathrise_scene_glb::read_scene_glb_name(previous, placements.scene_id.as_str())?;
    feathrise_editor_scene_model::browser::scene_name::check_main_name(standard, display_name, display_name).map_err(conflict)?;
    let source = edits.scene_version(relative);
    let encoded = source.map(|version| version.encoded_bytes()).transpose()?;
    let base = encoded.as_ref().map_or(previous, |bytes| bytes.as_slice());
    let (staged, desired) = if let Some(source) = source {
        if source.original_hash != expected { return Err(conflict("主场景网格来源的磁盘基线已变化".into())); }
        let staged = read_scene_placements(base, relative)?;
        let merged = super::scene_native_merge::merge(&original, &staged, placements, Some(source))?;
        (staged, std::borrow::Cow::Owned(merged))
    } else { (original, std::borrow::Cow::Borrowed(placements)) };
    let patch_placements = staged.placements != desired.placements;
    let placements_changed = patch_placements || source.is_some();
    let folders_changed = feathrise_editor_scene_glb::placement_folders::read_glb(base)? != *folders;
    // 原件引用必须在当前批次修改之前可核对。唯一能自动恢复的是仍保留完整父链的旧动画目标。
    let recovered = if source.is_some() {
        // 已有网格候选必须与打开时的原件对照，不能把本次编辑断开的目标当成历史问题修补。
        feathrise_editor_animation_model::data::GlbStructure::publication_repair(previous, base)?
    } else if feathrise_scene_glb::references::inspect_glb_references(base)?.missing_bindings.is_empty() {
        None
    } else {
        Some(feathrise_scene_glb::references::repair_glb_references(base)?)
    };
    let repair = recovered.is_some();
    if !placements_changed && !motion.dirty && !folders_changed && !repair {
        return Ok((false, None, None, None, None));
    }
    feathrise_editor_scene_files::check_scene_external(edits, relative).map_err(conflict)?;
    // 删除票据以当前文档的同一修订为准。仅有差集说明暂时脱离，不能据此清空作者字段或关键帧。
    let mut removed = std::collections::HashSet::new();
    if patch_placements && !deleted.is_empty() {
        removed.extend(staged.placements.iter().filter(|record| deleted.contains(&record.id)).map(|record| record.id.as_str()));
        for record in &desired.placements { removed.remove(record.id.as_str()); }
    }
    if let Some(id) = removed.iter().find(|id| motion.has_transform_track(id)) {
        return Err(format!("对象 {id} 仍有关联的变换动画，请先处理相应轨道再删除").into());
    }
    let pruned = motion.without_removed_material_targets(&removed);
    let motion = pruned.as_ref().unwrap_or(motion);
    let ids = removed.iter().map(|id| (*id).to_owned()).collect();
    let base = recovered.as_deref().unwrap_or(base);
    // 同批编辑动画时先保留待删对象，让新对象、动画和材质键在完整图上合并。
    // 随后 SDK 在最终图上检查所有剩余引用，只有整份候选成功才会进入保存事务。
    let intermediate = (motion.dirty && !removed.is_empty()).then(|| {
        let mut records = desired.as_ref().clone();
        records.placements.extend(staged.placements.iter().filter(|p| removed.contains(p.id.as_str())).cloned());
        records
    });
    let mut glb = if let Some(current) = &intermediate {
        replace_scene_author_placements(base, relative, current)?.unwrap_or_else(|| base.to_vec())
    } else if patch_placements {
        feathrise_scene_glb::replace_scene_author_placements_with_deletions(base, relative, &desired, &ids)?
            .ok_or("场景摆放变化未生成候选")?
    } else { base.to_vec() };
    let mut saved = None;
    if motion.dirty {
        let (bytes, receipt) = motion.encode_glb(path, glb, intermediate.as_ref().unwrap_or(&desired), false)?;
        glb = bytes;
        saved = Some(receipt);
    }
    if intermediate.is_some() {
        glb = feathrise_scene_glb::replace_scene_author_placements_with_deletions(&glb, relative, &desired, &ids)?
            .ok_or("删除摆放未生成候选")?;
    }
    if folders_changed {
        glb = feathrise_editor_scene_glb::placement_folders::write_glb(&glb, folders)?;
    }
    // 动画、网格与 Blender 交接共用同一候选，旧文件也在首次实际写入时迁移名称。
    if let Some(named) = feathrise_scene_glb::sync_scene_glb_names(&glb, placements.scene_id.as_str(), display_name)? {
        glb = named;
    }
    feathrise_scene_glb::references::validate_glb_references(&glb)?;
    if !removed.is_empty() || ((placements_changed || repair) && saved.is_none()) {
        saved = Some(saved.as_ref().unwrap_or(motion).refresh_file(path, &glb, &desired)?);
    }
    let digest = bytes_hash(&glb);
    if digest == expected { return Ok((false, None, saved, None, None)); }
    let adopted = (desired.placements != placements.placements).then(|| desired.into_owned());
    Ok((placements_changed, Some(digest), saved, adopted, Some(glb)))
}

pub(super) fn json_changes(previous: Option<&[u8]>, draft: &EditorSceneDraft) -> Result<(bool, bool), String> {
    let placements = previous.is_none_or(|bytes| !saved_placement_bytes_match(bytes, &draft.placements));
    // 无法解释的目录不是空目录，否则会用当前列表抹去另一种结构的原字段。
    let folders = previous.map(super::super::placement_folders::read_json).transpose()?
        .unwrap_or_default() != *draft.object_folders;
    Ok((placements, folders))
}

/// 排版和缺省值不算编辑。损坏原件进入受检编码时会被拒绝。
fn saved_placement_bytes_match(bytes: &[u8], snapshot: &ScenePlacementsAsset) -> bool {
    feathrise_scene_content::authoring_io::parse_json_bytes::<ScenePlacementsAsset>(bytes)
        .ok()
        .is_some_and(|saved| placement_documents_equal(&saved, snapshot))
}

/// 反序列化后重新规范化比较，避免缩进、字段顺序或默认空值制造伪地表热更新。
fn saved_surface_bytes_match(bytes: &[u8], snapshot: &SceneSurfaceAsset) -> bool {
    let Ok(saved) = feathrise_scene_content::authoring_io::parse_json_bytes::<SceneSurfaceAsset>(bytes) else {
        return false;
    };
    match (serde_json::to_value(saved), serde_json::to_value(snapshot)) {
        (Ok(saved), Ok(snapshot)) => saved == snapshot, // 结构化Value比较全部schema字段而不依赖JSON排版。
        _ => false, // 非有限浮点等不可序列化定义必须继续进入正式校验/重写失败路径。
    }
}

/// 水JSON语义比较只在保存IO任务内执行；清空末层与样条参数变化也会形成真实发布回执。
fn saved_water_bytes_match(bytes: &[u8], snapshot: &feathrise_scene_content::SceneWaterAsset) -> bool {
    let Ok(saved) = feathrise_scene_content::authoring_io::parse_json_bytes::<feathrise_scene_content::SceneWaterAsset>(bytes) else { return false; };
    match (serde_json::to_value(saved), serde_json::to_value(snapshot)) {
        (Ok(saved), Ok(snapshot)) => saved == snapshot,
        _ => false,
    }
}

/// 从磁盘语义快照和RGBA脏标记生成两个互不冒充的地表写入/发布决定。
fn surface_write_changes(
    saved_bytes: Option<&[u8]>,
    snapshot: &SceneSurfaceAsset,
    weights_dirty: bool,
) -> (bool, bool) {
    let definition_changed =
        !saved_bytes.is_some_and(|bytes| saved_surface_bytes_match(bytes, snapshot));
    (definition_changed, weights_dirty) // 高度保存不会再借定义JSON或权重KTX2制造伪热更新。
}

/// 地形密度、作者 R8 与植被图层描述进入同一保存事务。
fn prepare_vegetation_writes<'a>(
    root: &Path,
    folder: &str,
    source: &super::super::terrain_documents::root_vegetation::VegetationSource<'a>,
    writes: &mut Vec<PreparedWrite<'a>>,
) -> Result<(), String> {
    let Some(vegetation) = source.vegetation else { return Ok(()); };
    if let Some(authoring) = &vegetation.authoring {
        authoring.validate(&vegetation.layers)?;
        for layer in &authoring.layers {
            if !source.author_dirty_layers.contains(&layer.id) { continue; }
            let density = source.author_densities.get(&layer.id).cloned()
                .ok_or_else(|| format!("植被作者层{}缺少R8画布", layer.id))?;
            validate_grid_len(&format!("植被作者层{}的R8", layer.id), density.len(), layer.resolution, 1)?;
            writes.push(PreparedWrite::shared(safe_asset_path(root, &layer.density_source_path)?, density));
        }
    }
    prepare_vegetation_layer_writes(root, source, vegetation, writes)?;
    let path = root.join(folder).join(SCENE_VEGETATION_FILE_NAME);
    // 让事务先登记原件身份，再以这份原件合并图层，保存预览只需收集输出路径。
    writes.push(PreparedWrite::edited_json(path, vegetation));
    Ok(())
}

fn prepare_vegetation_layer_writes<'a>(
    root: &std::path::Path,
    source: &super::super::terrain_documents::root_vegetation::VegetationSource<'_>,
    vegetation: &feathrise_scene_content::SceneVegetationAsset,
    writes: &mut Vec<PreparedWrite<'a>>,
) -> Result<(), String> {
    for layer in &vegetation.layers {
        if !source.dirty_layers.contains(&layer.id) {
            continue;
        }
        let density = source
            .densities
            .get(&layer.id)
            .cloned()
            .ok_or_else(|| format!("植被层{}缺少R8作者源", layer.id))?;
        validate_grid_len(
            &format!("植被层{}的R8", layer.id),
            density.len(),
            layer.resolution,
            1,
        )?;
        let source_path = safe_asset_path(root, &layer.density_source_path)?;
        let texture_path = safe_asset_path(root, &layer.density_texture_path)?;
        let resolution = layer.resolution;
        if is_png_path(&source_path) {
            let png_density = density.clone();
            writes.push(PreparedWrite::deferred(source_path.clone(), move || {
                encode_density_png(png_density.as_slice(), resolution)
            })); // PNG内部RGB工作区与编码结果只存活到当前stage写完。
        } else {
            writes.push(PreparedWrite::shared(source_path.clone(), density.clone()));
        }
        if texture_path != source_path {
            writes.push(PreparedWrite::deferred(texture_path, move || {
                encode_r8(density.as_slice(), resolution)
            })); // HN-01等source==texture不重复写；正式KTX2也只逐项驻留。
        }
    }
    Ok(())
}

fn validate_grid_len(
    label: &str,
    actual_len: usize,
    resolution: [u32; 2],
    channels: usize,
) -> Result<(), String> {
    let expected_len = usize::try_from(resolution[0])
        .ok()
        .and_then(|width| {
            usize::try_from(resolution[1])
                .ok()
                .and_then(|height| width.checked_mul(height))
        })
        .and_then(|pixels| pixels.checked_mul(channels))
        .ok_or_else(|| format!("{label}尺寸超出平台地址空间"))?;
    if actual_len != expected_len {
        return Err(format!(
            "{label}为{actual_len}个元素，声明尺寸需要{expected_len}个"
        )); // 所有长度错误都在首个stage前拒绝，避免无意义的磁盘临时文件。
    }
    Ok(())
}

#[cfg(test)]
#[path = "batch_tests.rs"]
mod tests; // 保存纯预检与语义写入回归独立维护，生产批次文件保持职责紧凑。

#[cfg(test)]
#[path = "author_mesh_batch_tests.rs"]
mod author_mesh_tests; // 网格、动画和文件夹必须经同一正式事务保存。

#[cfg(test)]
#[path = "scene_name_tests.rs"]
mod scene_name_tests;
