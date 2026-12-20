//! 院落成员与完整摆放记录之间的局部、世界变换换算。
//!
//! 【功能设计】院落预设保存各成员相对共同锚点的变换；落印后仍保存独立摆放记录。
//! 作者调整一个成员时只改该记录，整体复制或旋转再从当前记录反推局部差值，
//! 因而不会用旧模板覆盖该副本的局部修改。

use bevy::prelude::*; // 与正式摆放共同使用世界Y轴和米制三维坐标。
use feathrise_scene_content::{
    CourtyardMemberDescriptor, CourtyardPresetDescriptor, ScenePlacementCourtyardMembership,
    ScenePlacementRecord,
}; // 预设、场景成员与普通摆放共享同一来源格式。

/// 围绕世界Y轴旋转局部位移，正角度把局部+Z转向世界+X。
fn rotate_y(value: Vec3, yaw_degrees: f32) -> Vec3 {
    Quat::from_rotation_y(yaw_degrees.to_radians()) * value // 与ScenePlacementRecord正式Transform一致。
}

/// 由一组现有摆放生成可跨场景复用的院落模板。
pub(super) fn preset_from_placements(
    id: String,                     // 全局目录稳定预设ID。
    label: String,                  // 作者输入的中文名称。
    records: &[(usize, ScenePlacementRecord)], // 选中成员的完整当前作者值。
) -> Result<(CourtyardPresetDescriptor, Vec3, f32), String> {
    if records.is_empty() {
        return Err("请先选择至少一个已摆放资产".to_owned()); // 空模板没有可见用途。
    }
    let shared = records.first().and_then(|(_, record)| record.courtyard.as_ref()); // 现有同组可复用原锚点。
    let same_group = shared.is_some_and(|first| {
        records.iter().all(|(_, record)| {
            record.courtyard.as_ref().is_some_and(|member| {
                member.instance_id == first.instance_id && member.preset_id == first.preset_id
            })
        })
    }); // 仅整组成员同源时沿用旧锚点，混合选择建立新锚点。
    let (origin, yaw_degrees) = if same_group {
        let group = shared.expect("上方已确认同组成员"); // 首项提供完整一致的锚点。
        (Vec3::from_array(group.origin), group.yaw_degrees) // 重新保存当前局部改动，不回退模板。
    } else {
        let (minimum, maximum) = records.iter().fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(minimum, maximum), (_, record)| {
                let position = Vec3::from_array(record.translation); // 只在显式保存边沿遍历受限成员。
                (minimum.min(position), maximum.max(position)) // X/Z中心、最低Y构造直观枢轴。
            },
        );
        (
            Vec3::new(
                (minimum.x + maximum.x) * 0.5,
                minimum.y,
                (minimum.z + maximum.z) * 0.5,
            ),
            0.0, // 新组合以当前世界朝向作为局部零度。
        )
    };
    let members = records
        .iter()
        .enumerate()
        .map(|(index, (_, record))| {
            let local = rotate_y(Vec3::from_array(record.translation) - origin, -yaw_degrees); // 保存完整当前局部改动。
            CourtyardMemberDescriptor {
                collision_layer: record.collision_layer,
                mesh_lod: record.mesh_lod,
                id: format!("member-{}", index + 1), // 目录内身份与当前场景摆放ID分离。
                asset_path: record.asset_path.clone(), // GLB来源可独立于建筑目录加载。
                asset_target: record.asset_target.clone(), // Scene0和静态primitive保留精确目标。
                building_preset_id: record.building_preset_id.clone(), // 建筑规则仍引用规范预设。
                local_translation: local.to_array(), // 世界原点换成院落局部米制偏移。
                local_yaw_degrees: (record.yaw_degrees - yaw_degrees).rem_euclid(360.0), // 成员独立朝向不被整体旋转吃掉。
                scale: record.scale, // 普通装饰保留三轴缩放；建筑仍受单位缩放规则。
                height_mode: record.height_mode, // 普通摆放沿用原高度模式。
                terrain_offset: record.terrain_offset, // 原地形相对偏移在新地块重新采样。
            }
        })
        .collect();
    Ok((
        CourtyardPresetDescriptor { id, label, members },
        origin,
        yaw_degrees,
    )) // 目录及首个实例共享同一次冻结。
}

