//! 作者候选的网格、洞口和碰撞同时排队，候选保持隐藏直到 SDK 正式发布。
use bevy::prelude::*;
use feathrise_editor_scene_queries::volume_sculpt::{PreparedVolume, VolumeSnapshot};
use feathrise_scene::{
    DeferredTerrainPreviewCollider, ScenePlacementInstance, TerrainVolumePreviewTarget,
    terrain_placement_collision,
};
use feathrise_scene_content::{SceneId, SceneInstancePath, TerrainId};

/// 展示窗口可以只覆盖局部，历史和保存仍持有完整版本。
pub(super) struct StagedPreview {
    pub target: TerrainVolumePreviewTarget,
    pub snapshot: VolumeSnapshot,
    pub bytes: std::sync::Arc<Vec<u8>>,
}

pub(super) fn spawn(
    commands: &mut Commands,
    materials: &mut Assets<StandardMaterial>,
    material: &mut Option<Handle<StandardMaterial>>,
    scene_id: SceneId,
    bounds: Rect,
    parent: Option<Entity>,
    prepared: Box<PreparedVolume>,
) -> Result<StagedPreview, (String, Box<PreparedVolume>)> {
    // 完整版本用于摆放历史，局部驻留声明用于当前可见洞口，两者必须都可应用。
    let hole = prepared
        .snapshot
        .record
        .terrain_cutout(bounds)
        .and_then(|full| full.ok_or_else(|| "三维雕刻缺少作者覆盖".to_owned()))
        .and_then(|_| prepared.render_record.terrain_cutout(bounds))
        .and_then(|local| local.ok_or_else(|| "三维雕刻缺少可见覆盖".to_owned()));
    let hole = match hole {
        Ok(hole) => hole,
        Err(error) => return Err((error, prepared)),
    };
    let Some(collision) = terrain_placement_collision(&prepared.render_record) else {
        return Err(("三维雕刻缺少碰撞声明".into(), prepared));
    };
    let render_record = prepared.render_record;
    let terrain_id = render_record
        .terrain_patch
        .as_ref()
        .and_then(|patch| patch.terrain_id.clone());
    let bind_parent = terrain_id.is_some();
    let terrain = SceneInstancePath::root(scene_id.clone())
        .terrain(terrain_id.unwrap_or_else(TerrainId::legacy));
    let snapshot = prepared.snapshot;
    let material = material
        .get_or_insert_with(|| {
            materials.add(StandardMaterial {
                base_color: Color::WHITE,
                perceptual_roughness: 1.0,
                ..default()
            })
        })
        .clone();
    let root = commands
        .spawn((
            DespawnOnExit(feathrise_scene_core::state::ScenePhase::Active), // 尚未取得场景联合候选信用的根也随离场完整回收。
            ScenePlacementInstance::new(&scene_id, &render_record),
            Transform::from_translation(Vec3::from_array(snapshot.record.translation)),
            Visibility::Hidden,
            prepared.fields,
            DeferredTerrainPreviewCollider,
            feathrise_scene::TerrainVolumeAuthorPreviewRoot(terrain),
            feathrise_scene::TerrainMeshUpload::new(prepared.meshes, material),
            collision,
        ))
        .id();
    if let Some(window) = prepared.resident_window {
        commands.entity(root).insert(window);
    }
    if bind_parent && let Some(parent) = parent {
        commands.entity(root).insert(ChildOf(parent)); // 候选、碰撞和洞口使用同一地形源坐标，随对象整体移动。
    }
    Ok(StagedPreview {
        snapshot,
        bytes: prepared.bytes,
        target: TerrainVolumePreviewTarget {
            scene_id,
            entity: root,
            record: render_record,
            world_cutout: hole,
            removal: false,
        },
    })
}
