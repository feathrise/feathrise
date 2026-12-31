//! 全局 PBR 地表目录、内容寻址纹理数组和场景引用保护事务。

use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use bevy::tasks::IoTaskPool;
use bevy::tasks::futures::check_ready;
use image::imageops::FilterType;
use feathrise_scene_content::{
    SCENE_SURFACE_SCHEMA_VERSION, SceneSurfaceAsset, ResolvedSurfacePresetCatalog, SURFACE_PRESET_CATALOG_ASSET_PATH,
    SURFACE_PRESET_SCHEMA_VERSION, SurfacePresetCatalogAsset, SurfacePresetDescriptor,
    SurfacePresetRegistry, authoring_io::{bytes_hash, read_json_file},
};
use sha2::{Digest, Sha256};
use feathrise_editor_assets::preset_catalog::PresetCatalog;
use feathrise_editor_assets::files::{read_scene_catalog, read_scene_manifest_for_reference_check, scene_terrain_document_paths};

use super::types::{
    SurfaceCatalogAdoption, SurfaceCatalogWriteResult, SurfaceDraftMode, SurfacePresetEditorState,
};
use crate::helpers::{
    Rgba8ArrayKind, encode_rgba8_array, safe_asset_path, workspace_asset_root,
};
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};
use feathrise_editor_surface_model::{host::SurfaceEditorHost, system_params::*};

type SurfaceCatalogMutation = feathrise_editor_core::preset_catalog::CatalogMutation<SurfacePresetDescriptor>;

const CATALOG: PresetCatalog<SurfacePresetCatalogAsset, SurfacePresetDescriptor> = PresetCatalog {
    kind: "地表预设",
    path: SURFACE_PRESET_CATALOG_ASSET_PATH,
    entries: |catalog| &mut catalog.presets,
    id: |preset| &preset.id,
    label: |preset| &preset.label,
    validate: |catalog| ResolvedSurfacePresetCatalog::build(catalog).map(|_| ()),
    same: PartialEq::eq,
    validate_edit: None,
    references: scan_scene_references,
};

/// 公共保存与工程保存全部通过这一个入口冻结地表文档，再交给原后台事务。
pub(super) fn save_draft(
    state: &mut SurfacePresetEditorState,
    registry: Option<&SurfacePresetRegistry>,
    tab: u64,
) -> Result<(), String> {
    let registry = registry.ok_or("PBR 地表预设目录尚未加载")?;
    let draft = state.active_draft(PresetWorkspaceTab::Surface(tab)).ok_or("地表预设标签已关闭")?;
    let mode = draft.mode.clone();
    let descriptor = draft.descriptor.clone();
    start_upsert(state, registry, &mode, descriptor, tab)
}

fn start_upsert(
    state: &mut SurfacePresetEditorState,
    registry: &SurfacePresetRegistry,
    mode: &SurfaceDraftMode,
    descriptor: SurfacePresetDescriptor,
    tab_id: u64,
) -> Result<(), String> {
    ensure_writable(state, registry)?;
    let feedback_target =
        feathrise_editor_core::EditorStatusTarget::new(&descriptor.id, &descriptor.label);
    let mutation = SurfaceCatalogMutation::Upsert {
        original_id: match mode {
            SurfaceDraftMode::Create => None,
            SurfaceDraftMode::Edit { original_id } => Some(original_id.clone()),
        },
        descriptor,
    };
    let baseline = baseline_catalog(registry);
    CATALOG.mutate(baseline.clone(), &mutation)?; // 提前验证结构；贴图校验与烘焙都留在后台。
    let baseline_revision = registry.revision;
    let root = workspace_asset_root();
    state.catalog_save.begin("surface", tab_id, baseline_revision, root.join(SURFACE_PRESET_CATALOG_ASSET_PATH));
    state.status = "正在后台校验贴图并保存地表预设…".to_owned();
    state.save_feedback_target = Some(feedback_target); // 所有原预检通过后才登记反馈，不改变任务输入。
    state.save_feedback_error = None;
    state.write_task = Some(IoTaskPool::get().spawn(async move {
        write_catalog_transaction(root, baseline, mutation, baseline_revision, Some(tab_id))
    }));
    Ok(())
}

pub(super) fn start_delete(
    state: &mut SurfacePresetEditorState,
    registry: &SurfacePresetRegistry,
    editor: &mut dyn SurfaceEditorHost,
    preset: &SurfacePresetDescriptor,
) -> Result<(), String> {
    ensure_writable(state, registry)?;
    editor.start_delete_check(preset.id.clone())?;
    state.delete_preflight = Some(registry.revision);
    state.status = "正在检查当前和停放草稿的地表引用；再次点击删除可取消检查…".into();
    state.save_feedback_target = None; // 删除沿用原提示，不占用本批保存回执。
    state.save_feedback_error = None;
    Ok(())
}

fn advance_delete_preflight(
    state: &mut SurfacePresetEditorState,
    editor: &mut dyn SurfaceEditorHost,
    registry: Option<&SurfacePresetRegistry>,
) {
    let Some(baseline_revision) = state.delete_preflight else { return; };
    let result = registry
        .filter(|registry| registry.revision == baseline_revision && registry.last_error.is_none())
        .ok_or_else(|| "删除检查期间地表预设目录已变化；未写入文件，请重新确认删除".to_owned())
        .and_then(|registry| editor.poll_delete_check(registry).map(|id| id.map(|id| (id, registry))));
    match result {
        Ok(None) => {}
        Err(error) => {
            state.delete_preflight = None;
            editor.finish_delete();
            editor.set_status(error.clone());
            state.status = error;
        }
        Ok(Some((id, registry))) => {
            state.delete_preflight = None;
            let baseline = baseline_catalog(registry);
            let mutation = SurfaceCatalogMutation::Delete { id };
            let root = workspace_asset_root();
            state.status = "正在后台扫描全部场景引用；无引用后才会重建数组并删除…".into();
            state.write_task = Some(IoTaskPool::get().spawn(async move {
                write_catalog_transaction(root, baseline, mutation, baseline_revision, None)
            }));
        }
    }
}

