//! Y 向上、+Z 朝前、角色左侧为 +X。沿关节布环，肩和胯共用躯干边界，不拼接相交的封闭部件。
use super::{
    HumanoidPose, HumanoidSpec, Vec3,
    strips::{Body, Strips},
};
use std::f32::consts::PI;

pub(super) const DROP: f32 = 38_f32.to_radians();

fn ellipse(i: usize) -> (f32, f32) {
    let (x, z) = (i as f32 * PI / 8.).sin_cos();
    (if i == 0 || i == 8 { 0. } else { x }, z)
}

pub(super) fn generate(s: HumanoidSpec) -> Result<Body, String> {
    let mut mesh = Strips::default();
    let h = s.height;
    let head = h / s.heads;
    let shoulder = s.shoulder_y();
    let chest = shoulder - 0.054 * h;
    let hip = s.leg + 0.034 * h;
    let trunk = chest - hip;
    // 用实际十六边形周长反解腰环半径，避免用圆周近似椭圆腰围。
    let half: Vec<_> = (0..=8)
        .map(|i| {
            let (x, z) = ellipse(i);
            Vec3::new(x, 0., z * 0.73)
        })
        .collect();
    let waist = s.waist / (2. * half.windows(2).map(|p| p[0].distance(p[1])).sum::<f32>());
    let pelvis = 0.068 * h + 0.32 * waist;
    let width = s.shoulders * 0.44;
    // 从裆顶到颈根，给髋、腰、胸、肩峰分别留出可选的环。
    let mut rows: Vec<Vec<_>> = [
        (s.leg + 0.018 * h, pelvis * 0.96, 0.063 * h, -0.009 * h),
        (hip, pelvis, 0.067 * h, -0.008 * h),
        (hip + 0.18 * trunk, pelvis * 0.98, 0.065 * h, -0.004 * h),
        (hip + 0.41 * trunk, waist, waist * 0.73, 0.),
        (hip + 0.64 * trunk, 0.5 * (waist + width), 0.062 * h, 0.),
        (hip + 0.86 * trunk, width * 0.98, 0.068 * h, 0.003 * h),
        (chest, width, 0.069 * h, 0.003 * h),
        (shoulder - 0.009 * h, width, 0.059 * h, 0.),
        (shoulder + 0.023 * h, width * 0.91, 0.043 * h, -0.004 * h),
        (shoulder + 0.035 * h, 0.044 * h, 0.036 * h, -0.004 * h),
        (shoulder + 0.046 * h, 0.031 * h, 0.030 * h, -0.003 * h),
    ]
    .into_iter()
    .map(|(y, rx, rz, cz)| {
        (0..=8)
            .map(|i| {
                let (x, z) = ellipse(i);
                mesh.point(Vec3::new(rx * x, y, cz + rz * z))
            })
            .collect()
    })
    .collect();

    // 头部以实际头高为单位塑造下颌、鼻尖、眉弓和后脑，颈后接点高于下巴。
    for (level, rx, rz, cz, nose) in [
        (0.0, 0.22, 0.27, 0.19, 0.),
        (0.11, 0.29, 0.37, 0.105, 0.015),
        (0.28, 0.34, 0.43, 0.035, 0.07),
        (0.41, 0.36, 0.46, 0., 0.018),
        (0.52, 0.36, 0.47, 0.005, 0.025),
        (0.70, 0.35, 0.45, 0., 0.),
        (0.85, 0.30, 0.38, -0.015, 0.),
        (0.95, 0.19, 0.25, -0.015, 0.),
    ] {
        rows.push(
            (0..=8)
                .map(|i| {
                    let (x, z) = ellipse(i);
                    let lift = (0.28_f32 - level).max(0.) * (1. - z) * 0.31;
                    mesh.point(Vec3::new(
                        rx * x * head,
                        h - head + (level + lift) * head,
                        (cz + rz * z + if i == 0 { nose } else { 0. }) * head,
                    ))
                })
                .collect(),
        );
    }
    mesh.strip(
        &rows,
        Vec3::new(0., h, -0.015 * head),
        [0.425, 0.01],
        false,
        |r, c| (6..8).contains(&r) && (2..6).contains(&c),
    );

    let mut socket = rows[6][2..=6].to_vec();
    socket.push(rows[7][6]);
    socket.extend(rows[8][2..=6].iter().rev());
    socket.extend([rows[7][2], rows[6][2]]);
    arm(&mut mesh, s, socket);
    leg(&mut mesh, s, rows[0].clone());
    mesh.finish()
}

