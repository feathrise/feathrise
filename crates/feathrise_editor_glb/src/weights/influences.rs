//! 四影响蒙皮数值约束。所有编辑工具共享锁定及归一化规则。

use feathrise_editor_glb_model::weights::VertexWeights;

const WIDTH: usize = 4;

/// 绝不把最后一个可分配槽的余额强加给锁定骨骼。全部低于阈值时保留最强的自由影响。
pub(super) fn clean(vertex: VertexWeights, threshold: f32, locks: &[bool]) -> VertexWeights {
    let free = |i: usize| vertex.weights[i] > 0. && !locks[vertex.joints[i]];
    let Some(strongest) = (0..WIDTH).filter(|&i| free(i))
        .max_by(|&a, &b| vertex.weights[a].total_cmp(&vertex.weights[b]))
    else { return vertex; };
    let mut out = vertex;
    let mut budget = 1.;
    let mut retained = 0.;
    for i in 0..WIDTH {
        let weight = vertex.weights[i];
        if !free(i) {
            budget -= weight;
        } else if i != strongest && weight < threshold {
            out.weights[i] = 0.;
            out.joints[i] = 0;
        } else {
            retained += weight;
        }
    }
    if out == vertex { return vertex; }
    for i in (0..WIDTH).filter(|&i| free(i)) {
        out.weights[i] = out.weights[i] / retained * budget.max(0.);
    }
    out
}

pub(super) fn checked(
    joints: [usize; WIDTH],
    weights: [f32; WIDTH],
    count: usize,
) -> Option<VertexWeights> {
    let mut out = VertexWeights { joints, weights };
    for index in 0..WIDTH {
        let weight = weights[index];
        if !weight.is_finite()
            || weight < 0.0
            || joints[index] >= count
            || weight > 0.0
                && (0..index).any(|old| weights[old] > 0.0 && joints[old] == joints[index])
        {
            return None;
        }
    }
    let sum: f32 = weights.iter().sum();
    if !sum.is_finite() || sum <= f32::EPSILON {
        return None;
    }
    // 四个非负 f32 影响的舍入和求和可使总和偏离 1。已归一化的权重保留原位，
    // 否则反复打开草稿会改动未选顶点，甚至使撤销后的权重与原件不同。
    if (sum - 1.0).abs() > WIDTH as f32 * f32::EPSILON || weights.iter().any(|&weight| weight > 1.0) {
        for weight in &mut out.weights {
            *weight /= sum;
        }
    }
    Some(out)
}

pub(super) fn edit(
    vertex: VertexWeights,
    joint: usize,
    requested: f32,
    locked: &[bool],
) -> VertexWeights {
    if !requested.is_finite()
        || locked.get(joint) != Some(&false)
        || (requested - vertex.weight(joint)).abs() < 1e-6
    {
        return vertex;
    }
    let mut out = VertexWeights {
        joints: [0; WIDTH],
        weights: [0.0; WIDTH],
    };
    let mut keep = 0;
    let mut locked_sum = 0.0;
    let mut free = [(0, 0.0); WIDTH];
    let mut free_count = 0;
    for (index, weight) in vertex.joints.into_iter().zip(vertex.weights) {
        if weight <= 0.0 || index == joint {
            continue;
        }
        if locked.get(index) == Some(&true) {
            out.joints[keep] = index;
            out.weights[keep] = weight;
            keep += 1;
            locked_sum += weight;
        } else {
            free[free_count] = (index, weight);
            free_count += 1;
        }
    }

    let available = (1.0_f32 - locked_sum).max(0.0);
    if keep == WIDTH || available <= f32::EPSILON {
        return vertex;
    }
    let mut weight = requested.clamp(0.0, available);
    free[..free_count].sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let rest_count = free_count.min(WIDTH - keep - usize::from(weight > 0.0));
    let rest = &free[..rest_count];
    let sum: f32 = rest.iter().map(|entry| entry.1).sum();
    if sum == 0.0 {
        // 没有可承接的骨骼时保留原权重。指定新归属可转走这份权重。
        if weight == 0.0 {
            return vertex;
        }
        weight = available;
    }
    if weight > 0.0 {
        // 作者身份保留完整索引；绘制和写出时再各自映射到局部关节槽。
        out.joints[keep] = joint;
        out.weights[keep] = weight;
        keep += 1;
    }
    let remaining = available - weight;
    if remaining > 0.0 {
        for &(index, prior) in rest {
            out.joints[keep] = index;
            out.weights[keep] = remaining * (prior / sum);
            keep += 1;
        }
    }
    out
}

