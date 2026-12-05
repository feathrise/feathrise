//! 地表删层的受检四槽重映射、可失败整图分配和原子历史恢复。

use super::super::resources::EditorSceneDraft; // 纯助手只修改已经独占借用的作者草稿。
use super::types::{SurfaceAuthoringChange, SurfaceAuthoringSnapshot}; // 引入地表作者层事务所需类型和纯助手。
use feathrise_scene_content::SceneSurfaceAsset; // 正式资产未实现PartialEq，按全部作者字段显式比较。
use std::sync::Arc; // 历史恢复只换共享句柄，不在帧内遍历像素。 // 定义与两张作者图始终保持一套。

pub(super) fn definitions_match(left: &SceneSurfaceAsset, right: &SceneSurfaceAsset) -> bool {
    // 地表作者操作在受检输入下执行当前步骤。
    // 仅在提交或历史操作时比较完整小型元数据，不进入稳定帧。
    left.schema_version == right.schema_version // 地表作者格式版本必须保持一致。
        && left.scene_id == right.scene_id // 稳定场景身份必须与当前草稿一致。
        && left.weight_source_path == right.weight_source_path // 作者源和派生路径共同构成完整地表定义。
        && left.weight_texture_path == right.weight_texture_path // 作者源和派生路径共同构成完整地表定义。
        && left.index_source_path == right.index_source_path // 作者源和派生路径共同构成完整地表定义。
        && left.index_texture_path == right.index_texture_path // 作者源和派生路径共同构成完整地表定义。
        && left.resolution == right.resolution // 依据完整作者条件选择有限处理分支。
        && left.layers == right.layers // 路径、分辨率和全部局部层顺序共同组成同一作者定义。
} // 完整地表定义比较结束。

pub(super) fn snapshot(draft: &EditorSceneDraft) -> Result<SurfaceAuthoringSnapshot, String> {
    // 地表作者操作在受检输入下执行当前步骤。
    // 启动帧仅复制定义与Arc句柄。
    Ok(SurfaceAuthoringSnapshot {
        // 保持当前地表操作的数据和原子采用边界。
        // 缺任一作者源就拒绝启动，不临时猜测空白画布。
        surface: draft // 保持当前地表操作的数据和原子采用边界。
            .surface // 地表局部层表是唯一作者索引依据。
            .clone() // 小型定义或Arc句柄复制不遍历整图像素。
            .ok_or_else(|| "当前场景没有地表作者层".to_owned())?, // 保留完整局部层顺序。
        weights: draft // 读取或传递同版本RGBA8权重作者源。
            .surface_weights // 读取或传递同版本RGBA8权重作者源。
            .clone() // 小型定义或Arc句柄复制不遍历整图像素。
            .ok_or_else(|| "当前场景缺少地表权重作者源".to_owned())?, // 浅克隆RGBA8。
        indices: draft // 读取或传递同版本小端RGBA32局部索引源。
            .surface_indices // 读取或传递同版本小端RGBA32局部索引源。
            .clone() // 小型定义或Arc句柄复制不遍历整图像素。
            .ok_or_else(|| "当前场景缺少地表索引作者源".to_owned())?, // 浅克隆RGBA32。
    }) // 所有输入同时存在才返回快照。
} // 输入冻结结束。

pub(super) fn validate_snapshot(value: &SurfaceAuthoringSnapshot) -> Result<usize, String> {
    // 地表作者操作在受检输入下执行当前步骤。
    // 这里只做固定次数长度与整数检查。
    let [width, height] = value.surface.resolution; // 索引和权重必须共享分辨率。
    let texels = (width as usize) // 保持当前地表操作的数据和原子采用边界。
        .checked_mul(height as usize) // 先验证尺寸乘法可表达，再使用字节或像素数量。
        .filter(|count| *count > 0) // 只继续处理存在且身份仍匹配的作者值。
        .ok_or_else(|| "地表分辨率为空或超出平台范围".to_owned())?; // 防止空图和乘法溢出。
    let weight_bytes = texels // 保持当前地表操作的数据和原子采用边界。
        .checked_mul(4) // 先验证尺寸乘法可表达，再使用字节或像素数量。
        .ok_or_else(|| "地表权重字节数超出平台范围".to_owned())?; // RGBA8每像素四字节。
    let index_bytes = texels // 保持当前地表操作的数据和原子采用边界。
        .checked_mul(16) // 先验证尺寸乘法可表达，再使用字节或像素数量。
        .ok_or_else(|| "地表索引字节数超出平台范围".to_owned())?; // RGBA32每像素十六字节。
    if value.weights.len() != weight_bytes // 空作者层表合法，仍要求两张画布完整配对。
        || value.indices.len() != index_bytes
    // 依据完整作者条件选择有限处理分支。
    {
        // 满足上述完整条件后才进入当前分支。
        // 完整配对是所有事务的前置条件。
        return Err("地表要求尺寸一致的完整索引/权重作者源".to_owned()); // 空层仍保留画布供撤销和重新绘制。
    } // 配对长度校验结束。
    Ok(texels) // 后台像素循环使用已经受检的总数。
} // 快照基础校验结束。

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
    validate_snapshot(source)?; // 即使只是复制也不能把损坏配对交给笔刷。
    Ok(SurfaceAuthoringSnapshot {
        // 保持当前地表操作的数据和原子采用边界。
        // 任一分配失败时已完成临时图随错误释放。
        surface: source.surface.clone(), // 元数据语义保持不变。
        weights: Arc::new(copy_bytes(&source.weights)?), // 后台复制权重独立写侧。
        indices: Arc::new(copy_bytes(&source.indices)?), // 后台复制索引独立写侧。
    }) // 同一完成值携带两个唯一Arc。
} // 写侧物化结束。