fn arm(mesh: &mut Strips, s: HumanoidSpec, socket: Vec<usize>) {
    let angle = if s.pose == HumanoidPose::A { DROP } else { 0. };
    let shoulder = Vec3::new(s.shoulders / 2., s.shoulder_y(), 0.);
    let axis = Vec3::new(angle.cos(), -angle.sin(), 0.);
    let size = (0.44 * s.shoulders).min(s.height * 0.10).min(0.30 * s.arm);
    let mut rows = vec![socket];
    // 腋口先收成肩峰，再顺臂轴过渡。肘部三环、腕部两环，手掌朝下，拇指侧朝前。
    for (t, ry, rz, thumb) in [
        (0.0, 0.39, 0.385, 0.),
        (0.105, 0.385, 0.36, 0.),
        (0.23, 0.32, 0.305, 0.),
        (0.36, 0.29, 0.27, 0.),
        (0.42, 0.245, 0.235, 0.),
        (0.455, 0.24, 0.23, 0.),
        (0.49, 0.24, 0.23, 0.),
        (0.56, 0.26, 0.255, 0.),
        (0.69, 0.192, 0.205, 0.),
        (0.758, 0.14, 0.17, 0.),
        (0.79, 0.14, 0.17, 0.),
        (0.84, 0.136, 0.235, 0.06),
        (0.89, 0.122, 0.236, 0.095),
        (0.92, 0.104, 0.215, 0.),
        (0.98, 0.077, 0.14, 0.),
    ] {
        let a = angle * (t / 0.18_f32).min(1.);
        let up = Vec3::new(a.sin(), a.cos(), 0.);
        let center = shoulder + axis * (s.arm * t);
        let mut ring: Vec<_> = (0..12)
            .map(|i| {
                let (z, y) = ((i + 4) as f32 * PI / 6.).sin_cos();
                let depth = rz * z + thumb * z.max(0.).powi(4);
                mesh.point(center + (up * (y * ry) + Vec3::Z * depth) * size)
            })
            .collect();
        ring.push(ring[0]);
        rows.push(ring);
    }
    mesh.strip(
        &rows,
        shoulder + axis * s.arm,
        [0.99, 0.75],
        false,
        |_, _| false,
    );
}

fn leg(mesh: &mut Strips, s: HumanoidSpec, mut hip: Vec<usize>) {
    let h = s.height;
    // 裆弧在对称面上与另一条腿共享，向下接完整的十二边形腿环。
    for i in [-1, 0, 1] {
        hip.push(mesh.point(Vec3::new(
            0.,
            s.leg + i32::abs(i) as f32 * 0.006 * h,
            (i as f32 * 0.034 - 0.007) * h,
        )));
    }
    hip.push(hip[0]);
    let mut rows = vec![hip];
    // 腿长比例、左右中心、横纵半径、前后偏移。踝以下逐步向前延伸至鞋尖。
    for (t, cx, rx, rz, cz) in [
        (0.978, 0.049, 0.044, 0.058, -0.006),
        (0.89, 0.050, 0.044, 0.053, -0.003),
        (0.74, 0.050, 0.04, 0.047, 0.),
        (0.61, 0.049, 0.031, 0.035, 0.005),
        (0.555, 0.049, 0.029, 0.032, 0.008),
        (0.52, 0.049, 0.028, 0.031, 0.008),
        (0.48, 0.049, 0.027, 0.030, 0.005),
        (0.37, 0.049, 0.032, 0.036, -0.004),
        (0.26, 0.049, 0.027, 0.031, -0.007),
        (0.14, 0.049, 0.020, 0.023, -0.006),
        (0.105, 0.049, 0.020, 0.024, -0.005),
        (0.079, 0.049, 0.024, 0.045, 0.012),
        (0.05, 0.049, 0.029, 0.070, 0.036),
        (0.02, 0.049, 0.03, 0.074, 0.037),
        (0., 0.049, 0.028, 0.071, 0.037),
    ] {
        let mut ring: Vec<_> = (0..12)
            .map(|i| {
                let (x, z) = ((i as f32 - 2.) * PI / 6.).sin_cos();
                mesh.point(Vec3::new((cx + rx * x) * h, t * s.leg, (cz + rz * z) * h))
            })
            .collect();
        ring.push(ring[0]);
        rows.push(ring);
    }
    mesh.strip(
        &rows,
        Vec3::new(0.049 * h, 0., 0.037 * h),
        [0.44, 0.735],
        true,
        |_, _| false,
    );
}
