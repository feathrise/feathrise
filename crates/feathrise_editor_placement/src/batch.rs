//! 剪贴板、独立身份、批删与跨场景粘贴。场景只在原有单个后台任务中调用这些运算。
use bevy::prelude::*;
use feathrise_editor_scene_model::placement::{batch::*, pose as terrain_patch_pose};
use feathrise_editor_scene_model::selection::multi::SelectedMember;
use feathrise_scene_content::{MAX_COURTYARD_MEMBERS_PER_PRESET, ScenePlacementRecord};
use std::{collections::BTreeMap, sync::Arc};

const MAX_CLIPBOARD_BYTES: usize = 16 * 1024 * 1024;

pub const BATCH: BatchOperations = BatchOperations {
    copy,
    remove: prepare_removal,
    ghosts: ghost_records,
    paste,
    members,
};

/// 混合组选中专用雕刻层时必须整批拒绝，避免绕过拓扑回收责任。
fn validate_capture(records: &[(usize, ScenePlacementRecord)]) -> Result<(), String> {
    if records
        .iter()
        .any(|(_, record)| terrain_patch_pose::is_automatic_volume(record))
    {
        return Err("自动三维雕刻层不能普通复制或删除，请使用其专用作者入口".into());
    }
    Ok(())
}

/// 降序交换删除，撤销按反向顺序还原原始槽位。容量计费只在准备时执行一次。
pub fn prepare_removal(
    mut removed: Vec<(usize, ScenePlacementRecord)>,
    original_len: usize,
) -> Result<RemovedBatch, String> {
    validate_capture(&removed)?;
    if removed.is_empty() || removed.len() > MAX_COURTYARD_MEMBERS_PER_PRESET {
        return Err("批量删除数量无效".into());
    }
    removed.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    if removed.iter().any(|(index, _)| *index >= original_len)
        || removed.windows(2).any(|pair| pair[0].0 == pair[1].0)
    {
        return Err("批量删除下标无效或重复".into());
    }
    let mut ids = std::collections::HashSet::with_capacity(removed.len());
    if removed
        .iter()
        .any(|(_, record)| record.id.is_empty() || !ids.insert(record.id.as_str()))
    {
        return Err("批量删除实例身份无效或重复".into());
    }
    let heap_bytes = removed.capacity() * std::mem::size_of::<(usize, ScenePlacementRecord)>()
        + removed
            .iter()
            .map(|(_, record)| placement_record_heap_bytes(record))
            .sum::<usize>();
    Ok(RemovedBatch {
        records: removed,
        original_len,
        heap_bytes,
    })
}

