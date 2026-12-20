//! 地表四槽索引和权重的局部刷印。只修改借入的写侧和首次触及字节记录。

use feathrise_editor_surface_model::layers::{SurfaceBrush, surface_source_layer_state};

fn normalize_four_weights(values: [f32; 4], budget: u8) -> [u8; 4] {
    let positive = values.map(|value| value.max(0.0));
    let total = positive.iter().sum::<f32>();
    if !total.is_finite() || total <= f32::EPSILON {
        return [budget, 0, 0, 0];
    }
    let mut output = [0u8; 4];
    let mut fractions = [0.0f32; 4];
    let mut assigned = 0u16;
    for index in 0..4 {
        let exact = positive[index] / total * f32::from(budget);
        output[index] = exact.floor().clamp(0.0, f32::from(budget)) as u8;
        fractions[index] = exact - output[index] as f32;
        assigned += output[index] as u16;
    }
    for _ in assigned..u16::from(budget) {
        let winner = fractions
            .iter()
            .enumerate()
            .max_by(|(left_index, left), (right_index, right)| {
                left.total_cmp(right)
                    .then_with(|| right_index.cmp(left_index))
            })
            .map(|(index, _)| index)
            .unwrap_or(0);
        output[winner] = output[winner].saturating_add(1);
        fractions[winner] = -1.0;
    }
    output
}

/// 把一个纹素的四槽候选规范化、编辑并重新选出贡献最高的四层。
///
/// 【功能设计】场景可以登记任意数量的层，但单个纹素只携带实际可见的四个局部索引；
/// 新刷入第五种材质时稳定淘汰最低贡献者，因此 GPU 成本不随预设库或场景层数增长。
/// 已锁槽保留原索引和原权重，只有余下位置和权重可参与混合及淘汰。
fn paint_indexed_weights(
    current_indices: [u32; 4],
    current_weights: [u8; 4],
    layer: u32,
    layer_count: u32,
    erase: bool,
    amount: f32,
    layer_state: impl Fn(u32) -> (bool, bool),
) -> ([u32; 4], [u8; 4]) {
    if amount <= 0.0 || layer >= layer_count || layer_state(layer) != (true, false) {
        return (current_indices, current_weights);
    }
    let mut entries = [(0_u32, 0.0_f32); 5];
    let mut entry_count = 0usize;
    let mut indices = [0; 4];
    let mut weights = [0; 4];
    let mut budget = 255_u8;
    let mut free_slots = 4;
    for (slot, (id, weight)) in current_indices.into_iter().zip(current_weights).enumerate() {
        if id >= layer_count || weight == 0 {
            continue;
        }
        if id != layer && layer_state(id).1 {
            indices[slot] = id;
            weights[slot] = weight;
            budget = budget.saturating_sub(weight);
            free_slots -= 1;
            continue;
        }
        if let Some((_, value)) = entries[..entry_count]
            .iter_mut()
            .find(|(candidate, _)| *candidate == id)
        {
            *value += f32::from(weight); // 损坏或旧Mip中的重复索引先聚合为唯一候选。
        } else {
            entries[entry_count] = (id, f32::from(weight));
            entry_count += 1;
        }
    }
    if budget == 0 || free_slots == 0 {
        return (current_indices, current_weights);
    }
    let available = f32::from(budget);
    if entry_count == 0 {
        if erase { return (current_indices, current_weights); }
        entries[0] = (layer, available); // 没有可写贡献时，仅给当前选择的层分配权重余额。
        entry_count = 1;
    }
    let total = entries[..entry_count]
        .iter()
        .map(|(_, value)| *value)
        .sum::<f32>();
    for (_, value) in &mut entries[..entry_count] {
        *value = *value / total * available;
    }

    let amount = amount.clamp(0.0, 1.0);
    let selected = entries[..entry_count]
        .iter()
        .position(|(candidate, _)| *candidate == layer);
    if erase {
        let Some(selected) = selected else { return (current_indices, current_weights); };
        let old = entries[selected].1;
        let next = old * (1.0 - amount);
        let other_total = available - old;
        if other_total > f32::EPSILON {
            let scale = (available - next) / other_total;
            for (index, (_, value)) in entries[..entry_count].iter_mut().enumerate() {
                if index != selected {
                    *value *= scale;
                }
            }
        } else {
            let fallback = u32::from(layer == 0);
            // 原优先回落层不可写时保留像素，避免锁层吸收权重或制造非归一化纹素。
            if fallback >= layer_count || layer_state(fallback) != (true, false) {
                return (current_indices, current_weights);
            }
            entries[entry_count] = (fallback, available - next);
            entry_count += 1;
        }
        entries[selected].1 = next;
    } else {
        let selected = selected.unwrap_or_else(|| {
            entries[entry_count] = (layer, 0.0);
            entry_count += 1;
            entry_count - 1
        });
        let old = entries[selected].1;
        let next = old + (available - old) * amount;
        let other_total = (available - old).max(0.0);
        let scale = if other_total <= f32::EPSILON {
            0.0
        } else {
            (available - next) / other_total
        };
        for (index, (_, value)) in entries[..entry_count].iter_mut().enumerate() {
            if index != selected {
                *value *= scale;
            }
        }
        entries[selected].1 = next;
    }

    entries[..entry_count].sort_by(|(left_id, left), (right_id, right)| {
        right.total_cmp(left).then_with(|| left_id.cmp(right_id)) // 同权重按局部ID稳定选择，保存和撤销结果可复现。
    });
    let retained = &entries[..entry_count.min(free_slots)];
    let mut values = [0.0_f32; 4];
    for (slot, (_, value)) in retained.iter().enumerate() {
        values[slot] = *value;
    }
    let mut writable = retained.iter().zip(normalize_four_weights(values, budget));
    for (slot, current) in weights.iter_mut().enumerate() {
        if *current == 0 && let Some((&(id, _), weight)) = writable.next() {
            indices[slot] = id;
            *current = weight;
        }
    }
    (indices, weights)
}