#[cfg(test)]
use feathrise_editor_animation_model::data::opposite_name;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_keeps_locked_and_strongest_free_weights_even_above_all_values() {
        let vertex = checked([1, 2, 3, 4], [0.1, 0.2, 0.3, 0.4], 5).unwrap();
        let locks = [false, true, false, false, false];
        assert_eq!(clean(vertex, 0.2, &locks), vertex);
        assert_eq!(clean(vertex, 0.9, &[true; 5]), vertex);
        let cleaned = clean(vertex, 0.9, &locks);
        assert_eq!(cleaned.weight(1), 0.1);
        assert_eq!(cleaned.weight(4), 0.9);
        assert_eq!(clean(cleaned, 1., &locks), cleaned);
        let partial = clean(vertex, 0.25, &locks);
        assert_eq!(partial.weight(1), 0.1);
        assert_eq!(partial.weight(2), 0.);
        assert!((partial.weight(3) / partial.weight(4) - 0.75).abs() < 1e-6);
    }

    #[test]
    fn repeated_reads_preserve_normalized_weights_and_correct_unnormalized_input() {
        let joints = [0, 1, 2, 3];
        // 自动绑骨结果中一组实际权重。再除以浮点总和会导致每次重读改变末位。
        let weights = [0.7540362, 0.12573713, 0.10365102, 0.016575584];
        assert_ne!(weights.iter().sum::<f32>(), 1.0);
        assert_eq!(checked(joints, weights, 4).unwrap().weights, weights);
        let normalized = checked(joints, [2., 1., 1., 0.], 4).unwrap();
        assert_eq!(normalized.weights, [0.5, 0.25, 0.25, 0.0]);
        assert_eq!(checked(joints, normalized.weights, 4), Some(normalized));
        assert_eq!(checked(joints, [1.0 + f32::EPSILON, 0., 0., 0.], 4).unwrap().weights[0], 1.0);
    }

    #[test]
    fn locked_weights_survive_added_influence_and_normalization() {
        let vertex = checked([1, 2, 3, 4], [0.1, 0.2, 0.3, 0.4], 6).unwrap();
        let mut locks = [false; 6];
        locks[1] = true;
        let changed = edit(vertex, 5, 0.5, &locks);
        assert_eq!(changed.weight(1), vertex.weight(1));
        assert_eq!(changed.weight(5), 0.5);
        assert_eq!(changed.weight(2), 0.0);
        assert!((changed.weights.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        assert_eq!(edit(changed, 1, 0.0, &locks), changed);
    }

    #[test]
    fn sole_influence_requires_a_replacement() {
        let vertex = checked([1, 0, 0, 0], [1.0, 0.0, 0.0, 0.0], 3).unwrap();
        assert_eq!(edit(vertex, 1, 0.0, &[false; 3]), vertex);
        assert_eq!(edit(vertex, 2, 1.0, &[false; 3]).weight(2), 1.0);
        assert_eq!(
            opposite_name("mixamorig:LeftForeArm").as_deref(),
            Some("mixamorig:rightforearm")
        );
        assert_eq!(opposite_name("thumb.R").as_deref(), Some("thumb.l"));
    }

    #[test]
    fn author_influences_keep_indices_beyond_u16() {
        let vertex = checked([0; 4], [1.0, 0.0, 0.0, 0.0], 65537).unwrap();
        let locks = vec![false; 65537];
        assert_eq!(edit(vertex, 65536, 0.0, &locks), vertex);
        assert_eq!(edit(vertex, 65536, 0.5, &locks).weight(65536), 0.5);
        let result = edit(vertex, 65535, 0.5, &locks);
        assert_eq!(result.weight(65535), 0.5);
        let mut locked = locks;
        locked[65536] = true;
        assert_eq!(edit(vertex, 65536, 0.5, &locked), vertex);
    }
}
