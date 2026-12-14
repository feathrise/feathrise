//! 从落盘格式检查对称性、闭合边、长度和原有网格编辑能力。
use super::*;
use std::collections::HashMap;

fn blank() -> GlbStructure {
    fixture(
        &json!({"asset":{"version":"2.0"},"scenes":[{"nodes":[]}]}),
        &[],
    )
}

#[test]
fn humanoid_closed_symmetric_body_keeps_its_dimensions_and_uvs() {
    for spec in [
        HumanoidSpec::default(),
        HumanoidSpec {
            pose: HumanoidPose::A,
            waist: 0.87,
            shoulders: 0.47,
            heads: 7.2,
            arm: 0.74,
            leg: 0.85,
            height: 1.89,
        },
    ] {
        let mut doc = blank();
        let node = doc.append_humanoid(GlbParent::Scene(0), spec).unwrap();
        let saved = GlbStructure::from_bytes(&doc.encode().unwrap()).unwrap();
        let (points, indices) = saved.primitive_geometry(node, 0).unwrap();
        let uv = saved.primitive_uv(node, 0).unwrap().unwrap();
        assert_eq!(points.len(), uv.len());
        assert!(
            uv.iter()
                .all(|v| v.min_element() > 0. && v.max_element() < 1.)
        );
        let half = points.len() / 2;
        for (&p, &q) in points[..half].iter().zip(&points[half..]) {
            assert_eq!(p, q * Vec3::new(-1., 1., 1.));
        }
        assert_eq!(points.iter().map(|p| p.y).fold(f32::INFINITY, f32::min), 0.);
        assert_eq!(points.iter().map(|p| p.y).fold(0., f32::max), spec.height);
        let shoulder = spec.height * (0.945 - spec.heads.recip());
        let pelvis = spec.leg + 0.034 * spec.height;
        let waist_y = pelvis + 0.41 * (shoulder - 0.054 * spec.height - pelvis);
        let mut ring = points[..half]
            .iter()
            .copied()
            .filter(|p| (p.y - waist_y).abs() < 1e-5 && p.x < spec.shoulders / 2.)
            .collect::<Vec<_>>();
        ring.sort_by(|a, b| a.z.total_cmp(&b.z));
        let girth = 2. * ring.windows(2).map(|w| w[0].distance(w[1])).sum::<f32>();
        assert!((girth - spec.waist).abs() < 1e-5);
        let crotch = points
            .iter()
            .filter(|p| p.x == 0.)
            .map(|p| p.y)
            .fold(f32::INFINITY, f32::min);
        assert_eq!(crotch, spec.leg);
        let span = points.iter().map(|p| p.x).fold(0., f32::max);
        let angle = if spec.pose == HumanoidPose::A {
            38_f32.to_radians()
        } else {
            0.
        };
        assert!((span - spec.shoulders * 0.5 - spec.arm * angle.cos()).abs() < 1e-5);
        // UV 拆点在空间上按精确相同的位置缝合，每条共边必须只出现两次且绕向相反。
        let mut edges = HashMap::new();
        let mut vertices = HashSet::new();
        let mut volume = 0.;
        for f in indices.chunks_exact(3) {
            let ids = [f[0], f[1], f[2]].map(|i| i as usize);
            let [a, b, c] = ids.map(|i| uv[i]);
            assert!((b - a).perp_dot(c - a) < 0.);
            let [a, b, c] = ids.map(|i| points[i]);
            volume += a.dot(b.cross(c));
            let keys =
                [a, b, c].map(|p| p.to_array().map(|v| if v == 0. { 0 } else { v.to_bits() }));
            for i in 0..3 {
                let (u, v) = (keys[i], keys[(i + 1) % 3]);
                vertices.insert(u);
                assert_ne!(u, v);
                let edge = edges.entry((u.min(v), u.max(v))).or_insert((0, 0));
                edge.0 += 1;
                edge.1 += if u < v { 1 } else { -1 };
            }
        }
        assert!(volume > 0.);
        assert!(edges.values().all(|&e| e == (2, 0)));
        assert_eq!(vertices.len() + indices.len() / 3, edges.len() + 2);
    }
}

#[test]
fn humanoid_rejects_bad_proportions_before_edit_and_keeps_siblings() {
    let mut doc = blank();
    let parent = GlbParent::Scene(0);
    let folder = doc.create_folder(parent, "基础人形").unwrap();
    let before = doc.encode().unwrap();
    for spec in [
        HumanoidSpec {
            arm: f32::NAN,
            ..Default::default()
        },
        HumanoidSpec {
            leg: 1.5,
            ..Default::default()
        },
        HumanoidSpec {
            heads: 0.,
            ..Default::default()
        },
    ] {
        assert!(doc.append_humanoid(parent, spec).is_err());
        assert_eq!(doc.encode().unwrap(), before);
    }
    let base = HumanoidSpec::default();
    let scaled = base.with_height(2. * base.height);
    assert_eq!(scaled.waist, 2. * base.waist);
    assert_eq!(scaled.heads, base.heads);
    let node = doc.append_humanoid(parent, scaled).unwrap();
    assert!(doc.node(folder).unwrap().folder);
    assert_eq!(doc.node(node).unwrap().name, "基础人形.001");
    let (positions, indices) = doc.primitive_geometry(node, 0).unwrap();
    let mut edited = positions.clone();
    edited.iter_mut().for_each(|p| p.z += 0.1);
    doc.replace_mesh_positions_transformed(
        node,
        0,
        &[PrimitivePositionEdit {
            primitive: 0,
            expected_positions: &positions,
            expected_indices: &indices,
            positions: &edited,
        }],
        &[PrimitivePositionTransform {
            primitive: 0,
            local_linear: bevy::prelude::Mat3::IDENTITY,
            affected: &(0..positions.len() as u32).collect::<Vec<_>>(),
            mirrored: &[],
            weighted: &[],
        }],
    )
    .unwrap();
    let reopened = GlbStructure::from_bytes(&doc.encode().unwrap()).unwrap();
    assert_eq!(reopened.primitive_geometry(node, 0).unwrap().0, edited);
}
