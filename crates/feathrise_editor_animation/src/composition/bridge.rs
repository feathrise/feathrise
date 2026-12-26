//! 源骨链比目标长时，按试播顺序合成多个局部转动。只烘焙有动态中间骨的目标通道。
use super::{AnimationDocument, HashMap, Keyframe, Quat};
use crate::data::Channel;
use feathrise_editor_animation_model::retarget::JointCorrection;

pub(super) fn bake(
    source: &AnimationDocument, parents: &[usize], node: usize, correction: &JointCorrection,
    channels: &HashMap<usize, &Channel>, duration: f32,
    ticket: &std::sync::Weak<()>,
) -> Result<Channel, String> {
    let chain = parents.iter().copied().chain([node]);
    let parts = chain.map(|i| (Quat::from_array(source.nodes[i].rotation), channels.get(&i).copied()))
        .collect::<Vec<_>>();
    let sample = |time: f32| {
        let local = parts.iter().fold(correction.before, |q, &(rest, channel)| {
            q * channel.map_or(rest, |c| Quat::from_slice(&c.sample(time)))
        });
        (local * correction.after).normalize()
    };
    let mut times = vec![0., duration];
    let step = parts.iter().filter_map(|(_, c)| *c).all(|c| c.interpolation == "STEP");
    for channel in parts.iter().filter_map(|(_, c)| *c) {
        for key in &channel.keys {
            times.push(key.time);
            // 当链中同时有连续和阶梯轨时，跳变前最后一个可表示的时刻仍应保留旧姿势。
            if !step && channel.interpolation == "STEP" && key.time > 0. {
                times.push(key.time.next_down());
            }
        }
    }
    times.sort_unstable_by(f32::total_cmp);
    times.dedup();
    let mut keys = Vec::new();
    for time in times {
        super::active(ticket)?;
        let rotation = sample(time);
        if !step && let Some(last) = keys.last().map(|key: &Keyframe| (key.time, Quat::from_slice(&key.value))) {
            refine(&sample, &mut keys, last, (time, rotation), ticket)?;
        }
        keys.push(key(time, rotation));
    }
    let mut channel = Channel::transform("rotation", keys);
    if step { channel.interpolation = "STEP".into(); }
    Ok(channel)
}

fn key(time: f32, rotation: Quat) -> Keyframe {
    Keyframe { time, value: rotation.to_array().to_vec(), in_tangent: vec![], out_tangent: vec![] }
}

/// 骨链上的旋转乘积通常不再是单条球面插值。四分点按 0.1° 局部误差验算，不改等价区间。
fn refine(
    sample: &impl Fn(f32) -> Quat, keys: &mut Vec<Keyframe>,
    (a, q): (f32, Quat), (b, r): (f32, Quat),
    ticket: &std::sync::Weak<()>,
) -> Result<(), String> {
    super::active(ticket)?;
    let t = a.midpoint(b);
    if t <= a || t >= b { return Ok(()); }
    let limit = 2. * (0.1f32.to_radians() / 4.).sin();
    for time in [a.midpoint(t), t, t.midpoint(b)] {
        let expected = sample(time);
        let actual = q.slerp(r, (time - a) / (b - a));
        if !expected.is_finite() || !actual.is_finite() { return Err("辅助骨旋转采样失败".into()); }
        if (actual - expected).length().min((actual + expected).length()) > limit {
            let mid = sample(t);
            refine(sample, keys, (a, q), (t, mid), ticket)?;
            keys.push(key(t, mid));
            refine(sample, keys, (t, mid), (b, r), ticket)?;
            break;
        }
    }
    Ok(())
}