/// 将模板成员落成独立的场景摆放记录，建筑最终高度由后台五点地基校验再写入。
pub(super) fn instantiate_preset(
    preset: &CourtyardPresetDescriptor, // 已经完整校验的院落目录条目。
    placement_ids: &[String],           // 每个成员一个全新的当前场景稳定ID。
    instance_id: &str,                  // 这一印章副本的共同稳定身份。
    origin: Vec3,                       // 当前地块的世界锚点。
    yaw_degrees: f32,                   // 院落整体朝向。
) -> Result<Vec<ScenePlacementRecord>, String> {
    if preset.members.len() != placement_ids.len() {
        return Err("院落成员与新摆放ID数量不一致".to_owned()); // 不生成半套印章。
    }
    Ok(preset
        .members
        .iter()
        .zip(placement_ids)
        .map(|(member, placement_id)| {
            let translation =
                origin + rotate_y(Vec3::from_array(member.local_translation), yaw_degrees); // 局部米制位置随整体朝向旋转。
            ScenePlacementRecord {
                collision_layer: member.collision_layer, mesh_lod: member.mesh_lod,
                terrain_binding: None,
                editor: Default::default(),
                terrain_patch: None,
                id: placement_id.clone(), // 每处院落都产生独立实例ID。
                asset_path: member.asset_path.clone(), // 不依赖目录索引位置猜来源。
                asset_target: member.asset_target.clone(), // 原GLB目标保持完整。
                building_preset_id: member.building_preset_id.clone(), // 建筑规则只作用于建筑成员。
                courtyard: Some(ScenePlacementCourtyardMembership {
                    instance_id: instance_id.to_owned(), // 全组共享当前副本身份。
                    preset_id: preset.id.clone(),        // 预设更新不会自动覆盖已落印成员。
                    member_id: member.id.clone(),        // 更新和诊断不靠成员数组下标。
                    origin: origin.to_array(),           // 个别成员编辑后仍保留整体枢轴。
                    yaw_degrees,                         // 整组旋转时可反推当前成员局部偏移。
                }),
                translation: translation.to_array(), // 建筑Y稍后由真实地形解析。
                height_mode: member.height_mode,     // 普通装饰保留所选模式。
                terrain_offset: member.terrain_offset, // 跟随型成员在新地形重新采样。
                yaw_degrees: (member.local_yaw_degrees + yaw_degrees).rem_euclid(360.0), // 预设局部角度加整体角度。
                scale: member.scale,        // 与模板可见模型保持一致。
            }
        })
        .collect()) // 只有全部成员完成后才交给后台校验和作者事务。
}

