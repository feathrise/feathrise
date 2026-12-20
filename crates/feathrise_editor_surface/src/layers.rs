//! 地表作者层的后台写侧物化与受检删层。整份候选完成后再交给场景事务采用。

use feathrise_editor_surface_model::layers::SurfaceAuthoringSnapshot;
use std::sync::Arc;

fn copy_bytes(source: &[u8]) -> Result<Vec<u8>, String> {
    // 地表作者操作在受检输入下执行当前步骤。
    // 仅允许在后台任务或纯测试中调用。
    let mut output = Vec::new(); // 先建立空容器以便显式报告真实分配失败。
    output // 完成当前地表作者事务的受检参数或值转换。
        .try_reserve_exact(source.len()) // 真实分配失败以可见错误返回，旧地表保持完整。
        .map_err(|error| format!("地表后台画布分配失败：{error}"))?; // 不对内容规模设置人为上限。
    output.extend_from_slice(source); // 分配已经成功，复制不会重新分配或阻塞主线程。
    Ok(output) // 返回完整独立写侧。
} // 可失败复制结束。

pub(super) fn materialize_snapshot(
    // 地表作者操作在受检输入下执行当前步骤。
    source: &SurfaceAuthoringSnapshot, // 只读输入保留操作前的完整作者版本。
) -> Result<SurfaceAuthoringSnapshot, String> {
    // 当前受检分支或参数组结束。
    // 两张图完整成功后才交还主世界。
    source.validate()?; // 即使只是复制也不能把损坏配对交给笔刷。
    Ok(SurfaceAuthoringSnapshot {
        // 保持当前地表操作的数据和原子采用边界。
        // 任一分配失败时已完成临时图随错误释放。
        surface: source.surface.clone(), // 元数据语义保持不变。
        weights: Arc::new(copy_bytes(&source.weights)?), // 后台复制权重独立写侧。
        indices: Arc::new(copy_bytes(&source.indices)?), // 后台复制索引独立写侧。
    }) // 同一完成值携带两个唯一Arc。
} // 写侧物化结束。

fn remap_texel(
    indices: [u32; 4],
    weights: [u8; 4],
    removed: u32,
    layer_count: u32,
    layer_states: &[(bool, bool)],
    fallback: Option<u32>,
) -> Result<([u32; 4], [u8; 4]), String> {
    // 零权重槽也须满足正式索引验证契约。
    if indices.iter().any(|index| *index >= layer_count) {
        return Err("地表索引超出删除前的场景层表，已保留原作者源".to_owned());
    }
    if layer_count == 1 || weights == [0; 4] {
        // 删除唯一层或原本没有覆盖时保持裸地。
        return Ok(([0; 4], [0; 4]));
    }

    let compact_index = |index| index - u32::from(index > removed);
    let mut next_indices = [0_u32; 4];
    let mut next_weights = [0_u8; 4];
    let mut available_weight = 255_u32;
    let mut removed_coverage = false;
    for (slot, (index, weight)) in indices.into_iter().zip(weights).enumerate() {
        if weight == 0 {
            continue;
        }
        if index == removed {
            removed_coverage = true;
        } else if layer_states.get(index as usize).is_some_and(|state| state.1) {
            // 锁定的贡献留在原槽，局部索引压缩后仍引用同一作者层。
            next_indices[slot] = compact_index(index);
            next_weights[slot] = weight;
            available_weight = available_weight.saturating_sub(u32::from(weight));
        }
    }
    if available_weight == 0 {
        return Ok((next_indices, next_weights));
    }

    let mut free_slots = (0..4).filter(|&slot| next_weights[slot] == 0);
    let mut candidates = [0_usize; 4];
    let mut contributions = [0_u32; 4];
    let mut count = 0;
    for (slot, (index, weight)) in indices.into_iter().zip(weights).enumerate() {
        if index == removed || weight == 0 || next_weights[slot] != 0 {
            continue;
        }
        let index = compact_index(index);
        let slot = candidates[..count]
            .iter()
            .copied()
            .find(|&slot| next_indices[slot] == index)
            .unwrap_or_else(|| {
                // 每个未锁贡献最多消耗一个未锁槽。重复层归入首次分配的槽。
                let slot = free_slots.next().expect("未锁贡献有可用槽位");
                next_indices[slot] = index;
                candidates[count] = slot;
                count += 1;
                slot
            });
        contributions[slot] += u32::from(weight);
    }
    let total = contributions.iter().sum::<u32>();
    if total == 0 {
        // 有可写回落时补齐被删覆盖，否则保留锁定贡献，纯目标纹素成为裸地。
        if removed_coverage && let (Some(index), Some(slot)) = (fallback, free_slots.next()) {
            next_indices[slot] = index;
            next_weights[slot] = available_weight as u8;
        }
        return Ok((next_indices, next_weights));
    }

    // 仍用最大余数法，只把锁定位剩余的权重预算分配给可写候选。
    let candidates = &candidates[..count];
    let mut remainders = [0_u32; 4];
    let mut assigned = 0_u32;
    for &slot in candidates {
        let scaled = contributions[slot] * available_weight;
        next_weights[slot] = (scaled / total) as u8;
        remainders[slot] = scaled % total;
        assigned += u32::from(next_weights[slot]);
    }
    for _ in assigned..available_weight {
        let winner = candidates
            .iter()
            .copied()
            .max_by_key(|&slot| (remainders[slot], std::cmp::Reverse(slot)))
            .expect("非零总量至少有一个贡献");
        next_weights[winner] += 1;
        remainders[winner] = 0;
    }
    Ok((next_indices, next_weights))
}

