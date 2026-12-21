//! 多选沿共同世界矩阵变换。所有成员通过姿态、地形与范围校验后，场景才接收完整历史。
use bevy::prelude::*;
use feathrise_editor_scene_model::placement::{
    pose::{
        placement_rotation, same_source_matrix, set_placement_rotation, source_to_world,
        world_to_source,
    },
    transform::{GroupSource, GroupTransform},
};
use feathrise_scene_content::{SceneId, ScenePlacementRecord};

pub(super) fn prepare_group_transform(
    sources: Vec<GroupSource>,
    transform: Transform,
    factor: Vec3,
    map: &SceneId,
    ground: &dyn Fn(&mut ScenePlacementRecord) -> Result<(), String>,
) -> Result<GroupTransform, String> {
    let mut changed = Vec::new();
    let mut apply = Vec::new();
    let rotated = transform.rotation != Quat::IDENTITY;
    let uniform = factor.x == factor.y && factor.y == factor.z;
    let change = transform.to_matrix();
    for GroupSource {
        index,
        before,
        frame,
        bounds,
    } in sources
    {
        let mut after = before.clone();
        if before.terrain_patch.is_some() {
            let world = source_to_world(
                feathrise_scene_content::TerrainObjectTransform {
                    translation: before.translation,
                    yaw_degrees: before.yaw_degrees,
                    scale: before.scale,
                    ..default()
                },
                frame,
            )?;
            let pose = world_to_source(change * world, frame)?;
            after.translation = pose.translation;
            // 源局部朝向通过真实世界父框架校验，保留未编辑的原始标量。
            if rotated {
                after.yaw_degrees = pose.yaw_degrees;
            }
            after.scale = if !rotated && uniform {
                (Vec3::from_array(before.scale) * factor).to_array()
            } else {
                pose.scale
            };
        } else {
            after.translation = change
                .transform_point3(Vec3::from_array(before.translation))
                .to_array();
            if rotated {
                set_placement_rotation(
                    &mut after,
                    transform.rotation * placement_rotation(&before),
                )?;
            }
            if uniform {
                after.scale = (Vec3::from_array(before.scale) * factor).to_array();
            } else {
                let expected = change * before.validated_transform(map, bounds)?.to_matrix();
                let (scale, _, translation) = expected.to_scale_rotation_translation();
                let candidate = Mat4::from_scale_rotation_translation(
                    scale,
                    placement_rotation(&after),
                    translation,
                );
                if !same_source_matrix(candidate, expected) {
                    return Err(
                        "沿世界轴缩放会剪切部分已旋转的成员，请使用等比缩放或单独编辑这些成员"
                            .into(),
                    );
                }
                after.scale = scale.to_array();
            }
        }
        if after.terrain_patch.is_none() {
            ground(&mut after)?;
        }
        after.validated_transform(map, bounds)?;
        if after != before {
            apply.push((index, after.clone()));
            changed.push((index, before, after));
        }
    }
    Ok(GroupTransform { apply, changed })
}