/// 用当前副本的实际成员变换进行整体移动、旋转或复制，保留已发生的单成员修改。
pub(super) fn transform_group(
    source: &[(usize, ScenePlacementRecord)],
    new_origin: Vec3,
    new_yaw_degrees: f32,
    copy: Option<(&str, &[String])>,
) -> Result<Vec<ScenePlacementRecord>, String> {
    // 场景冻结的索引供事务回写，复制的新 ID 按选择顺序对应，缺一项就整组拒绝。
    if copy.is_some_and(|(_, ids)| ids.len() != source.len()) {
        return Err("院落复制的成员数量与新摆放 ID 数量不一致".into());
    }
    source.iter().enumerate().map(|(ordinal, (_, record))| {
        let group = record.courtyard.as_ref()
            .ok_or_else(|| "所选资产不属于院落副本".to_owned())?;
        let local = rotate_y(
            Vec3::from_array(record.translation) - Vec3::from_array(group.origin),
            -group.yaw_degrees,
        );
        let mut changed = record.clone();
        changed.translation = (new_origin + rotate_y(local, new_yaw_degrees)).to_array();
        changed.yaw_degrees =
            (record.yaw_degrees + new_yaw_degrees - group.yaw_degrees).rem_euclid(360.0);
        let membership = changed.courtyard.as_mut().expect("上方已确认院落成员");
        if let Some((instance_id, ids)) = copy {
            changed.id.clone_from(&ids[ordinal]);
            membership.instance_id = instance_id.to_owned();
        }
        membership.origin = new_origin.to_array();
        membership.yaw_degrees = new_yaw_degrees;
        Ok(changed)
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_scene_content::{
        ScenePlacementAssetTarget, ScenePlacementHeightMode,
    }; // 随包样板与普通摆放使用同一正式格式。

    /// 两栋独立资产足以验证模板局部坐标与场景记录分离。
    fn member(id: &str, x: f32, z: f32) -> ScenePlacementRecord {
        ScenePlacementRecord {
            collision_layer: Default::default(), mesh_lod: None,
            terrain_binding: None,
            editor: Default::default(),
            terrain_patch: None,
            id: id.to_owned(),
            asset_path: "gltf/建筑/院落测试民居.glb".to_owned(),
            asset_target: ScenePlacementAssetTarget::default(),
            building_preset_id: None,
            courtyard: None,
            translation: [x, 0.0, z],
            height_mode: ScenePlacementHeightMode::FixedHeight,
            terrain_offset: 0.0,
            yaw_degrees: 0.0,
            scale: [1.0; 3],
        }
    }

    #[test]
    fn stamp_creates_independent_member_ids_and_preserves_local_edit_on_group_copy() {
        let originals = [(8, member("house-a", -3.0, 0.0)), (2, member("house-b", 3.0, 0.0))];
        let (preset, origin, yaw) = preset_from_placements(
            "courtyard-test".to_owned(),
            "测试院落".to_owned(),
            &originals,
        )
        .unwrap();
        assert_eq!(origin, Vec3::ZERO); // 新模板以当前选择的 XZ 中心为共同锚点。
        assert_eq!(yaw, 0.0);
        let ids = vec!["copy-a".to_owned(), "copy-b".to_owned()];
        let mut stamped = instantiate_preset(
            &preset,
            &ids,
            "instance-a",
            Vec3::new(20.0, 0.0, 20.0),
            90.0,
        )
        .unwrap();
        assert_eq!(stamped[0].id, "copy-a");
        assert_eq!(stamped[1].id, "copy-b");
        assert!((stamped[0].translation[2] - 23.0).abs() < 0.001);
        stamped[0].translation[0] += 2.0; // 作者在这一处副本中单独向右移动厢房。
        let source = stamped.into_iter().enumerate().collect::<Vec<_>>();
        let copy_ids = ["second-a".into(), "second-b".into()];
        let target = Vec3::new(50.0, 0.0, 50.0);
        assert!(transform_group(&source, target, 180.0, Some(("instance-b", &copy_ids[..1]))).is_err());
        let copied = transform_group(&source, target, 180.0, Some(("instance-b", &copy_ids))).unwrap();
        assert_eq!(copied[0].id, "second-a");
        assert_eq!(copied[1].id, "second-b");
        assert_eq!(copied[0].courtyard.as_ref().unwrap().instance_id, "instance-b");
        assert_ne!(copied[0].translation, copied[1].translation);
        assert_eq!(
            source[0].1.courtyard.as_ref().unwrap().instance_id,
            "instance-a"
        ); // 原副本不变。
    }

    #[test]
    fn mesh_lod_policy_survives_template_save_reload_stamp_and_group_move_or_copy() {
        let mut original = member("house-a", 0.0, 0.0);
        let policy = feathrise_scene_content::MeshLodPolicy {
            display: feathrise_scene_content::MeshLodMode::Override(feathrise_scene_content::MeshDisplayLodSettings {
                max_error_pixels: 0.5, ..Default::default()
            }),
            collision: feathrise_scene_content::MeshLodMode::Disabled,
        };
        let layer = feathrise_scene_content::CollisionLayerId(5);
        original.collision_layer = layer;
        original.mesh_lod = Some(policy);
        let (preset, _, _) = preset_from_placements("yard-lod".into(), "策略院落".into(), &[(2, original)]).unwrap();
        assert_eq!(preset.members[0].mesh_lod, Some(policy));
        let saved = serde_json::to_string(&preset).unwrap();
        let restored: CourtyardPresetDescriptor = serde_json::from_str(&saved).unwrap();
        let stamped = instantiate_preset(&restored, &["stamp-a".into()], "yard-stamp", Vec3::ZERO, 0.0).unwrap();
        assert_eq!(stamped[0].mesh_lod, Some(policy));
        let source = stamped.into_iter().enumerate().collect::<Vec<_>>();
        let moved = transform_group(&source, Vec3::new(5.0, 1.0, 7.0), 90.0, None).unwrap();
        assert_eq!(moved[0].mesh_lod, Some(policy));
        let moved = moved.into_iter().enumerate().collect::<Vec<_>>();
        let copied = transform_group(&moved, Vec3::new(10.0, 2.0, 8.0), 180.0, Some(("yard-copy", &["copy-a".into()]))).unwrap();
        assert_eq!(copied[0].mesh_lod, Some(policy));
        assert_eq!([preset.members[0].collision_layer, source[0].1.collision_layer, moved[0].1.collision_layer, copied[0].collision_layer], [layer; 4]);
        assert_eq!(source[0].1.id, "stamp-a");
        assert_eq!(copied[0].id, "copy-a");
    }
}
