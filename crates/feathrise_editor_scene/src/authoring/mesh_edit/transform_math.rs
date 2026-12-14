//! 点边面选择集的移动、旋转、缩放手柄与世界变换逆算；显示与拾取共用选点坐标。

use super::{selection::MeshSelection, types::MoveConstraint};
use super::author_affine::AuthorAffine;
use crate::viewport::placement_move::MoveCamera;
use bevy::{
    math::{DQuat, DVec3},
    prelude::*,
};
use feathrise_scene_content::ScenePlacementRecord;

use feathrise_editor_animation_model::gizmo;
#[cfg(test)]
use feathrise_editor_animation_model::gizmo::{RotationRing, MoveArrow, ScaleHandle};

#[cfg(test)]
pub(super) fn scale_handles(camera: MoveCamera, origin: Vec3) -> [Option<ScaleHandle>; 3] {
    gizmo::scale_handles(*camera, origin)
}

#[cfg(test)]
pub(super) fn scale_factor(
    camera: MoveCamera,
    start: Vec2,
    current: Vec2,
    origin: Vec3,
    constraint: MoveConstraint,
    snapping: feathrise_editor_core::EditorSnapSettings,
    control: bool,
) -> Result<f32, String> {
    gizmo::scale_factor(*camera, start, current, origin, constraint, snapping, control)
}

#[cfg(test)]
pub(crate) fn move_arrows(camera: MoveCamera, origin: Vec3) -> [Option<MoveArrow>; 3] {
    gizmo::move_arrows(*camera, origin)
}

#[cfg(test)]
pub(crate) fn rotation_rings(camera: MoveCamera, origin: Vec3) -> [Option<RotationRing>; 4] {
    gizmo::rotation_rings(*camera, origin)
}

#[cfg(test)]
fn pick_transform_handle(
    tool: super::types::MeshEditTool,
    camera: MoveCamera,
    origin: Vec3,
    cursor: Vec2,
) -> Option<MoveConstraint> {
    gizmo::pick_transform_handle(tool, *camera, origin, cursor)
}

pub(crate) fn rotation_delta(
    camera: MoveCamera,
    start: Vec2,
    current: Vec2,
    origin: Vec3,
    constraint: MoveConstraint,
) -> Result<(Vec3, f32), String> {
    gizmo::rotation_delta(*camera, start, current, origin, constraint)
}

/// 选择点先在世界空间围绕共同枢轴转动，再逆实例yaw与非均匀scale写回本地共享点。
#[cfg(test)]
pub(super) fn rotated_record(
    before: &ScenePlacementRecord,
    selected: &MeshSelection,
    pivot: Vec3,
    axis: Vec3,
    radians: f32,
) -> Result<ScenePlacementRecord, String> {
    rotated_record_in(before, selected, pivot, axis, radians, None, &[])
}

pub(super) fn rotated_record_in(
    before: &ScenePlacementRecord, selected: &MeshSelection, pivot: Vec3, axis: Vec3,
    radians: f32, world: Option<Mat4>, weights: &[f32],
) -> Result<ScenePlacementRecord, String> {
    if !pivot.is_finite() || !axis.is_finite() || !radians.is_finite() {
        return Err("旋转参数不是有限数值".into());
    }
    let axis = axis.try_normalize().ok_or("旋转轴无效")?;
    if selected.is_empty() || radians.abs() <= 1e-7 {
        return Ok(before.clone());
    }
    let rotation = DQuat::from_axis_angle(axis.as_dvec3(), f64::from(radians));
    edit_transformed_vertices(before, selected, pivot, world, weights, |delta, weight| {
        if weight == 1.0 { rotation * delta }
        else { DQuat::from_axis_angle(axis.as_dvec3(), f64::from(radians) * weight) * delta }
    })
}

/// 世界坐标围绕选区中心缩放，再逆实例非均匀变换；只改变共享点。
#[cfg(test)]
pub(super) fn scaled_record(
    before: &ScenePlacementRecord,
    selected: &MeshSelection,
    pivot: Vec3,
    axes: Vec3,
    factor: f32,
) -> Result<ScenePlacementRecord, String> {
    scaled_record_in(before, selected, pivot, axes, factor, None, &[])
}