fn ensure_writable(
    state: &SurfacePresetEditorState,
    registry: &SurfacePresetRegistry,
) -> Result<(), String> {
    if state.busy() {
        return Err("已有地表目录保存或热采用任务正在进行".to_owned());
    }
    if registry.revision == 0 {
        return Err("地表预设目录尚未形成第一份有效快照".to_owned());
    }
    if let Some(error) = registry.last_error.as_deref() {
        return Err(format!("当前地表目录加载失败，修复后才能写入：{error}"));
    }
    Ok(())
}

fn baseline_catalog(registry: &SurfacePresetRegistry) -> SurfacePresetCatalogAsset {
    let (base, normal, arm_height) = registry.resolved.array_paths();
    SurfacePresetCatalogAsset {
        schema_version: SURFACE_PRESET_SCHEMA_VERSION,
        texture_resolution: registry.resolved.texture_resolution(),
        base_color_array_path: base.to_owned(),
        normal_array_path: normal.to_owned(),
        arm_height_array_path: arm_height.to_owned(),
        presets: registry.presets().to_vec(),
    }
}

fn write_catalog_transaction(
    root: PathBuf,
    baseline: SurfacePresetCatalogAsset,
    mutation: SurfaceCatalogMutation,
    baseline_revision: u64,
    tab_id: Option<u64>,
) -> Result<SurfaceCatalogWriteResult, feathrise_editor_core::preset_catalog::CatalogFailure> {
    // 公共事务在作者锁内核对磁盘和引用，数组与烘焙回执先写，目录最后切换。
    let derived = CATALOG.publish(&root, &baseline, &mutation, |updated| {
        // 纯参数调整复用已证实的数组，未改动草稿的显式保存仍允许重建贴图。
        if *updated != baseline && bake_receipt::can_reuse(&root, &baseline, updated) {
            Ok(Vec::new())
        } else {
            prepare_baked_arrays(&root, updated)
        }
    })?;
    #[cfg(feature = "validation")]
    let published_at = std::time::Instant::now(); // 计时以目录文件真正发布成功为界。
    let (preset_id, deleted, message) = match mutation {
        SurfaceCatalogMutation::Upsert {
            original_id: None,
            descriptor,
        } => (
            descriptor.id,
            false,
            format!("已新建 PBR 地表预设“{}”", descriptor.label),
        ),
        SurfaceCatalogMutation::Upsert {
            original_id: Some(_),
            descriptor,
        } => (
            descriptor.id,
            false,
            format!("已更新 PBR 地表预设“{}”", descriptor.label),
        ),
        SurfaceCatalogMutation::Delete { id } => {
            (id, true, "已安全删除 PBR 地表预设并重建数组".to_owned())
        }
    };
    Ok(SurfaceCatalogWriteResult {
        derived,
        baseline_revision,
        preset_id,
        deleted,
        tab_id,
        message,
        #[cfg(feature = "validation")]
        published_at,
    })
}

fn prepare_baked_arrays(
    root: &Path,
    catalog: &mut SurfacePresetCatalogAsset,
) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
    let mut sources = BTreeMap::new();
    let (base, normal, arm_height) = build_texture_arrays(root, catalog, &mut sources)?;
    let digest = array_digest(&base, &normal, &arm_height);
    catalog.base_color_array_path = format!("config/surface_presets/base-{digest}.ktx2");
    catalog.normal_array_path = format!("config/surface_presets/normal-{digest}.ktx2");
    catalog.arm_height_array_path = format!("config/surface_presets/arm-height-{digest}.ktx2");
    ResolvedSurfacePresetCatalog::build(catalog)?;
    let receipt_path = safe_asset_path(root, bake_receipt::PATH)?;
    // 回执是可重建的编辑器数据，保留占用同路径的目录或特殊文件，仍可完成正式烘焙。
    let receipt = if bake_receipt::can_write(&receipt_path) {
        let bytes = bake_receipt::encode(catalog, &sources, [&base, &normal, &arm_height])?;
        Some((receipt_path, bytes))
    } else {
        None
    };
    let mut files = bake_receipt::array_paths(catalog)
        .into_iter()
        .zip([base, normal, arm_height])
        .map(|(path, bytes)| Ok((safe_asset_path(root, path)?, bytes)))
        .collect::<Result<Vec<_>, String>>()?;
    files.extend(receipt);
    Ok(files)
}

fn build_texture_arrays(
    root: &Path,
    catalog: &SurfacePresetCatalogAsset,
    source_hashes: &mut BTreeMap<String, String>,
) -> Result<(Vec<u8>, Vec<u8>, Vec<u8>), String> {
    let resolution = catalog.texture_resolution;
    // 同一路径常被多个仅乘色或参数不同的预设复用；一次事务只解码、缩放一次，
    // 后续切片克隆已经统一尺寸的 RGBA 数据，避免重复读取 4K 源图拖慢开发者保存。
    let [base, normal, arm_height] = SurfaceTextureSlot::ALL;
    let bases = build_texture_slices(root, catalog, base, source_hashes)?;
    let normals = build_texture_slices(root, catalog, normal, source_hashes)?;
    let arm_heights = build_texture_slices(root, catalog, arm_height, source_hashes)?;
    Ok((
        encode_rgba8_array(&bases, resolution, base.array_kind())?,
        encode_rgba8_array(&normals, resolution, normal.array_kind())?,
        encode_rgba8_array(&arm_heights, resolution, arm_height.array_kind())?,
    ))
}

/// 保存与只读材质样块共用三种源图语义，通道顺序与正式材质绑定一致。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SurfaceTextureSlot {
    BaseColor,
    Normal,
    ArmHeight,
}

impl SurfaceTextureSlot {
    pub(super) const ALL: [Self; 3] = [Self::BaseColor, Self::Normal, Self::ArmHeight];

    pub(super) fn source(self, preset: &SurfacePresetDescriptor) -> Option<&str> {
        match self {
            Self::BaseColor => preset.base_color_texture_path.as_deref(),
            Self::Normal => preset.normal_texture_path.as_deref(),
            Self::ArmHeight => preset.arm_height_texture_path.as_deref(),
        }
    }

