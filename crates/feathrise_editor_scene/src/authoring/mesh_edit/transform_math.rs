//! 点边面选择集的移动、旋转、缩放手柄与世界变换逆算；显示与拾取共用选点坐标。

use super::types::MoveConstraint;
use crate::viewport::placement_move::MoveCamera;
use bevy::prelude::*;
use feathrise_editor_animation_model::gizmo;

pub(crate) fn rotation_delta(
    camera: MoveCamera,
    start: Vec2,
    current: Vec2,
    origin: Vec3,
    constraint: MoveConstraint,
) -> Result<(Vec3, f32), String> {
    gizmo::rotation_delta(*camera, start, current, origin, constraint)
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_mesh_model::ElementTransform;
    use feathrise_editor_mesh::OPERATIONS;
    use crate::{
        authoring::mesh_edit::{
            mesh_geometry::{WorldMesh, selection_center}, native_source::{NativeOrigin, NativeSource},
            selection::MeshSelection,
            types::{MeshEditTool, MeshElementKind},
        },
        resources::{SceneEditorState, SceneEditorViewportState},
        ui::asset_preview::gltf_tree::TreeItemBinding, viewport::components::ViewportHost,
    };
    use feathrise_editor_animation_model::data::AnimationDocument;
    use feathrise_scene_content::{ScenePlacementAssetTarget, ScenePlacementRecord};
    use feathrise_scene_glb::write_scene_placements_glb;
    use std::sync::{Arc, atomic::AtomicBool};

    /// 只生成实际源文档。变换、预览和确认走正式入口。
    fn cube(record: &ScenePlacementRecord, world: Mat4) -> (Arc<AnimationDocument>, NativeSource, Arc<WorldMesh>) {
        let mut scene = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121])).placements;
        scene.schema_version = feathrise_scene_content::SCENE_SCHEMA_VERSION;
        scene.placements = vec![record.clone()];
        let bytes = write_scene_placements_glb(&scene, "scene.glb", None).unwrap();
        let document = Arc::new(AnimationDocument::from_glb_bytes(std::path::Path::new("scene.glb"), bytes).unwrap());
        let binding = TreeItemBinding { asset_root: default(), path: "scene.glb".into(), tab: 1, revision: 1, generation: 1 };
        let origin = NativeOrigin::Asset { binding, document: document.clone(), viewport: ViewportHost::Asset };
        let (source, mesh) = NativeSource::from_document(&document, origin, 1, world, &AtomicBool::new(false)).unwrap();
        (document, source, mesh)
    }

    fn record() -> ScenePlacementRecord {
        serde_json::from_value(serde_json::json!({
            "id":"element-rotate", "asset_path":"", "asset_target":ScenePlacementAssetTarget::DEFAULT_CUBOID,
            "translation":[3,2,-4], "yaw_degrees":37, "scale":[1.2,2.1,0.7]
        })).unwrap()
    }

    fn camera() -> MoveCamera {
        crate::viewport::placement_move::scene_move_camera(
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
        let instance = Mat4::from_scale_rotation_translation(Vec3::from_array(before.scale),
            crate::authoring::placement_pose::placement_rotation(&before), Vec3::from_array(before.translation));
        let cancel = AtomicBool::new(false);
        for world in [world, instance] {
            let (document, source, mesh) = cube(&before, world);
            let face = mesh.selected_vertices(MeshElementKind::Face, &MeshSelection::single(1));
            assert_eq!(face.len(), 4);
            for selected in [mesh.all(MeshElementKind::Vertex), face] {
                let origin = selection_center(&mesh.vertices, &selected).unwrap();
                for transform in [
                    ElementTransform::Rotate { origin, axis: Vec3::Y, radians: 0.12 },
                    ElementTransform::Scale { origin, factors: Vec3::new(1.15, 1., 1.) },
                ] {
                    let (points, frames) = (OPERATIONS.transform)(&source.primitives, &mesh, &selected, source.world,
                        transform, &[], &Default::default()).unwrap();
                    let change = source.position_change(points, frames).unwrap();
                    let preview = source.preview_mesh(Some(&change), &Default::default()).unwrap();
                    let edited = change.edit_document(&document, 1, source.mesh, &cancel).unwrap().unwrap();
                    let (_, result) = NativeSource::from_document(&edited, source.origin.clone(), 1, world, &cancel).unwrap();
                    assert_eq!(result.vertices, preview.vertices);
                    assert_eq!(result.vertices.len(), mesh.vertices.len());
                    for (index, (&point, &actual)) in mesh.vertices.iter().zip(&result.vertices).enumerate() {
                        if !selected.contains(index) {
                            assert_eq!(actual, point);
                            continue;
                        }
                        let expected = match transform {
                            ElementTransform::Rotate { radians, .. } => Quat::from_rotation_y(radians) * (point - origin),
                            ElementTransform::Scale { factors, .. } => (point - origin) * factors,
                            _ => unreachable!(),
                        };
                        assert!(actual.distance(origin + expected) < 1e-5);
                    }
                    let saved = edited.encode().unwrap();
                    let file = feathrise_scene_glb::read_scene_placements(&saved, "scene.glb").unwrap();
                    let after = &file.placements[0];
                    assert_eq!((&after.id, &after.editor), (&before.id, &before.editor));
                    assert_eq!((after.translation, after.scale), (before.translation, before.scale));
                    assert!((after.yaw_degrees - before.yaw_degrees).abs() < 1e-4);
                    assert!(!after.asset_target.is_builtin_mesh());
                }
            }
        }
    }

    #[test]
    fn identity_transform_preserves_recipe_and_invalid_transforms_are_rejected() {
        let (document, source, mesh) = cube(&record(), Mat4::IDENTITY);
        let selected = mesh.all(MeshElementKind::Vertex);
        let origin = mesh.vertices[0];
        let scale = |factor| ElementTransform::Scale { origin, factors: Vec3::splat(factor) };
        for transform in [scale(1.0), ElementTransform::Rotate { origin, axis: Vec3::Z, radians: 0.0 }] {
            let (points, frames) = (OPERATIONS.transform)(&source.primitives, &mesh, &selected, source.world,
                transform, &[], &Default::default()).unwrap();
            let change = source.position_change(points, frames).unwrap();
            assert!(change.edit_document(&document, 1, source.mesh, &AtomicBool::new(false)).unwrap().is_none());
            assert!(document.scene_author_mesh_node(1).unwrap().is_some());
        }
        for factor in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert!((OPERATIONS.transform)(&source.primitives, &mesh, &selected, source.world,
                scale(factor), &[], &Default::default()).is_err());
        }
        let invalid = ElementTransform::Rotate { origin, axis: Vec3::ZERO, radians: 1.2 };
        assert!((OPERATIONS.transform)(&source.primitives, &mesh, &selected, source.world,
            invalid, &[], &Default::default()).is_err());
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
        let world = Mat4::from_scale_rotation_translation(Vec3::from_array(before.scale),
            Quat::IDENTITY, Vec3::from_array(before.translation));
        let (_, source, mesh) = cube(&before, world);
        for index in 0..mesh.vertices.len() {
            let mask = MeshSelection::single(index);
            // 真实会话从拾取共用的 f32 世界点求支点，不能把同一点误判成偏心缩放。
            let origin = selection_center(&mesh.vertices, &mask).unwrap();
            let rotation = ElementTransform::Rotate { origin, axis: Vec3::Y, radians: 1.2 };
            let scales = [Vec3::ONE, Vec3::X, Vec3::Y, Vec3::Z].into_iter().flat_map(|axes|
                [0.5, 2.0].map(|factor| ElementTransform::Scale { origin, factors: Vec3::ONE + axes * (factor - 1.) }));
            for transform in scales.chain([rotation]) {
                let (points, _) = (OPERATIONS.transform)(&source.primitives, &mesh, &mask, source.world,
                    transform, &[], &Default::default()).unwrap();
                for (changed, (original, _)) in points.iter().zip(source.primitives.iter()) {
                    assert_eq!(changed, original, "单点绕自身变换不应产生位置偏移");
                }
            }
        }
    }

    #[test]
    fn single_point_scale_noop_still_rejects_invalid_instance_transform() {
        let (_, source, mesh) = cube(&record(), Mat4::IDENTITY);
        let selected = MeshSelection::single(0);
        let scale = ElementTransform::Scale { origin: mesh.vertices[0], factors: Vec3::splat(2.) };
        let apply = |world| (OPERATIONS.transform)(&source.primitives, &mesh, &selected, world, scale, &[], &Default::default());
        assert!(apply(Mat4::from_scale(Vec3::new(-1., 1., 1.))).is_ok());
        for value in [0.0, f32::NAN, f32::INFINITY] {
            assert!(apply(Mat4::from_scale(Vec3::new(value, 1., 1.))).is_err());
        }
        assert!(apply(Mat4::from_rotation_y(f32::NAN)).is_err());
        assert!(apply(Mat4::from_translation(Vec3::splat(f32::INFINITY))).is_err());
    }

    #[test]
    fn scale_handle_pick_and_snapping_use_same_logical_axis() {
        let camera = camera();
        let handles = gizmo::scale_handles(*camera, Vec3::ZERO);
        assert!(handles[2].is_none());
        let handle = handles[0].as_ref().unwrap();
        let tip = handle.screen_tip / (camera.size * camera.inverse_scale);
        assert_eq!(
            gizmo::pick_transform_handle(MeshEditTool::Scale, *camera, Vec3::ZERO, tip),
            Some(MoveConstraint::X)
        );
        let settings = feathrise_editor_core::EditorSnapSettings {
            scale_factor: 0.25,
            ..default()
        };
        let factor = gizmo::scale_factor(
            *camera,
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
            gizmo::scale_factor(
                *camera,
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
    fn rotation_direction_and_pick_share_the_drawn_ring_including_edge_on_axes() {
        let camera = camera();
        let rings = gizmo::rotation_rings(*camera, Vec3::ZERO);
        assert!(rings.iter().all(Option::is_some), "侧视旋转环必须保留");
        let ring = rings[2].as_ref().unwrap();
        let cursor = ring.screen[9] / (camera.size * camera.inverse_scale);
        assert_eq!(
            gizmo::pick_transform_handle(MeshEditTool::Rotate, *camera, Vec3::ZERO, cursor),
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
                    let rings = gizmo::rotation_rings(*camera, Vec3::ZERO);
                    let ring = rings[1].as_ref().expect("绿色Y环不能消失");
                    assert!(ring.edge_on);
                    let logical = camera.size * camera.inverse_scale;
                    let start = ring.screen[10] / logical;
                    assert_eq!(
                        gizmo::pick_transform_handle(MeshEditTool::Rotate, *camera, Vec3::ZERO, start),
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
            gizmo::pick_transform_handle(MeshEditTool::Move, *camera, Vec3::ZERO, Vec2::ZERO),
            Some(MoveConstraint::View)
        );
        let arrows = gizmo::move_arrows(*camera, Vec3::ZERO);
        assert!(arrows[2].is_none());
        let arrow = arrows[0].as_ref().unwrap();
        let cursor =
            arrow.screen[0].lerp(arrow.screen[1], 0.6) / (camera.size * camera.inverse_scale);
        assert_eq!(
            gizmo::pick_transform_handle(MeshEditTool::Move, *camera, Vec3::ZERO, cursor),
            Some(MoveConstraint::X)
        );
        assert_eq!(
            gizmo::pick_transform_handle(MeshEditTool::Select, *camera, Vec3::ZERO, cursor),
            None
        );
    }
}
