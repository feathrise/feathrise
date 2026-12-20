//! 点、边、面选区共用的位移、旋转和缩放。每个手势候选只处理冻结的原始图元。
use bevy::{math::{DQuat, DVec3}, prelude::*};
use feathrise_editor_mesh_model::{
    ElementTransform, NativePositionTransform, check_cancel, geometry::WorldMesh, selection::MeshSelection,
};

/// 原生源顶点保持图元/角身份，几何选区通过映射传播到接缝两侧。
/// 只将世界位移逆变换为局部增量，未选点原样保留，避免无意义的浮点往返。
pub(super) fn native_positions(
    primitives: &[(Vec<Vec3>, Vec<u32>)],
    mesh: &WorldMesh,
    selected: &MeshSelection,
    world: Mat4,
    transform: ElementTransform,
    weights: &[f32],
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<(Vec<Vec<Vec3>>, Vec<NativePositionTransform>), String> {
    let source = mesh.source_vertices();
    let count = primitives.iter().try_fold(0_usize, |count, (points, _)| count.checked_add(points.len()))
        .ok_or("原生顶点数量超出范围")?;
    if source.len() != count { return Err("原生图元与工作网格的来源不一致".into()); }
    if !selected.fits(mesh.vertices.len()) { return Err("顶点选择已经超出当前拓扑".into()); }
    if !weights.is_empty() && weights.len() != mesh.vertices.len() {
        return Err("比例编辑权重与当前拓扑不匹配".into());
    }
    if !world.is_finite() { return Err("网格节点的世界变换无效".into()); }
    let inverse = world.inverse();
    if !inverse.is_finite() { return Err("网格节点变换不可逆".into()); }
    let world_linear = Mat3::from_mat4(world);
    let inverse_linear = Mat3::from_mat4(inverse);
    let linear = match transform {
        ElementTransform::Move(_) => Mat3::IDENTITY,
        ElementTransform::Rotate { axis, radians, .. } => {
            Mat3::from_quat(Quat::from_axis_angle(axis.try_normalize().ok_or("旋转轴无效")?, radians))
        }
        ElementTransform::Scale { axes, factor, .. } => Mat3::from_diagonal(Vec3::ONE + axes * (factor - 1.0)),
    };
    // 局部方向不能从点位差猜测，尤其缩放轴垂直于基础平面时点位完全不变。
    let local_linear = if linear == Mat3::IDENTITY { Mat3::IDENTITY }
        else { inverse_linear * linear * world_linear };
    if !local_linear.is_finite() || !local_linear.inverse().is_finite() { return Err("元素方向变换无效".into()); }
    enum PreparedTransform {
        Move(DVec3),
        Rotate { origin: DVec3, axis: Vec3, radians: f32, rotation: DQuat },
        Scale { origin: DVec3, factors: DVec3 },
    }
    let transform = match transform {
        ElementTransform::Move(delta) if delta.is_finite() => PreparedTransform::Move(delta.as_dvec3()),
        ElementTransform::Rotate { origin, axis, radians } if origin.is_finite() && radians.is_finite() => {
            let axis = axis.try_normalize().ok_or("旋转轴无效")?;
            PreparedTransform::Rotate { origin: origin.as_dvec3(), axis, radians,
                rotation: DQuat::from_axis_angle(axis.as_dvec3(), f64::from(radians)) }
        }
        ElementTransform::Scale { origin, axes, factor }
            if origin.is_finite() && axes.is_finite() && factor.is_finite() && factor > 0.0 => {
            PreparedTransform::Scale { origin: origin.as_dvec3(), factors: DVec3::ONE + axes.as_dvec3() * f64::from(factor - 1.0) }
        }
        _ => return Err("元素变换不是有效有限值".into()),
    };
    let mut offset = 0;
    let mut result = Vec::with_capacity(primitives.len());
    let mut transforms = Vec::with_capacity(primitives.len());
    for (points, _) in primitives {
        let mut output = Vec::with_capacity(points.len());
        let mut affected = Vec::new();
        let mut weighted = Vec::new();
        for (index, &point) in points.iter().enumerate() {
            check_cancel(cancel)?;
            let vertex = source[offset + index];
            let after = if selected.contains(vertex) {
                let id = u32::try_from(index).map_err(|_| "原顶点索引超出 GLB 范围")?;
                let weight = if weights.is_empty() { 1.0 } else { weights[vertex] };
                let w = f64::from(weight);
                if weight == 1.0 { affected.push(id); }
                // 手柄中心来自静置显示点，但写入的 POSITION 必须变换基础点；形态方向由同一事务另行变换。
                let position = world.transform_point3(point).as_dvec3();
                let delta = match &transform {
                    PreparedTransform::Move(delta) if weight != 1.0 => {
                        weighted.push((id, Mat3::IDENTITY));
                        *delta * w
                    }
                    PreparedTransform::Rotate { origin, axis, radians, .. } if weight != 1.0 => {
                        // 衰减旋转角而不是在旋转前后两点间线性插值，避免大角度旋转时塌陷。
                        let q = DQuat::from_axis_angle(axis.as_dvec3(), f64::from(*radians) * w);
                        weighted.push((id, inverse_linear * Mat3::from_quat(q.as_quat()) * world_linear));
                        q * (position - *origin) - (position - *origin)
                    }
                    PreparedTransform::Scale { origin, factors } if weight != 1.0 => {
                        let change = (*factors - DVec3::ONE) * w;
                        weighted.push((id, inverse_linear * Mat3::from_diagonal((DVec3::ONE + change).as_vec3()) * world_linear));
                        (position - *origin) * change
                    }
                    PreparedTransform::Move(delta) => *delta,
                    PreparedTransform::Rotate { origin, rotation, .. } => *rotation * (position - *origin) - (position - *origin),
                    PreparedTransform::Scale { origin, factors } => (position - *origin) * (*factors - DVec3::ONE),
                };
                if delta == DVec3::ZERO { point } else { point + inverse.transform_vector3(delta.as_vec3()) }
            } else {
                point
            };
            if !after.is_finite() { return Err("元素变换产生了无效坐标".into()); }
            output.push(after);
        }
        result.push(output);
        transforms.push(NativePositionTransform { local_linear, affected, mirrored: Vec::new(), weighted });
        offset += points.len();
    }
    Ok((result, transforms))
}

#[cfg(test)]
mod native_tests {
    use super::*;
    use feathrise_editor_mesh_model::geometry::native_world_mesh;

    #[test]
    fn rejects_incomplete_proportional_weights_before_moving_points() {
        let parts = [(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2])];
        let mesh = native_world_mesh(&parts, Mat4::IDENTITY).unwrap();
        let result = native_positions(&parts, &mesh, &MeshSelection::all(3), Mat4::IDENTITY,
            ElementTransform::Move(Vec3::Z), &[1.0, 0.5], &Default::default());
        assert!(matches!(result, Err(error) if error.contains("权重")));
    }


    #[test]
    fn world_transform_updates_each_source_corner_of_the_selected_seam() {
        let primitives = vec![
            (vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2]),
            (vec![Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::Y], vec![0, 1, 2]),
        ];
        let world = Mat4::from_scale_rotation_translation(
            Vec3::new(2.0, 3.0, 1.0), Quat::from_rotation_z(0.4), Vec3::new(5.0, 6.0, 7.0),
        );
        let mesh = native_world_mesh(&primitives, world).unwrap();
        let vertex = mesh.source_vertices()[1];
        assert_eq!(vertex, mesh.source_vertices()[3]);
        let selected = MeshSelection::single(vertex);
        let delta = Vec3::new(0.25, -0.125, 0.5);
        let result = native_positions(&primitives, &mesh, &selected, world, ElementTransform::Move(delta), &[], &Default::default()).unwrap();
        let expected = Vec3::X + world.inverse().transform_vector3(delta);
        assert!(result.0[0][1].distance(expected) < 1e-6);
        assert_eq!(result.0[0][1], result.0[1][0], "接缝两侧必须一起移动");
        assert_eq!(result.0[0][0], primitives[0].0[0]);
        assert_eq!(result.0[1][2], primitives[1].0[2]);
    }

    #[test]
    fn zero_motion_preserves_exact_source_floats_and_invalid_transform_fails() {
        let primitive = (vec![Vec3::new(0.000_123, 0.2, 0.3), Vec3::X, Vec3::Y], vec![0, 1, 2]);
        let world = Mat4::from_scale_rotation_translation(Vec3::splat(0.5), Quat::from_rotation_x(0.7), Vec3::splat(20.0));
        let mesh = native_world_mesh(std::slice::from_ref(&primitive), world).unwrap();
        let selected = MeshSelection::all(3);
        let result = native_positions(std::slice::from_ref(&primitive), &mesh, &selected, world,
            ElementTransform::Move(Vec3::ZERO), &[], &Default::default()).unwrap();
        assert_eq!(result.0[0], primitive.0);
        assert!(native_positions(&[primitive], &mesh, &selected, Mat4::ZERO,
            ElementTransform::Move(Vec3::X), &[], &Default::default()).is_err());
    }

    #[test]
    fn proportional_rotation_preserves_radius_and_supplies_the_same_morph_matrix() {
        let primitive = (vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2]);
        let mesh = native_world_mesh(std::slice::from_ref(&primitive), Mat4::IDENTITY).unwrap();
        let (positions, transforms) = native_positions(std::slice::from_ref(&primitive), &mesh,
            &MeshSelection::all(3), Mat4::IDENTITY,
            ElementTransform::Rotate { origin: Vec3::ZERO, axis: Vec3::Z, radians: std::f32::consts::FRAC_PI_2 },
            &[1.0, 0.5, 1.0], &Default::default()).unwrap();
        let expected = Vec3::new(1.0, 1.0, 0.0).normalize();
        assert!(positions[0][1].distance(expected) < 1e-6);
        assert_eq!(transforms[0].affected, [0, 2]);
        let [(index, matrix)] = transforms[0].weighted.as_slice() else { panic!("缺失衰减方向矩阵"); };
        assert_eq!(*index, 1);
        assert!((*matrix * Vec3::X).distance(expected) < 1e-6);
    }

    #[test]
    fn normal_axis_scale_preserves_positions_but_reports_morph_direction_transform() {
        let primitive = (vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2]);
        let mesh = native_world_mesh(std::slice::from_ref(&primitive), Mat4::IDENTITY).unwrap();
        let (positions, transforms) = native_positions(std::slice::from_ref(&primitive), &mesh,
            &MeshSelection::all(3), Mat4::IDENTITY,
            ElementTransform::Scale { origin: Vec3::ZERO, axes: Vec3::Z, factor: 2.0 }, &[], &Default::default()).unwrap();
        assert_eq!(positions[0], primitive.0);
        assert_eq!(transforms[0].affected, [0, 1, 2]);
        assert_eq!(transforms[0].local_linear * Vec3::Z, Vec3::Z * 2.0);
    }
}