    pub(super) fn fallback(self) -> [u8; 4] {
        match self {
            Self::BaseColor => [255, 255, 255, 255],
            Self::Normal => [128, 128, 255, 255],
            Self::ArmHeight => [255, 255, 255, 128],
        }
    }

    pub(super) fn array_kind(self) -> Rgba8ArrayKind {
        match self {
            Self::BaseColor => Rgba8ArrayKind::SrgbColor,
            Self::Normal => Rgba8ArrayKind::TangentNormal,
            Self::ArmHeight => Rgba8ArrayKind::LinearData,
        }
    }
}

fn build_texture_slices(
    root: &Path,
    catalog: &SurfacePresetCatalogAsset,
    slot: SurfaceTextureSlot,
    source_hashes: &mut BTreeMap<String, String>,
) -> Result<Vec<Vec<u8>>, String> {
    let mut source_to_slice = BTreeMap::<Option<String>, usize>::new();
    let mut slices = Vec::<Vec<u8>>::with_capacity(catalog.presets.len());
    for preset in &catalog.presets {
        let key = slot.source(preset).map(str::to_owned);
        let slice = if let Some(index) = source_to_slice.get(&key).copied() {
            slices[index].clone() // 数组编码需要每层连续数据，但无需再次解码和Lanczos重采样。
        } else {
            let slice = load_rgba_slice(
                root,
                key.as_deref(),
                catalog.texture_resolution,
                slot,
                Some(source_hashes),
            )?;
            source_to_slice.insert(key, slices.len());
            slice
        };
        slices.push(slice);
    }
    Ok(slices)
}