pub(super) fn scaled_record_in(
    before: &ScenePlacementRecord, selected: &MeshSelection, pivot: Vec3, axes: Vec3,
    factor: f32, world: Option<Mat4>, weights: &[f32],
) -> Result<ScenePlacementRecord, String> {
    if !factor.is_finite() || factor <= 0.0 || !pivot.is_finite() {
        return Err("缩放倍率必须是有限正数".into());
    }
    if selected.is_empty() || (factor - 1.0).abs() < 1e-7 {
        return Ok(before.clone());
    }
    let change = axes.as_dvec3() * f64::from(factor - 1.0);
    edit_transformed_vertices(before, selected, pivot, world, weights,
        |delta, weight| delta * (DVec3::ONE + change * weight))
}

fn edit_transformed_vertices(
    before: &ScenePlacementRecord,
    selected: &MeshSelection,
    pivot: Vec3,
    world: Option<Mat4>,
    weights: &[f32],
    transform: impl Fn(DVec3, f64) -> DVec3,
) -> Result<ScenePlacementRecord, String> {
    let geometry = before.asset_target.editable_geometry().ok_or("当前对象不支持元素变换")?;
    let space = AuthorAffine::new(before, world)?;
    let original = geometry.vertices();
    if selected.len() == 1 && let Some(index) = selected.iter().next() {
        // 单点绕屏幕上显示的自身枢轴是空操作，低倍率实例不能将 f32 舍入放大到本地顶点。
        let local = *original.get(index).ok_or("顶点选择已经超出当前拓扑")?;
        let displayed = world.map_or_else(|| super::geometry::world_vertex(before, local), |world| {
            world.transform_point3(Vec3::from_array(local.map(|value| value as f32 * 0.0005)))
        });
        if displayed.distance_squared(pivot) <= 1e-12 {
            return Ok(before.clone());
        }
    }
    let pivot = pivot.as_dvec3();
    let mut vertices = original.to_vec();
    for index in selected.iter() {
        let point = vertices.get_mut(index).ok_or("顶点选择已经超出当前拓扑")?;
        let position = space.point(DVec3::from_array(point.map(f64::from)));
        let transformed = pivot + transform(position - pivot, f64::from(super::proportional::factor(weights, index)));
        let local = space.local_point(transformed);
        for axis in 0..3 {
            let value = local[axis].round();
            if !value.is_finite() || value < i32::MIN as f64 || value > i32::MAX as f64 {
                return Err("变换后的顶点超过可保存范围".into());
            }
            point[axis] = value as i32;
        }
    }
    if vertices == original {
        return Ok(before.clone());
    }
    let mut after = before.clone();
    after.asset_target = before.asset_target.with_editable_geometry(geometry.with_vertices(vertices)?)?;
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authoring::mesh_edit::types::MeshEditTool;
    use crate::{
        authoring::mesh_edit::geometry::{selection_center, world_vertices},
        resources::{SceneEditorState, SceneEditorViewportState},
    };
    use feathrise_scene_content::ScenePlacementAssetTarget;

    fn record() -> ScenePlacementRecord {
        serde_json::from_value(serde_json::json!({
            "id":"element-rotate", "asset_path":"", "asset_target":ScenePlacementAssetTarget::DEFAULT_CUBOID,
            "translation":[3,2,-4], "yaw_degrees":37, "scale":[1.2,2.1,0.7]
        })).unwrap()
    }

    fn camera() -> MoveCamera {
        MoveCamera::new(
            &SceneEditorState {
                orthographic: true,
                ..default()
            },
            &SceneEditorViewportState {
                _image: default(),
                camera: Entity::PLACEHOLDER,
                center: Vec3::ZERO,
                scene_center: Vec3::ZERO,
                scene_half_extents: Vec3::splat(4.0),
                extent: 8.0,
                yaw: 0.0,
                pitch: 0.0,
                framed_scene_id: None,
                render_size: UVec2::new(800, 600),
            },
            1.0,
        )
        .unwrap()
    }

    #[test]
    fn world_rotation_and_scale_round_trip_through_mirror_and_shear() {
        let before = record();
        let world = Mat4::from_scale_rotation_translation(
            Vec3::new(-2.0, 3.0, 0.8), Quat::from_rotation_y(0.43), Vec3::new(8.0, -5.0, 2.0),
        ) * Mat4::from_scale_rotation_translation(
            Vec3::new(1.0, 0.6, 1.7), Quat::from_rotation_z(0.71), Vec3::new(0.5, 1.0, -0.8),
        );
        let mesh = super::super::mesh_geometry::world_mesh_in(&before, Some(world)).unwrap();
        let selected = MeshSelection::all(mesh.vertices.len());
        let pivot = selection_center(&mesh.vertices, &selected).unwrap();
        let rotation = Quat::from_rotation_y(0.12);
        let rotated = rotated_record_in(&before, &selected, pivot, Vec3::Y, 0.12, Some(world), &[]).unwrap();
        let rotated_mesh = super::super::mesh_geometry::world_mesh_in(&rotated, Some(world)).unwrap();
        let scaled = scaled_record_in(&before, &selected, pivot, Vec3::X, 1.05, Some(world), &[]).unwrap();
        let scaled_mesh = super::super::mesh_geometry::world_mesh_in(&scaled, Some(world)).unwrap();
        for ((&original, &actual_rotation), &actual_scale) in mesh.vertices.iter()
            .zip(&rotated_mesh.vertices).zip(&scaled_mesh.vertices) {
            let expected_rotation = pivot + rotation * (original - pivot);
            let expected_scale = pivot + (original - pivot) * Vec3::new(1.05, 1.0, 1.0);
            // 作者配方使用半毫米整数；世界误差按该实例的最大缩放容许舍入。
            assert!(actual_rotation.distance(expected_rotation) < 0.003);
            assert!(actual_scale.distance(expected_scale) < 0.003);
        }
        assert_eq!(rotated.translation, before.translation);
        assert_eq!(scaled.scale, before.scale);
    }

    #[test]
    fn group_rotation_preserves_unselected_shared_points_and_inverse_root_transform() {
        let before = record();
        let mask = MeshSelection::from(0b1100_1100u128); // 同一上表面的四个共享点，而非各面复制的显示顶点。
        let points = world_vertices(&before).unwrap();
        let pivot = selection_center(&points, &mask).unwrap();
        let angle = 0.12;
        let after = rotated_record(&before, &mask, pivot, Vec3::Y, angle).unwrap();
        let result = world_vertices(&after).unwrap();
        let old_local = before.asset_target.editable_vertices_half_mm().unwrap();
        let new_local = after.asset_target.editable_vertices_half_mm().unwrap();
        for index in 0..8 {
            if !mask.contains(index) {
                assert_eq!(old_local[index], new_local[index]);
            } else {
                let expected = pivot + Quat::from_rotation_y(angle) * (points[index] - pivot);
                assert!(
                    result[index].distance(expected) < 0.0015,
                    "非均匀缩放的逆算必须保持世界旋转"
                );
            }
        }
        assert_eq!(after.translation, before.translation);
        assert_eq!(after.yaw_degrees, before.yaw_degrees);
        assert_eq!(after.scale, before.scale);
        assert_eq!(after.editor, before.editor);
        assert_eq!(after.id, before.id);
        let mut restored_source = after.clone();
        restored_source.asset_target = before.asset_target.clone();
        assert_eq!(
            restored_source, before,
            "点组旋转只能替换几何来源，不能改写实例姿态或其他作者元数据"
        );
        assert!(after.asset_target.validate().is_ok());
    }

    #[test]
    fn world_axis_scale_preserves_root_and_unselected_points_under_nonuniform_instance() {
        let before = record();
        let points = world_vertices(&before).unwrap();
        let mask = MeshSelection::from(0b1100_1100u128);
        let pivot = selection_center(&points, &mask).unwrap();
        let after = scaled_record(&before, &mask, pivot, Vec3::X, 1.15).unwrap();
        let result = world_vertices(&after).unwrap();
        let old = before.asset_target.editable_geometry().unwrap();
        let new = after.asset_target.editable_geometry().unwrap();
        for index in 0..points.len() {
            if !mask.contains(index) {
                assert_eq!(old.vertices()[index], new.vertices()[index]);
            } else {
                let expected = pivot + (points[index] - pivot) * Vec3::new(1.15, 1.0, 1.0);
                assert!(result[index].distance(expected) < 0.0015);
            }
        }
        // 世界单轴缩放必须逆算到共享点，实例的姿态与作者元数据仍是原记录。
        let mut restored = after.clone();
        restored.asset_target = before.asset_target.clone();
        assert_eq!(restored, before);
        after.asset_target.validate().unwrap();
    }

    #[test]
    fn scale_noop_preserves_recipe_and_rejects_zero_negative_or_nonfinite_factors() {
        let before = record();
        let point = world_vertices(&before).unwrap()[7];
        assert_eq!(
            scaled_record(&before, &MeshSelection::single(7), point, Vec3::ONE, 2.0).unwrap(),
            before
        );
        assert_eq!(
            scaled_record(&before, &MeshSelection::all(8), point, Vec3::X, 1.0).unwrap(),
            before
        );
        for factor in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert!(scaled_record(&before, &MeshSelection::all(8), point, Vec3::ONE, factor).is_err());
        }
    }

    #[test]
    fn single_point_scale_uses_the_displayed_pivot_at_large_origin_and_small_instance_scale() {
        let mut before = record();
        before.translation = [100.0, 2.0, -4.0];
        before.yaw_degrees = 0.0;
        before.scale = [0.01, 2.1, 0.7];
        before.asset_target = ScenePlacementAssetTarget::Cuboid {
            size_mm: [9_832, 2_000, 2_000], color_srgb: [30, 90, 180],
            roughness_milli: 250, collision: false,
        };
        before.validated_transform(
            &feathrise_scene_content::SceneId::parse("MAP-single-point-scale").unwrap(),
            Rect::from_corners(Vec2::splat(-10.0), Vec2::splat(10.0)),
        ).unwrap();
        let points = world_vertices(&before).unwrap();
        for index in 0..points.len() {
            let mask = MeshSelection::single(index);
            // 真实会话从显示/拾取共用的f32世界点求枢轴；不能用另一条f64路径把同一点误判成偏心缩放。
            let pivot = selection_center(&points, &mask).unwrap();
            for constraint in [MoveConstraint::View, MoveConstraint::X, MoveConstraint::Y, MoveConstraint::Z] {
                for factor in [0.5, 2.0] {
                    assert_eq!(
                        scaled_record(&before, &mask, pivot, constraint.axis().unwrap_or(Vec3::ONE), factor).unwrap(),
                        before,
                        "单点{index}绕自身中心按{constraint:?}缩放{factor}倍必须保留完整参数配方",
                    );
                }
            }
        }
    }

    #[test]
    fn single_point_scale_noop_still_rejects_invalid_instance_transform() {
        let before = record();
        let pivot = world_vertices(&before).unwrap()[7];
        for value in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            let mut invalid = before.clone();
            invalid.scale[0] = value;
            assert!(scaled_record(&invalid, &MeshSelection::single(7), pivot, Vec3::ONE, 2.0).is_err());
        }
        let mut invalid = before.clone();
        invalid.yaw_degrees = f32::NAN;
        assert!(scaled_record(&invalid, &MeshSelection::single(7), pivot, Vec3::ONE, 2.0).is_err());
        let mut invalid = before;
        invalid.translation[0] = f32::INFINITY;
        assert!(scaled_record(&invalid, &MeshSelection::single(7), pivot, Vec3::ONE, 2.0).is_err());
    }

    #[test]
    fn scale_handle_pick_and_snapping_use_same_logical_axis() {
        let camera = camera();
        let handles = scale_handles(camera, Vec3::ZERO);
        assert!(handles[2].is_none());
        let handle = handles[0].as_ref().unwrap();
        let tip = handle.screen_tip / (camera.size * camera.inverse_scale);
        assert_eq!(
            pick_transform_handle(MeshEditTool::Scale, camera, Vec3::ZERO, tip),
            Some(MoveConstraint::X)
        );
        let settings = feathrise_editor_core::EditorSnapSettings {
            scale_factor: 0.25,
            ..default()
        };
        let factor = scale_factor(
            camera,
            Vec2::ZERO,
            Vec2::new(0.21, 0.13),
            Vec3::ZERO,
            MoveConstraint::X,
            settings,
            true,
        )
        .unwrap();
        assert!((factor * 4.0 - (factor * 4.0).round()).abs() < 1e-5);
        assert!(
            scale_factor(
                camera,
                Vec2::ZERO,
                Vec2::X,
                Vec3::ZERO,
                MoveConstraint::Z,
                settings,
                false
            )
            .is_err()
        );
    }

    #[test]
    fn single_point_self_rotation_and_zero_angle_preserve_parameter_recipe() {
        let before = record();
        let point = world_vertices(&before).unwrap()[7];
        assert_eq!(
            rotated_record(&before, &MeshSelection::single(7), point, Vec3::Y, 1.2).unwrap(),
            before
        );
        assert_eq!(
            rotated_record(&before, &MeshSelection::all(8), Vec3::ZERO, Vec3::Z, 0.0).unwrap(),
            before
        );
        assert!(rotated_record(&before, &MeshSelection::all(2), point, Vec3::ZERO, 1.2).is_err());
    }

    #[test]
    fn rotation_direction_and_pick_share_the_drawn_ring_including_edge_on_axes() {
        let camera = camera();
        let rings = rotation_rings(camera, Vec3::ZERO);
        assert!(rings.iter().all(Option::is_some), "侧视旋转环必须保留");
        let ring = rings[2].as_ref().unwrap();
        let cursor = ring.screen[9] / (camera.size * camera.inverse_scale);
        assert_eq!(
            pick_transform_handle(MeshEditTool::Rotate, camera, Vec3::ZERO, cursor),
            Some(MoveConstraint::Z)
        );
        let start = camera.project(Vec3::X).unwrap();
        let end = camera.project(Vec3::Y).unwrap();
        let (axis, radians) =
            rotation_delta(camera, start, end, Vec3::ZERO, MoveConstraint::Z).unwrap();
        assert_eq!(axis, Vec3::Z);
        assert!((radians - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        let (_, reverse) =
            rotation_delta(camera, end, start, Vec3::ZERO, MoveConstraint::Z).unwrap();
        assert!((reverse + radians).abs() < 1e-5);
        assert!(
            rotation_delta(camera, start, end, Vec3::ZERO, MoveConstraint::X)
                .unwrap()
                .1
                .is_finite()
        );
        assert!(rotation_delta(camera, Vec2::ZERO, end, Vec3::ZERO, MoveConstraint::Z).is_err());
    }

    #[test]
    fn edge_on_rings_remain_pickable_and_drag_continuously_across_camera_angles_and_dpi() {
        for perspective in [false, true] {
            for inverse_scale in [1.0, 0.5] {
                for tilt in [-0.03, 0.0, 0.03] {
                    let projection = if perspective {
                        Projection::default()
                    } else {
                        Projection::Orthographic(OrthographicProjection {
                            scaling_mode: bevy::camera::ScalingMode::FixedVertical {
                                viewport_height: 6.0,
                            },
                            ..OrthographicProjection::default_3d()
                        })
                    };
                    let transform = GlobalTransform::from(
                        Transform::from_xyz(0.0, tilt, 6.0).looking_at(Vec3::ZERO, Vec3::Y),
                    );
                    let camera = MoveCamera::from_projection(
                        &projection,
                        &transform,
                        Vec2::new(800., 600.) / inverse_scale,
                        inverse_scale,
                    )
                    .unwrap();
                    let rings = rotation_rings(camera, Vec3::ZERO);
                    let ring = rings[1].as_ref().expect("绿色Y环不能消失");
                    assert!(ring.edge_on);
                    let logical = camera.size * camera.inverse_scale;
                    let start = ring.screen[10] / logical;
                    assert_eq!(
                        pick_transform_handle(MeshEditTool::Rotate, camera, Vec3::ZERO, start),
                        Some(MoveConstraint::Y)
                    );
                    let drag = Vec2::new(36., 0.) / logical;
                    let (axis, radians) =
                        rotation_delta(camera, start, start + drag, Vec3::ZERO, MoveConstraint::Y)
                            .unwrap();
                    assert_eq!(axis, Vec3::Y);
                    assert!((radians - 0.5).abs() < 1e-4);
                    assert!(
                        (rotation_delta(
                            camera,
                            start,
                            start - drag,
                            Vec3::ZERO,
                            MoveConstraint::Y
                        )
                        .unwrap()
                        .1 + radians)
                            .abs()
                            < 1e-4
                    );
                    assert!(
                        rotation_delta(
                            camera,
                            start,
                            Vec2::splat(f32::NAN),
                            Vec3::ZERO,
                            MoveConstraint::Y
                        )
                        .is_err()
                    );
                }
            }
        }
    }

    #[test]
    fn move_handle_pick_matches_arrows_and_center_view_square() {
        let camera = camera();
        assert_eq!(
            pick_transform_handle(MeshEditTool::Move, camera, Vec3::ZERO, Vec2::ZERO),
            Some(MoveConstraint::View)
        );
        let arrows = move_arrows(camera, Vec3::ZERO);
        assert!(arrows[2].is_none());
        let arrow = arrows[0].as_ref().unwrap();
        let cursor =
            arrow.screen[0].lerp(arrow.screen[1], 0.6) / (camera.size * camera.inverse_scale);
        assert_eq!(
            pick_transform_handle(MeshEditTool::Move, camera, Vec3::ZERO, cursor),
            Some(MoveConstraint::X)
        );
        assert_eq!(
            pick_transform_handle(MeshEditTool::Select, camera, Vec3::ZERO, cursor),
            None
        );
    }
}