pub(super) fn paint_surface_neighborhood(input: SurfaceBrush<'_>) -> Result<bool, String> {
    let SurfaceBrush { bounds, radius, layer, erase, amount, surface, manifest, owner,
        indices, weights, before_indices, before_weights } = input;
    let resolution = surface.resolution;
    let layer_count = u32::try_from(surface.layers.len()).map_err(|_| "地表层数量超出u32索引范围")?;
    // 只查询笔刷触及的层。闭包在实现库内静态分派，不为每个纹素调用插件接口。
    let layer_state = |index: u32| surface_source_layer_state(manifest, owner, &surface.layers[index as usize].id);
    let mut changed = false;
    for z in bounds.min_z..=bounds.max_z {
        for x in bounds.min_x..=bounds.max_x {
            let dx = (x as f32 - bounds.center_x) * bounds.step_x;
            let dz = (z as f32 - bounds.center_z) * bounds.step_z;
            let distance = (dx * dx + dz * dz).sqrt();
            if distance > radius {
                continue;
            }
            let texel = (z as u32 * resolution[0] + x as u32) as usize;
            let weight_offset = texel * 4;
            let index_offset = texel * 16;
            if weight_offset + 4 > weights.len() || index_offset + 16 > indices.len() {
                return Ok(changed); // 损坏缓冲不越界；加载预检会给出可操作错误。
            }
            let current_weights = weights[weight_offset..weight_offset + 4]
                .try_into()
                .expect("已验证四字节权重切片");
            let current_indices = std::array::from_fn(|slot| {
                let start = index_offset + slot * 4;
                u32::from_le_bytes(
                    indices[start..start + 4]
                        .try_into()
                        .expect("已验证四字节索引切片"),
                )
            });
            let falloff = 1.0 - distance / radius;
            let (next_indices, next_weights) = paint_indexed_weights(
                current_indices,
                current_weights,
                layer,
                layer_count,
                erase,
                amount * falloff,
                &layer_state,
            );
            for (channel, next_value) in next_weights.into_iter().enumerate() {
                let index = weight_offset + channel;
                if weights[index] != next_value {
                    before_weights.entry(index).or_insert(weights[index]);
                    weights[index] = next_value;
                    changed = true;
                }
            }
            for (slot, next_index) in next_indices.into_iter().enumerate() {
                for (byte, next_value) in next_index.to_le_bytes().into_iter().enumerate() {
                    let index = index_offset + slot * 4 + byte;
                    if indices[index] != next_value {
                        before_indices.entry(index).or_insert(indices[index]);
                        indices[index] = next_value;
                        changed = true;
                    }
                }
            }
        }
    }
    Ok(changed)
}

#[cfg(test)]
#[path = "paint_tests.rs"]
mod tests;