pub(super) fn load_rgba_slice(
    root: &Path,
    relative: Option<&str>,
    resolution: [u32; 2],
    slot: SurfaceTextureSlot,
    source_hashes: Option<&mut BTreeMap<String, String>>,
) -> Result<Vec<u8>, String> {
    let Some(relative) = relative else {
        let fallback = slot.fallback();
        let pixel_count = usize::try_from(resolution[0])
            .ok()
            .and_then(|width| {
                usize::try_from(resolution[1])
                    .ok()
                    .and_then(|height| width.checked_mul(height))
            })
            .ok_or_else(|| "PBR 回退切片尺寸超出当前平台可表达范围".to_owned())?;
        let byte_count = pixel_count
            .checked_mul(fallback.len())
            .ok_or_else(|| "PBR 回退切片字节数溢出".to_owned())?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(byte_count)
            .map_err(|error| format!("无法为 PBR 回退切片分配{byte_count}字节：{error}"))?;
        for _ in 0..pixel_count {
            output.extend_from_slice(&fallback);
        }
        return Ok(output);
    };
    let path = safe_asset_path(root, relative)?;
    let image = if let Some(source_hashes) = source_hashes {
        // 正式烘焙的摘要来自解码的同一份字节；跨通道读取到不同版本时拒绝混合快照。
        let bytes = std::fs::read(&path)
            .map_err(|error| format!("读取 PBR 源图{}失败：{error}", path.display()))?;
        let digest = bytes_hash(&bytes);
        if source_hashes.get(relative).is_some_and(|prior| prior != &digest) {
            return Err(format!(
                "PBR 源图{}在烘焙过程中发生变化，请重新保存",
                path.display()
            ));
        }
        source_hashes.insert(relative.to_owned(), digest);
        image::ImageFormat::from_path(&path)
            .and_then(|format| image::ImageReader::with_format(Cursor::new(bytes), format).decode())
    } else {
        image::open(&path)
    }
    .map_err(|error| format!("解码 PBR 源图{}失败：{error}", path.display()))?;
    let had_alpha = image.color().has_alpha();
    let rgba = image.to_rgba8();
    let mut resized =
        image::imageops::resize(&rgba, resolution[0], resolution[1], FilterType::Lanczos3)
            .into_raw();
    if slot == SurfaceTextureSlot::ArmHeight && !had_alpha {
        for pixel in resized.chunks_exact_mut(4) {
            pixel[3] = 128; // 普通RGB ARM没有高度通道，使用中性高度而非错误的全白凸起。
        }
    }
    if slot == SurfaceTextureSlot::Normal {
        for pixel in resized.chunks_exact_mut(4) {
            let x = f32::from(pixel[0]) / 127.5 - 1.0;
            let y = f32::from(pixel[1]) / 127.5 - 1.0;
            let z = f32::from(pixel[2]) / 127.5 - 1.0;
            let length = (x * x + y * y + z * z).sqrt();
            let normal = if length > 0.000_001 {
                [x / length, y / length, z / length]
            } else {
                [0.0, 0.0, 1.0]
            };
            for (target, value) in pixel[..3].iter_mut().zip(normal) {
                *target = ((value.clamp(-1.0, 1.0) * 0.5 + 0.5) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        }
    }
    Ok(resized)
}

fn array_digest(base: &[u8], normal: &[u8], arm_height: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(base);
    hasher.update(normal);
    hasher.update(arm_height);
    hasher
        .finalize()
        .iter()
        .take(10)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn scan_scene_references(
    root: &Path,
    preset: &SurfacePresetDescriptor,
) -> Result<Vec<String>, String> {
    let catalog = read_scene_catalog(root)?;
    let names = preset_reference_names(preset);
    let mut references = Vec::new();
    for entry in catalog.scenes {
        let manifest = read_scene_manifest_for_reference_check(root, &entry)?;
        let paths = scene_terrain_document_paths(entry.surface_path.as_deref(), &manifest,
            |object| object.surface_path.as_deref());
        let mut referenced = false;
        for relative in paths {
            let path = safe_asset_path(root, relative)?;
            let surface: SceneSurfaceAsset = read_json_file(&path)
                .map_err(|error| format!("场景{}地表文件不可用：{error}", entry.id))?;
            if surface.schema_version != SCENE_SURFACE_SCHEMA_VERSION || surface.scene_id != entry.id {
                return Err(format!(
                    "场景{}地表版本或身份不一致，不能安全删除预设",
                    entry.id
                ));
            }
            referenced |= surface.layers.iter().any(|layer| names.contains(layer.preset_id.as_str()));
        }
        if referenced {
            references.push(format!("{}({})", entry.display_name, entry.id));
        }
    }
    Ok(references)
}

fn preset_reference_names(preset: &SurfacePresetDescriptor) -> BTreeSet<&str> {
    std::iter::once(preset.id.as_str())
        .chain(preset.aliases.iter().map(String::as_str))
        .collect()
}

/// 文件发布后只重载目录；内容寻址数组由新目录句柄首次加载，不会与旧切片表混用。
pub(crate) fn poll_catalog_write(
    editor: &mut dyn SurfaceEditorHost,
    workspace: &mut PresetWorkspaceState,
    params: PersistenceParams,
) {
    let PersistenceParams {
        mut state,
        registry,
        asset_server,
    } = params;
    if state.delete_preflight.is_some() {
        advance_delete_preflight(&mut state, editor, registry.as_deref());
    }
    if let Some(task) = state.write_task.as_mut()
        && let Some(result) = check_ready(task)
    {
        state.write_task = None;
        match result {
            Ok(result) => {
                state.catalog_save.published(result.derived);
                #[cfg(feature = "validation")]
                {
                    state.last_write_published = result.tab_id.map(|id| (id, result.published_at));
                }
                asset_server.reload(SURFACE_PRESET_CATALOG_ASSET_PATH);
                state.status = "文件批次已发布，正在等待运行时原子采用新目录…".to_owned();
                state.adoption = Some(SurfaceCatalogAdoption {
                    baseline_revision: result.baseline_revision,
                    preset_id: result.preset_id,
                    deleted: result.deleted,
                    tab_id: result.tab_id,
                    message: result.message,
                });
            }
            Err(error) => {
                let error = state.catalog_save.failed(error);
                editor.finish_delete();
                editor.set_status(error.clone());
                state.status = error;
                if let Some(target) = state.save_feedback_target.take() {
                    editor.record_operation_result(
                        feathrise_editor_core::EditorStatusOperation::SurfacePresetSave,
                        &target,
                        feathrise_editor_core::EditorStatusKind::Error,
                    );
                }
            }
        }
    }
    let Some(adoption) = state.adoption.as_ref() else {
        return;
    };
    let registry_changed = registry
        .as_ref()
        .is_some_and(|registry| registry.is_changed());
    let submitted_tab = adoption.tab_id;
    let Some(registry) = registry.as_deref() else {
        return;
    };
    if registry.revision <= adoption.baseline_revision {
        if adoption.deleted && let Some(error) = registry.last_error.as_deref() {
            let message = format!("地表预设已写盘，但新目录采用失败：{error}；请修复后等待重载，或关闭工程放弃现场");
            editor.report_delete_adoption_failure(message.clone());
            state.status = message;
            return;
        }
        if registry_changed || state.save_feedback_error.is_none() {
            state.catalog_save.adoption(submitted_tab, false, registry.last_error.as_deref());
            state.observe_save_adoption_error(editor, registry.last_error.as_deref()); // 只观察失败证据；原等待、重试和采用资格不变。
        }
        return;
    }
    let adopted = registry.resolve(&adoption.preset_id).is_some();
    if adopted == adoption.deleted {
        let message = registry.last_error.as_deref().map_or_else(
            || "目录修订已变化，但目标预设状态不匹配；可能又被外部修改".to_owned(),
            |error| format!("文件已发布，但新目录热采用失败：{error}"),
        );
        editor.set_status(message.clone());
        state.catalog_save.adoption(submitted_tab, false, Some(&message));
        state.status = message;
        if let Some(target) = state.save_feedback_target.take() {
            editor.record_operation_result(
                feathrise_editor_core::EditorStatusOperation::SurfacePresetSave,
                &target,
                feathrise_editor_core::EditorStatusKind::Error,
            );
        }
        state.adoption = None;
        editor.finish_delete();
        return;
    }
    let adoption = state.adoption.take().expect("上方已确认采用状态");
    if adoption.deleted {
        editor.finish_delete();
        if editor.selected_preset() == Some(&adoption.preset_id) {
            editor.set_selected_preset(None);
        }
    }
    if let Some(tab_id) = adoption.tab_id
        && let Some(saved) = registry.resolve(&adoption.preset_id).cloned()
        && let Some(draft) = state.draft_mut(tab_id)
    {
        // 保存预设只更新库中的定义。画笔继续使用原作者层及其预设 ID。
        draft.mode = SurfaceDraftMode::Edit {
            original_id: saved.id.clone(),
        };
        draft.descriptor = saved.clone();
        draft.baseline = saved;
        state.catalog_save.adoption(submitted_tab, true, None);
    } else if submitted_tab.is_some() {
        state.catalog_save.adoption(submitted_tab, false, Some("预设目录已发布，原标签已变化"));
    }
    state.active_field = None;
    state.input_buffer.clear();
    state.touch_ui();
    workspace.touch_ui();
    editor.set_status(adoption.message.clone());
    state.status = adoption.message;
    if let Some(target) = state.save_feedback_target.take() {
        editor.record_operation_result(
            feathrise_editor_core::EditorStatusOperation::SurfacePresetSave,
            &target,
            feathrise_editor_core::EditorStatusKind::Success,
        ); // 只在原有效目录采用分支发布最终成功，落盘阶段保持处理中。
    }
}

pub(super) mod bake_receipt {
    //! 地表纹理烘焙回执：核对作者源和三张派生数组能否随材质参数一起复用。

    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    use feathrise_scene_content::{
        SurfacePresetCatalogAsset,
        authoring_io::{bytes_hash, file_hash, read_json_file},
    };
    use serde_json::{Value, json};

    use super::SurfaceTextureSlot;
    use crate::helpers::safe_asset_path;

    pub(super) const PATH: &str = "config/surface_presets/.bake-receipt.json";
    // 解码、重采样、通道回退或 KTX2 编码规则变化时升版，旧回执自动走完整烘焙。
    const VERSION: u32 = 1;

    pub(super) fn can_write(path: &Path) -> bool {
        match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata.is_file() && !metadata.permissions().readonly(),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        }
    }

    pub(super) fn array_paths(catalog: &SurfacePresetCatalogAsset) -> [&str; 3] {
        [
            &catalog.base_color_array_path,
            &catalog.normal_array_path,
            &catalog.arm_height_array_path,
        ]
    }

    fn slice_layout(id: &str, sources: [Option<&str>; 3]) -> Value {
        json!({"id": id, "sources": sources})
    }

    fn layout(catalog: &SurfacePresetCatalogAsset) -> Value {
        let slices: Vec<_> = catalog
            .presets
            .iter()
            .map(|preset| {
                slice_layout(&preset.id, SurfaceTextureSlot::ALL.map(|slot| slot.source(preset)))
            })
            .collect();
        json!({"resolution": catalog.texture_resolution, "slices": slices})
    }

    fn read_current(root: &Path) -> Option<Value> {
        let path = root.join(PATH);
        if !std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
            return None;
        }
        let receipt = read_json_file::<Value>(&path).ok()?;
        (receipt["version"].as_u64() == Some(u64::from(VERSION))).then_some(receipt)
    }

    pub(super) fn can_reuse(
        root: &Path,
        baseline: &SurfacePresetCatalogAsset,
        updated: &SurfacePresetCatalogAsset,
    ) -> bool {
        let Some(receipt) = read_current(root) else {
            return false;
        };
        if receipt["layout"] != layout(updated) || receipt["layout"] != layout(baseline) {
            return false;
        }
        let sources = updated.presets.iter().flat_map(|preset| {
            SurfaceTextureSlot::ALL.into_iter().filter_map(|slot| slot.source(preset))
        });
        sources_match(root, &receipt, sources) && arrays_match(root, &receipt, array_paths(updated))
    }

    /// 坡面预览在后台只校验当前正式切片及其三路来源，避免读取其他预设源图。
    pub(crate) fn preview_slice_matches(
        root: &Path,
        resolution: [u32; 2],
        slice: u32,
        id: &str,
        sources: &[Option<String>; 3],
        arrays: &[String; 3],
    ) -> bool {
        let (Some(receipt), Ok(slice)) = (read_current(root), usize::try_from(slice)) else {
            return false;
        };
        let layout = &receipt["layout"];
        let sources = sources.each_ref().map(Option::as_deref);
        layout["resolution"] == json!(resolution)
            && layout["slices"][slice] == slice_layout(id, sources)
            && sources_match(root, &receipt, sources.into_iter().flatten())
            && arrays_match(root, &receipt, arrays.each_ref().map(String::as_str))
    }

    fn sources_match<'a>(root: &Path, receipt: &Value, sources: impl Iterator<Item = &'a str>) -> bool {
        let hashes = &receipt["source_sha256"];
        sources
            .collect::<BTreeSet<_>>()
            .into_iter()
            .all(|path| hash_matches(root, path, &hashes[path]))
    }

    fn arrays_match(root: &Path, receipt: &Value, paths: [&str; 3]) -> bool {
        paths.into_iter().enumerate().all(|(slot, path)| {
            let array = &receipt["arrays"][slot];
            array["path"].as_str() == Some(path) && hash_matches(root, path, &array["sha256"])
        })
    }

    fn hash_matches(root: &Path, path: &str, expected: &Value) -> bool {
        // 完整流式摘要识别同路径覆盖与等长损坏；公共工具对缺失文件返回 "missing"。
        expected.as_str().is_some_and(|expected| {
            expected.len() == 64
                && safe_asset_path(root, path)
                    .and_then(|path| file_hash(&path))
                    .is_ok_and(|actual| actual == expected)
        })
    }

    pub(super) fn encode(
        catalog: &SurfacePresetCatalogAsset,
        sources: &BTreeMap<String, String>,
        arrays: [&[u8]; 3],
    ) -> Result<Vec<u8>, String> {
        let arrays: Vec<_> = array_paths(catalog)
            .into_iter()
            .zip(arrays)
            .map(|(path, bytes)| json!({"path": path, "sha256": bytes_hash(bytes)}))
            .collect();
        serde_json::to_vec(&json!({
            "version": VERSION,
            "layout": layout(catalog),
            "source_sha256": sources,
            "arrays": arrays,
        }))
        .map_err(|error| format!("序列化地表纹理烘焙回执失败：{error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_scene_content::{SCENE_CATALOG_ASSET_PATH, SCENE_SCHEMA_VERSION, SceneCatalogAsset, SurfaceProjection};
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn preset(id: &str) -> SurfacePresetDescriptor {
        SurfacePresetDescriptor {
            id: id.to_owned(),
            aliases: Vec::new(),
            label: id.to_owned(),
            base_color_srgba: [1.0; 4],
            base_color_texture_path: None,
            normal_texture_path: None,
            arm_height_texture_path: None,
            tile_meters: 2.0,
            normal_strength: 1.0,
            normal_y_flip: false,
            height_blend_strength: 0.0,
            perceptual_roughness: 1.0,
            metallic: 0.0,
            crater_response: 1.0, // 测试作者预设保持旧默认。
            projection: SurfaceProjection::WorldXz,
        }
    }

    fn catalog(presets: Vec<SurfacePresetDescriptor>) -> SurfacePresetCatalogAsset {
        SurfacePresetCatalogAsset {
            schema_version: SURFACE_PRESET_SCHEMA_VERSION,
            texture_resolution: [4, 4],
            base_color_array_path: "config/surface/base.ktx2".to_owned(),
            normal_array_path: "config/surface/normal.ktx2".to_owned(),
            arm_height_array_path: "config/surface/arm.ktx2".to_owned(),
            presets,
        }
    }

    struct FixtureRoot(PathBuf);

    impl FixtureRoot {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "feathrise-surface-catalog-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            std::fs::create_dir(&path).expect("地表目录回归必须使用新建的独占临时目录");
            Self(path)
        }

        fn write(&self, relative: &str, bytes: &[u8]) {
            let path = self.0.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }

        fn write_bom_json(&self, relative: &str, value: &serde_json::Value) -> Vec<u8> {
            let mut bytes = b"\xEF\xBB\xBF".to_vec();
            bytes.extend(serde_json::to_vec(value).unwrap());
            self.write(relative, &bytes);
            bytes
        }
    }

    impl Drop for FixtureRoot {
        fn drop(&mut self) {
            // 只清理 create_dir 成功认领的独占临时子目录。
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sample_single_layer_arrays_match_saved_mips_for_all_texture_slots() {
        use bevy::asset::RenderAssetUsages;
        use bevy::image::{CompressedImageFormats, ImageSampler, ImageType};
        use bevy::render::render_resource::{TextureDimension, TextureViewDimension};

        let root = FixtureRoot::new();
        let path = "source.png";
        image::RgbImage::from_pixel(3, 2, image::Rgb([64, 192, 233]))
            .save(root.0.join(path))
            .unwrap();
        let mut draft = preset("soil");
        draft.base_color_texture_path = Some(path.into());
        draft.normal_texture_path = Some(path.into());
        draft.arm_height_texture_path = Some(path.into());
        let paths = crate::preview_sample::sample_texture_paths(&draft);
        let mut catalog = catalog(vec![draft]);
        catalog.texture_resolution = [2, 1]; // 单行和单切片的 KTX2 仍须作为二维数组使用。

        let preview = crate::preview_sample::prepare_sample_textures(
            &root.0,
            &paths,
            catalog.texture_resolution,
        )
        .unwrap();
        let (base, normal, arm) =
            build_texture_arrays(&root.0, &catalog, &mut BTreeMap::new()).unwrap();
        for (index, (preview, saved)) in preview.into_iter().zip([base, normal, arm]).enumerate() {
            let preview = preview.unwrap();
            let saved = Image::from_buffer(
                &saved,
                ImageType::Extension("ktx2"),
                CompressedImageFormats::NONE,
                index == 0,
                ImageSampler::linear(),
                RenderAssetUsages::default(),
            )
            .unwrap();
            assert_eq!(preview.data, saved.data);
            assert_eq!(
                preview.texture_descriptor.format,
                saved.texture_descriptor.format
            );
            assert_eq!(preview.texture_descriptor.mip_level_count, 2);
            assert_eq!(preview.texture_descriptor.dimension, TextureDimension::D2);
            assert_eq!(
                preview.texture_view_descriptor.unwrap().dimension,
                Some(TextureViewDimension::D2Array)
            );
        }
    }

    #[test]
    fn editing_preserves_stable_identity() {
        let mut renamed = preset("other");
        renamed.label = "新名称".to_owned();
        assert!(
            CATALOG.mutate(
                catalog(vec![preset("soil")]),
                &SurfaceCatalogMutation::Upsert {
                    original_id: Some("soil".to_owned()),
                    descriptor: renamed,
                },
            )
            .is_err()
        );
    }

    #[test]
    fn empty_catalog_is_valid_but_last_unreferenced_preset_cannot_be_published() {
        let root = FixtureRoot::new();
        let baseline = catalog(vec![preset("soil")]);
        let before = serde_json::to_vec(&baseline).unwrap();
        root.write(SURFACE_PRESET_CATALOG_ASSET_PATH, &before);
        root.write(SCENE_CATALOG_ASSET_PATH, &serde_json::to_vec(&SceneCatalogAsset::default()).unwrap());
        let mutation = SurfaceCatalogMutation::Delete { id: "soil".into() };

        // 空目录是新工程的有效格式。删除事务还须满足正式派生数组的发布条件。
        assert!(CATALOG.mutate(baseline.clone(), &mutation).unwrap().presets.is_empty());
        let error = write_catalog_transaction(root.0.clone(), baseline, mutation, 1, None)
            .err().expect("真实删除事务不能发布零切片派生数组").detail;
        assert!(error.contains("纹理数组至少需要一个切片"), "{error}");
        assert_eq!(std::fs::read(root.0.join(SURFACE_PRESET_CATALOG_ASSET_PATH)).unwrap(), before);
        assert!(!root.0.join("config/surface_presets").exists());
    }

    #[test]
    fn deletion_protects_legacy_and_private_surface_aliases() {
        for private in [false, true] {
            let root = FixtureRoot::new();
            let mut soil = preset("soil");
            soil.aliases.push("old-soil".into());
            let baseline = catalog(vec![soil, preset("stone")]);
            let before = serde_json::to_vec(&baseline).unwrap();
            root.write(SURFACE_PRESET_CATALOG_ASSET_PATH, &before);

            let folder = "scenes/SURFACE-TEST";
            let manifest_path = format!("{folder}/{}", feathrise_scene_content::SCENE_MANIFEST_FILE_NAME);
            let surface_folder = if private { format!("{folder}/terrains/private") } else { folder.to_owned() };
            let relative = format!("{surface_folder}/{}", feathrise_scene_content::SCENE_SURFACE_FILE_NAME);
            let terrain = json!({"kind":"gltf", "glb_path":format!("{surface_folder}/terrain.glb"),
                "resolution":[3,3], "base_height":0.0, "height_scale":1.0});
            let mut manifest = json!({
                "schema_version":SCENE_SCHEMA_VERSION, "id":"SURFACE-TEST", "display_name":"地表场景",
                "runtime_scene":"data_driven", "world_min":[0.0,0.0], "world_max":[2.0,2.0],
                "default_spawn":[0.0,1.0,0.0],
            });
            if private {
                manifest["terrains"] = json!([{"id":"private", "display_name":"停用地形", "enabled":false,
                    "world_min":[0.0,0.0], "world_max":[2.0,2.0], "terrain":terrain, "surface_path":relative}]);
            } else {
                manifest["terrain"] = terrain;
            }
            let sources = [
                (SCENE_CATALOG_ASSET_PATH, root.write_bom_json(SCENE_CATALOG_ASSET_PATH, &json!({
                    "schema_version":SCENE_SCHEMA_VERSION, "scenes":[{"id":"SURFACE-TEST",
                        "display_name":"地表场景", "folder":folder, "surface_path":(!private).then_some(&relative)}],
                }))),
                (manifest_path.as_str(), root.write_bom_json(&manifest_path, &manifest)),
                (relative.as_str(), root.write_bom_json(&relative, &json!({
                    "schema_version":SCENE_SURFACE_SCHEMA_VERSION, "scene_id":"SURFACE-TEST", "resolution":[2,2],
                    "weight_source_path":format!("{surface_folder}/weight.rgba8"),
                    "weight_texture_path":format!("{surface_folder}/weight.ktx2"),
                    "index_source_path":format!("{surface_folder}/index.rgba32"),
                    "index_texture_path":format!("{surface_folder}/index.ktx2"),
                    "layers":[{"id":"paint", "label":"已刷地表", "preset_id":"old-soil"}],
                }))),
            ];

            // 两项确保失败来自真实历史引用，避免被最后一项的发布约束掩盖。
            let error = write_catalog_transaction(root.0.clone(), baseline,
                SurfaceCatalogMutation::Delete { id: "soil".into() }, 1, None)
                .err().expect("场景地表仍持有历史别名").detail;
            assert!(error.contains("仍被地表场景(SURFACE-TEST)引用"), "{error}");
            assert_eq!(std::fs::read(root.0.join(SURFACE_PRESET_CATALOG_ASSET_PATH)).unwrap(), before);
            for (path, bytes) in sources {
                assert_eq!(std::fs::read(root.0.join(path)).unwrap(), bytes);
            }
        }
    }

    const SOURCE_IMAGE: &str = "source.png";

    fn source_png(color: [u8; 3]) -> Vec<u8> {
        use image::{
            ImageEncoder,
            codecs::png::{CompressionType, FilterType, PngEncoder},
        };

        // 固定编码长度，模拟图像内容变化而文件大小保持一致的同路径替换。
        let mut bytes = Vec::new();
        PngEncoder::new_with_quality(
            &mut bytes,
            CompressionType::Uncompressed,
            FilterType::NoFilter,
        )
        .write_image(&color, 1, 1, image::ExtendedColorType::Rgb8)
        .unwrap();
        bytes
    }

    fn save_tiling(
        root: &FixtureRoot,
        baseline: SurfacePresetCatalogAsset,
        meters: f32,
        expected_derived: usize,
    ) -> SurfacePresetCatalogAsset {
        let mut descriptor = baseline.presets[0].clone();
        descriptor.tile_meters = meters;
        let mutation = SurfaceCatalogMutation::Upsert {
            original_id: Some(descriptor.id.clone()),
            descriptor,
        };
        let result = write_catalog_transaction(root.0.clone(), baseline, mutation, 1, Some(1)).unwrap();
        let saved: SurfacePresetCatalogAsset =
            read_json_file(&root.0.join(SURFACE_PRESET_CATALOG_ASSET_PATH)).unwrap();
        assert_eq!(saved.presets[0].tile_meters, meters);
        // 只列本次实际发布的文件。历史文件仍存在，不代表本次重写过。
        let paths = array_files(root, &saved).into_iter().chain([root.0.join(bake_receipt::PATH)]);
        assert_eq!(result.derived, paths.take(expected_derived).collect::<Vec<_>>());
        saved
    }

    fn bake_fixture(root: &FixtureRoot) -> SurfacePresetCatalogAsset {
        let mut soil = preset("soil");
        soil.base_color_texture_path = Some(SOURCE_IMAGE.into());
        let baseline = catalog(vec![soil]);
        root.write(SOURCE_IMAGE, &source_png([64, 192, 233]));
        root.write(
            SURFACE_PRESET_CATALOG_ASSET_PATH,
            &serde_json::to_vec(&baseline).unwrap(),
        );
        save_tiling(root, baseline, 4.0, 4)
    }

    fn array_files(root: &FixtureRoot, catalog: &SurfacePresetCatalogAsset) -> [PathBuf; 3] {
        bake_receipt::array_paths(catalog).map(|path| root.0.join(path))
    }

    #[test]
    fn rebake_reports_the_blocked_normal_array_and_restores_the_first_array() {
        use feathrise_editor_core::{preset_catalog::CatalogSave, save_report::SaveState};
        use std::fs;

        let root = FixtureRoot::new();
        let baseline = bake_fixture(&root);
        let [base, normal, arm] = array_files(&root, &baseline);
        let catalog = root.0.join(SURFACE_PRESET_CATALOG_ASSET_PATH);
        let receipt = root.0.join(bake_receipt::PATH);
        // 旧基础色与重烘结果刻意不同，证明第一张数组确实恢复。第二张的目录占位不能被覆盖。
        fs::write(&base, b"old base").unwrap();
        fs::remove_file(&normal).unwrap();
        fs::create_dir(&normal).unwrap();
        let untouched = [&catalog, &arm, &receipt].map(|path| fs::read(path).unwrap());
        let mut save = CatalogSave::default();
        save.begin("surface", 4, 9, catalog.clone());
        let request = save.files().unwrap()[0].document.clone();
        let descriptor = baseline.presets[0].clone();
        let mutation = SurfaceCatalogMutation::Upsert {
            original_id: Some(descriptor.id.clone()), descriptor,
        };
        let failure = write_catalog_transaction(root.0.clone(), baseline, mutation, 9, Some(4))
            .err().expect("法线数组的正式路径被目录占用");
        let detail = save.failed(failure);
        let rows = save.files().unwrap();
        assert_eq!(rows.len(), 5);
        let expected = [
            (&catalog, SaveState::Skipped), (&base, SaveState::RolledBack),
            (&normal, SaveState::Failed), (&arm, SaveState::Skipped), (&receipt, SaveState::Skipped),
        ];
        for (row, (path, state)) in rows.iter().zip(expected) {
            assert_eq!(row.document, request);
            assert_eq!((&row.path, row.state), (path, state));
            assert_eq!(row.detail.as_ref(), (state == SaveState::Failed).then_some(&detail));
        }
        assert!(detail.starts_with("替换失败"));
        assert_eq!(fs::read(base).unwrap(), b"old base");
        assert!(normal.is_dir());
        assert_eq!([&catalog, &arm, &receipt].map(|path| fs::read(path).unwrap()), untouched);
    }

    fn modified(path: &Path) -> std::time::SystemTime {
        std::fs::metadata(path).unwrap().modified().unwrap()
    }

    fn mark_old_write(path: &Path) -> std::time::SystemTime {
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(946_684_800);
        set_modified(path, old);
        modified(path) // 回读实际精度，避免依赖文件系统的时间戳粒度。
    }

    fn set_modified(path: &Path, time: std::time::SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }

    #[test]
    fn parameter_edit_reuses_verified_bake_but_clean_save_rebuilds() {
        let root = FixtureRoot::new();
        let baked = bake_fixture(&root);
        let arrays = array_files(&root, &baked);
        let receipt = root.0.join(bake_receipt::PATH);

        // 旧工程已有有效数组，却没有来源回执；第一次编辑保存仍须真实发布派生结果。
        std::fs::remove_file(&receipt).unwrap();
        let legacy_write = mark_old_write(&arrays[0]);
        let migrated = save_tiling(&root, baked, 6.25, 4);
        assert_eq!(array_files(&root, &migrated), arrays);
        assert_ne!(modified(&arrays[0]), legacy_write);

        // 重烘可能生成完全一致的字节，历史修改时间能证明快径没有提交派生文件。
        let baked_files = [&arrays[0], &arrays[1], &arrays[2], &receipt];
        let before = baked_files.map(|path| (mark_old_write(path), std::fs::read(path).unwrap()));
        let updated = save_tiling(&root, migrated, 8.0, 0);
        assert_eq!(array_files(&root, &updated), arrays);
        for (path, (old_write, bytes)) in baked_files.into_iter().zip(before) {
            assert_eq!(modified(path), old_write, "{} 被重写", path.display());
            assert_eq!(std::fs::read(path).unwrap(), bytes);
        }

        let clean_write = mark_old_write(&arrays[0]);
        let rebuilt = save_tiling(&root, updated, 8.0, 4);
        assert_eq!(array_files(&root, &rebuilt), arrays);
        assert_ne!(modified(&arrays[0]), clean_write);
    }

    #[test]
    fn conflicting_receipt_path_allows_full_bake() {
        let root = FixtureRoot::new();
        let baked = bake_fixture(&root);
        let arrays = array_files(&root, &baked);
        let receipt = root.0.join(bake_receipt::PATH);
        std::fs::remove_file(&receipt).unwrap();
        std::fs::create_dir(&receipt).unwrap();
        let old_write = mark_old_write(&arrays[0]);

        let updated = save_tiling(&root, baked, 6.25, 3);
        assert_eq!(array_files(&root, &updated), arrays);
        assert_ne!(modified(&arrays[0]), old_write);
        assert!(receipt.is_dir());
    }

    #[test]
    fn parameter_edit_rebuilds_when_same_path_source_bytes_change() {
        let root = FixtureRoot::new();
        let baked = bake_fixture(&root);
        let [base, ..] = array_files(&root, &baked);
        let source = root.0.join(SOURCE_IMAGE);
        let length = std::fs::metadata(&source).unwrap().len();
        let old_write = modified(&source);
        root.write(SOURCE_IMAGE, &source_png([241, 32, 16]));
        assert_eq!(std::fs::metadata(&source).unwrap().len(), length);
        set_modified(&source, old_write);
        assert_eq!(modified(&source), old_write);

        let updated = save_tiling(&root, baked, 6.25, 4);
        let [new_base, ..] = array_files(&root, &updated);
        assert_ne!(new_base, base);
        assert_ne!(
            std::fs::read(new_base).unwrap(),
            std::fs::read(base).unwrap()
        );
    }

    #[test]
    fn parameter_edit_repairs_corrupt_and_missing_arrays() {
        let root = FixtureRoot::new();
        let baked = bake_fixture(&root);
        let arrays = array_files(&root, &baked);
        let normal = &arrays[1];
        let expected = std::fs::read(normal).unwrap();
        let old_write = modified(normal);
        let mut corrupted = expected.clone();
        *corrupted.last_mut().unwrap() ^= 1;
        std::fs::write(normal, corrupted).unwrap();
        set_modified(normal, old_write);
        assert_eq!(modified(normal), old_write);

        let repaired = save_tiling(&root, baked, 6.25, 4);
        assert_eq!(array_files(&root, &repaired), arrays);
        assert_eq!(std::fs::read(normal).unwrap(), expected);

        let arm_height = &arrays[2];
        let expected = std::fs::read(arm_height).unwrap();
        std::fs::remove_file(arm_height).unwrap();
        let restored = save_tiling(&root, repaired, 8.0, 4);
        assert_eq!(array_files(&root, &restored), arrays);
        assert_eq!(std::fs::read(arm_height).unwrap(), expected);
    }

    #[test]
    fn preview_checks_the_requested_slice_and_its_current_source() {
        let root = FixtureRoot::new();
        let other_source = "stone.png";
        let mut stone = preset("stone");
        stone.base_color_texture_path = Some(other_source.into());
        let mut soil = preset("soil");
        soil.base_color_texture_path = Some(SOURCE_IMAGE.into());
        let baseline = catalog(vec![stone, soil]);
        root.write(other_source, &source_png([72, 72, 72]));
        root.write(SOURCE_IMAGE, &source_png([64, 192, 233]));
        root.write(
            SURFACE_PRESET_CATALOG_ASSET_PATH,
            &serde_json::to_vec(&baseline).unwrap(),
        );
        let baked = save_tiling(&root, baseline, 4.0, 4);
        let arrays = bake_receipt::array_paths(&baked).map(str::to_owned);
        let sources = [Some(SOURCE_IMAGE.into()), None, None];
        let matches = |slice| {
            bake_receipt::preview_slice_matches(
                &root.0,
                baked.texture_resolution,
                slice,
                "soil",
                &sources,
                &arrays,
            )
        };
        assert!(matches(1));
        assert!(!matches(0));

        // 其他预设的源图缺失不影响这个切片；自己的同路径等长替换仍会使回执失配。
        std::fs::remove_file(root.0.join(other_source)).unwrap();
        assert!(matches(1));
        let source = root.0.join(SOURCE_IMAGE);
        let old_length = std::fs::metadata(&source).unwrap().len();
        let written_at = modified(&source);
        root.write(SOURCE_IMAGE, &source_png([241, 32, 16]));
        set_modified(&source, written_at);
        assert_eq!(std::fs::metadata(&source).unwrap().len(), old_length);
        assert_eq!(modified(&source), written_at);
        assert!(!matches(1));
    }
}