fn copy(capture: ClipboardCapture) -> Result<Arc<ClipboardData>, String> {
    validate_capture(&capture.records)?;
    let mut bytes = capture
        .records
        .iter()
        .map(|(_, record)| {
            placement_record_heap_bytes(record) + std::mem::size_of::<ScenePlacementRecord>()
        })
        .sum::<usize>();
    if capture
        .records
        .iter()
        .any(|(_, record)| record.terrain_patch.is_some())
    {
        bytes += capture.records.len()
            * std::mem::size_of::<Option<feathrise_scene_content::TerrainObjectTransform>>();
    } // 完整源框架也计入剪贴板上限，不能仅给作者字段计费。
    if bytes > MAX_CLIPBOARD_BYTES {
        return Err("选中对象的完整配置超过16 MiB，请分批复制".into());
    }
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    let mut records = Vec::with_capacity(capture.records.len());
    let mut patch_frames = Vec::with_capacity(capture.records.len());
    let mut builtin_only = true;
    let mut lowest_bottom = f32::INFINITY;
    for (_, record) in capture.records {
        let source = if let Some(patch) = record.terrain_patch.as_ref() {
            let id = patch
                .terrain_id
                .clone()
                .unwrap_or_else(feathrise_scene_content::TerrainId::legacy);
            Some(
                capture
                    .source_objects
                    .iter()
                    .find(|object| {
                        object.id == id
                            && object.enabled
                            && object.terrain.kind
                                == feathrise_scene_content::SceneTerrainKind::SparseClipmap
                    })
                    .ok_or("三维地形所属的Clipmap不存在或未启用，复制未开始")?,
            )
        } else {
            None
        };
        let bounds = source.map_or(capture.bounds, |object| {
            Rect::from_corners(object.world_min.into(), object.world_max.into())
        });
        record.validated_transform(&capture.scene_id, bounds)?;
        if !record.asset_target.is_builtin() {
            feathrise_editor_assets::files::safe_asset_path(
                &feathrise_editor_core::workspace_asset_root(),
                &record.asset_path,
            )?;
        } // 内置几何没有磁盘资产；尺寸和材质仍由正式记录校验，复制不请求空路径。
        let frame = source.map(|object| object.transform);
        let position = if let Some(frame) = frame {
            terrain_patch_pose::source_to_world(record_pose(&record), frame)?
                .transform_point3(Vec3::ZERO)
        } else {
            Vec3::from_array(record.translation)
        };
        if let Some(geometry) = record.asset_target.editable_geometry() {
            let local_bottom = geometry
                .vertices()
                .iter()
                .map(|point| point[1])
                .min()
                .unwrap() as f32
                * 0.0005;
            lowest_bottom = lowest_bottom.min(position.y + local_bottom * record.scale[1]);
        } else {
            builtin_only = false;
        }
        min = min.min(position);
        max = max.max(position);
        records.push(record);
        patch_frames.push(frame);
    }
    // 纯立方体使用实际最低底面，兼容独立尺寸与Y缩放；共同位移只算一次，组内高差保持不变。
    // 其他资产没有可证明的参数化边界，继续以最低作者原点作为整组锚点。
    let origin = Vec3::new(
        (min.x + max.x) * 0.5,
        if builtin_only { lowest_bottom } else { min.y },
        (min.z + max.z) * 0.5,
    );
    if patch_frames.iter().all(Option::is_none) {
        patch_frames = Vec::new();
    }
    Ok(Arc::new(ClipboardData {
        records,
        patch_frames: Arc::new(patch_frames),
        origin,
        source_scene: capture.scene_id,
    }))
}

pub fn ghost_records(
    source: &ClipboardData,
    prefix: &str,
) -> Result<Arc<Vec<ScenePlacementRecord>>, String> {
    let mut groups = BTreeMap::<String, String>::new();
    let mut records = source.records.clone();
    for (ordinal, record) in records.iter_mut().enumerate() {
        record.id = format!("{prefix}-{ordinal}");
        let metadata = Arc::make_mut(&mut record.editor);
        metadata.hidden = false;
        metadata.locked = false; // 副本保留名称和分组，独立解除源对象的编辑器保护。
        if let Some(group) = record.courtyard.as_mut() {
            let count = groups.len();
            let next = groups
                .entry(group.instance_id.clone())
                .or_insert_with(|| format!("{prefix}-g{count}"));
            group.instance_id = next.clone(); // 每次粘贴的院落副本也独立，不能继续指向源场景的组合。
        }
    }
    Ok(Arc::new(records))
}

fn paste(work: PasteInput, records: &mut Vec<ScenePlacementRecord>) -> Result<Rect, String> {
    if work.source.is_empty() || work.source.len() != work.presets.len() {
        return Err("粘贴成员与预设快照不完整".into());
    }
    if work.work_plane
        && (work.has_buildings
            || work
                .source
                .iter()
                .any(|record| !record.asset_target.is_builtin()))
    {
        return Err("空场景工作平面仅用于内置网格组".into());
    }
    let validation_bounds = patch_bounds(&work)?;
    if records.is_empty() {
        *records = work.source.to_vec(); // 完整数组只在worker复制，主线程只传Arc。
        for (ordinal, (record, preset)) in records.iter_mut().zip(work.presets.iter()).enumerate() {
            if record.terrain_patch.is_some() {
                let context = work.patch.expect("patch_bounds已证明完整地形上下文");
                let frame = context.frames[ordinal].expect("patch_bounds已证明源父变换存在");
                let pose = terrain_patch_pose::source_to_world(record_pose(record), frame)
                    .and_then(|world| {
                        terrain_patch_pose::world_to_source(
                            Mat4::from_translation(work.delta) * world,
                            context.target.object.transform,
                        )
                    });
                let pose = match pose {
                    Ok(pose) => pose,
                    Err(error) => return Err(format!("三维地形{}无法粘贴：{error}", record.id)),
                };
                record.translation = pose.translation;
                record.yaw_degrees = pose.yaw_degrees;
                record.scale = pose.scale;
                record.terrain_patch.as_mut().unwrap().terrain_id =
                    (!context.target.legacy).then(|| context.target.object.id.clone());
                record.terrain_offset = 0.0;
            } else {
                record.translation = (Vec3::from_array(record.translation) + work.delta).to_array();
            }
            record.terrain_binding = None; // 副本进入目标场景；源TerrainId与源局部TRS绝不能沿用。
            if work.work_plane {
                record.height_mode = feathrise_scene_content::ScenePlacementHeightMode::FixedHeight;
                record.terrain_offset = 0.0; // 空图没有承托地形；实际中心Y已由底面锚点共同位移，不能再加半高或旧离地偏移。
            }
            if let Some(group) = record.courtyard.as_mut() {
                group.origin = (Vec3::from_array(group.origin) + work.delta).to_array();
            }
            if let Some(preset) = preset {
                record.building_preset_id = Some(preset.id.clone());
            }
        }
    }
    Ok(validation_bounds)
}