pub(super) fn remove_layer(
    // 地表作者操作在受检输入下执行当前步骤。
    source: &SurfaceAuthoringSnapshot, // 只读输入保留操作前的完整作者版本。
    index: usize,                      // 冻结场景局部层位置，防止删除或绘制其他作者层。
    layer_state: &dyn Fn(&str) -> (bool, bool),
) -> Result<SurfaceAuthoringSnapshot, String> {
    // 当前受检分支或参数组结束。
    // 整图算法只由AsyncComputeTaskPool调用。
    let texels = source.validate()?; // 先确认整图配对与可表达长度。
    if index >= source.surface.layers.len() {
        // 依据完整作者条件选择有限处理分支。
        // 外部直接调用也复核原局部索引。
        return Err("待删除的地表作者层已失效，请重新选择".to_owned()); // 不允许越界删除其他层。
    } // 目标范围校验结束。
    let layer_count = u32::try_from(source.surface.layers.len()) // 保持当前地表操作的数据和原子采用边界。
        .map_err(|_| "地表层数量超出u32索引范围".to_owned())?; // 正式索引格式的真实能力门。
    // 在后台按旧局部索引解析一次锁定状态，纹素循环无需查询清单或扫描层表。
    let layer_states: Vec<_> = source.surface.layers.iter()
        .map(|layer| layer_state(&layer.id))
        .collect();
    let fallback = layer_states.iter().enumerate()
        .position(|(candidate, state)| candidate != index && *state == (true, false))
        .map(|candidate| (candidate - usize::from(candidate > index)) as u32);
    let mut after = materialize_snapshot(source)?; // 后台复制独立结果，两图失败时不会污染输入。
    after.surface.layers.remove(index); // 删除定义并压缩其后所有场景局部下标。
    let output_weights = Arc::get_mut(&mut after.weights).expect("后台结果尚未共享"); // 唯一Arc取写侧，不触发任何隐式复制。
    let output_indices = Arc::get_mut(&mut after.indices).expect("后台结果尚未共享"); // 索引写侧与权重同生命周期。
    for texel in 0..texels {
        // 依据完整作者条件选择有限处理分支。
        // 完整像素扫描严格留在唯一后台CPU任务中。
        let weight_start = texel * 4; // 已校验乘法范围，按RGBA8定位。
        let index_start = texel * 16; // 已校验乘法范围，按RGBA32定位。
        let weights = source.weights[weight_start..weight_start + 4] // 保持当前地表操作的数据和原子采用边界。
            .try_into() // 将已经验证长度的源片段转为固定四槽值。
            .expect("完整四字节权重"); // 读取输入原始权重。
        let indices = std::array::from_fn(|slot| {
            // 保持当前地表操作的数据和原子采用边界。
            u32::from_le_bytes(
                // 完成当前地表作者事务的受检参数或值转换。
                source.indices[index_start + slot * 4..index_start + slot * 4 + 4] // 完成当前地表作者事务的受检参数或值转换。
                    .try_into() // 将已经验证长度的源片段转为固定四槽值。
                    .expect("完整四字节索引"), // 前置身份和长度检查已保证该测试或作者值存在。
            ) // 当前受检分支或参数组结束。
        }); // 按文件约定小端解析四槽。
        let (indices, weights) = remap_texel(
            indices, weights, index as u32, layer_count, &layer_states, fallback,
        )?;
        output_weights[weight_start..weight_start + 4].copy_from_slice(&weights); // 只写后台完整候选权重。
        for (slot, index) in indices.into_iter().enumerate() {
            // 依据完整作者条件选择有限处理分支。
            // 对应四槽按同一顺序重新编码。
            output_indices[index_start + slot * 4..index_start + slot * 4 + 4] // 读取或传递同版本小端RGBA32局部索引源。
                .copy_from_slice(&index.to_le_bytes()); // 输出继续使用场景局部u32索引。
        } // 当前像素索引写入结束。
    } // 整图重映射完成。
    Ok(after) // 完整定义与两图全部成功后返回候选。
} // 删除候选生成结束。

#[cfg(test)]
#[path = "layers_tests.rs"]
mod tests;
