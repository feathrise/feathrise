//! 三次旋转的局部截取：保留单位四元数键，只在实际截断的曲线段上按角误差细分。

use super::{Channel, Keyframe};
use bevy::math::Vec4;

pub(super) fn append_cut(
    channel: &Channel,
    a: &Keyframe,
    b: &Keyframe,
    keys: &mut Vec<Keyframe>,
) -> Result<(), String> {
    let vec4 = |v: &[f32]| Vec4::from_slice(v).as_dvec4();
    let (p, q) = (vec4(&a.value), vec4(&b.value));
    let (dp, dq) = (vec4(&a.out_tangent), vec4(&b.in_tangent));
    let dt = f64::from(b.time) - f64::from(a.time);
    let (lp, lq) = (p.length(), q.length());
    if !lp.is_finite()
        || !lq.is_finite()
        || lp <= 1e-6
        || lq <= 1e-6
        || !dp.is_finite()
        || !dq.is_finite()
    {
        return Err("裁剪区间的三次旋转四元数或切线无效，请调整边界".into());
    }
    let (s0, s1) = (lp.recip(), lq.recip());
    // P 为原三次四元数，线性正因子 s 令 sP 两端为单位且各处朝向与 P 相同。
    // 单位端点 Hermite 与 sP 相差四次项 K·u²(1-u)²，其范数至多 |K|/16。
    let error = (s1 - s0).abs() * (2.0 * (p - q) + dt * (dp + dq)).length() / 16.0;
    let axis = p * s0;
    let lower = [p, p + dp * (dt / 3.0), q - dq * (dt / 3.0), q]
        .into_iter()
        .map(|control| axis.dot(control))
        .fold(f64::INFINITY, f64::min)
        * s0.min(s1);
    // 贝塞尔控制点在轴向上的最小投影给出 |sP| 下界，相对 1e-5 对应旋转偏差至多 2·asin(1e-5)。
    if error != 0.0 && (lower <= 0.0 || error > lower * 1e-5) {
        let time = (f64::from(a.time) + dt / 2.0) as f32;
        if !(a.time < time && time < b.time) {
            return Err("GLB 时间精度不足以保留三次旋转，请调整裁剪边界".into());
        }
        let middle = channel.boundary_key(time);
        append_cut(channel, a, &middle, keys)?;
        return append_cut(channel, &middle, b, keys);
    }
    // 在两端取 (sP)'，同时缩放原导数并补上 s'P。只替换此段朝内的一侧切线。
    let slope = (s1 - s0) / dt;
    let left = keys.last_mut().unwrap();
    left.value = (p * s0).as_vec4().to_array().to_vec();
    left.out_tangent = (dp * s0 + p * slope).as_vec4().to_array().to_vec();
    let mut right = b.clone();
    right.value = (q * s1).as_vec4().to_array().to_vec();
    right.in_tangent = (dq * s1 + q * slope).as_vec4().to_array().to_vec();
    keys.push(right);
    Ok(())
}