fn record_pose(record: &ScenePlacementRecord) -> feathrise_scene_content::TerrainObjectTransform {
    feathrise_scene_content::TerrainObjectTransform {
        translation: record.translation,
        yaw_degrees: record.yaw_degrees,
        scale: record.scale,
        ..Default::default()
    }
}

/// 确认射线所属对象、完整源父变换和全图容量后才可开始构造任何副本。
fn patch_bounds(work: &PasteInput) -> Result<Rect, String> {
    let added = work
        .source
        .iter()
        .fold(PatchBudget::default(), |mut budget, record| {
            if let Some(patch) = &record.terrain_patch {
                budget.roots += 1;
                budget.holes += usize::from(patch.cutout.is_some()) + patch.cutouts.len();
            }
            budget
        });
    if added.roots == 0 {
        return Ok(work.bounds);
    }
    let context = work
        .patch
        .ok_or("三维地形需要命中启用的Clipmap，粘贴未应用")?;
    let target = &context.target.object;
    if !target.enabled
        || target.terrain.kind != feathrise_scene_content::SceneTerrainKind::SparseClipmap
        || (context.target.legacy && target.id != feathrise_scene_content::TerrainId::legacy())
    {
        return Err("三维地形只能粘贴到启用的Clipmap".into());
    }
    if context.frames.len() != work.source.len()
        || work.source.iter().enumerate().any(|(index, record)| {
            record.terrain_patch.is_some() && context.frames[index].is_none()
        })
    {
        return Err("三维地形的源姿态快照不完整".into());
    }
    if work
        .source
        .iter()
        .any(terrain_patch_pose::is_automatic_volume)
    {
        return Err("自动三维雕刻层不能普通复制，请使用其专用作者入口".into());
    }
    if context.existing.roots.saturating_add(added.roots)
        > feathrise_scene_content::MAX_TERRAIN_CUTOUTS
    {
        return Err("目标场景的三维地形实例超过32项预算，整批未应用".into());
    }
    if context.existing.holes.saturating_add(added.holes)
        > feathrise_scene_content::MAX_TERRAIN_CUTOUTS
    {
        return Err("目标场景的三维地形洞口超过32项预算，整批未应用".into());
    }
    Ok(Rect::from_corners(
        target.world_min.into(),
        target.world_max.into(),
    ))
}

/// 地基与绑定校验完成后才生成最终选集。地形补丁保存源局部姿态，手柄始终使用世界锚点。
fn members(
    records: &[ScenePlacementRecord],
    base_len: usize,
    scene: &feathrise_scene_content::SceneId,
    bounds: Rect,
    patch: Option<&PatchPasteContext>,
) -> Result<Vec<SelectedMember>, String> {
    let mut ids = std::collections::BTreeSet::new();
    let mut members = Vec::new();
    for (offset, record) in records.iter().enumerate() {
        if !ids.insert(record.id.as_str()) {
            return Err("粘贴对象身份重复".into());
        }
        record.validated_transform(scene, bounds)?;
        if record.building_preset_id.is_some() {
            continue;
        }
        let mut position = Vec3::from_array(record.translation);
        if record.terrain_patch.is_some() {
            let target = patch.ok_or("三维地形缺少目标承托面")?;
            position = target
                .target
                .object
                .transform
                .as_transform()
                .to_matrix()
                .transform_point3(position);
        }
        members.push(SelectedMember {
            id: record.id.clone(),
            index: base_len + offset,
            position,
        });
    }
    Ok(members)
}