pub(super) fn remap_texel(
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
    layer_state: impl Fn(&str) -> (bool, bool),
) -> Result<SurfaceAuthoringSnapshot, String> {
    // 当前受检分支或参数组结束。
    // 整图算法只由AsyncComputeTaskPool调用。
    let texels = validate_snapshot(source)?; // 先确认整图配对与可表达长度。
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

pub(super) fn install_snapshot(draft: &mut EditorSceneDraft, snapshot: &SurfaceAuthoringSnapshot) {
    // 地表作者操作在受检输入下执行当前步骤。
    // 调用前必须完成全部校验。
    draft.surface = Some(snapshot.surface.clone()); // 恢复精确层顺序和所有元数据。
    draft.surface_weights = Some(Arc::clone(&snapshot.weights)); // 无整图复制地恢复精确RGBA8字节。
    draft.surface_indices = Some(Arc::clone(&snapshot.indices)); // 同一系统边界恢复精确RGBA32字节。
} // 原子快照安装结束。

pub(crate) fn apply_surface_authoring_change(
    // 地表作者操作在受检输入下执行当前步骤。
    draft: &mut EditorSceneDraft, // 完成当前地表作者事务的受检参数或值转换。
    change: &SurfaceAuthoringChange, // 完成当前地表作者事务的受检参数或值转换。
    undoing: bool,              // 完成当前地表作者事务的受检参数或值转换。
) -> Result<(), String> {
    // 当前受检分支或参数组结束。
    // 统一撤销系统调用，不单独修改历史栈。
    let (expected, target) = if undoing {
        // 保持当前地表操作的数据和原子采用边界。
        (&change.after, &change.before) // 完成当前地表作者事务的受检参数或值转换。
    } else {
        // 当前受检分支或参数组结束。
        (&change.before, &change.after) // 完成当前地表作者事务的受检参数或值转换。
    }; // 两个方向使用同一对完整作者快照。
    validate_snapshot(target)?; // 在写入任何草稿字段前复核目标两图完整性。
    if draft.scene_id != target.surface.scene_id // 稳定场景身份必须与当前草稿一致。
        || !draft // 依据完整作者条件选择有限处理分支。
            .surface // 地表局部层表是唯一作者索引依据。
            .as_ref() // 只读借用当前完整作者值。
            .is_some_and(|surface| definitions_match(surface, &expected.surface)) // 只继续处理存在且身份仍匹配的作者值。
        || draft.surface_weights.as_ref().map(|pixels| pixels.len()) != Some(expected.weights.len()) // 读取或传递同版本RGBA8权重作者源。
        || draft.surface_indices.as_ref().map(|pixels| pixels.len()) != Some(expected.indices.len())
    // 读取或传递同版本小端RGBA32局部索引源。
    {
        // 满足上述完整条件后才进入当前分支。
        // LIFO历史已保证像素来源，固定长度门避免帧内扫描整图。
        return Err("地表删除历史的场景、层表或画布尺寸已失效，未修改作者源".to_owned()); // 任一身份错误保持完整原版本。
    } // 历史来源校验结束。
    install_snapshot(draft, target); // 定义、索引和权重同次采用。
    draft.surface_dirty = true; // 统一保存继续写作者两图与配对KTX2。
    Ok(()) // 后续由既有撤销入口统一推进作者和地表修订。
} // 原子历史恢复结束。
/// 读取一个局部作者层的权重。相同材质可以来自不同作者层，形状只由选中的局部索引决定。
pub(crate) fn surface_layer_weights<'a>(
    indices: &'a [u8], weights: &'a [u8], resolution: [u32; 2], selected: usize,
) -> Result<impl Iterator<Item = u8> + 'a, String> {
    let count = (resolution[0] as usize).checked_mul(resolution[1] as usize)
        .ok_or("地表尺寸溢出")?;
    if count == 0 || count.checked_mul(16) != Some(indices.len())
        || count.checked_mul(4) != Some(weights.len())
    {
        return Err("地表索引和权重尺寸不匹配".into());
    }
    let selected = u32::try_from(selected).map_err(|_| "作者层索引溢出")?;
    Ok(indices.chunks_exact(16).zip(weights.chunks_exact(4)).map(move |(indices, weights)| {
        indices.chunks_exact(4).zip(weights).fold(0u8, |weight, (index, &value)| {
            if u32::from_le_bytes(index.try_into().expect("四槽索引每槽四字节")) == selected {
                weight.saturating_add(value) // 兼容旧源中同一作者层占用多个槽的像素。
            } else {
                weight
            }
        })
    }))
}
