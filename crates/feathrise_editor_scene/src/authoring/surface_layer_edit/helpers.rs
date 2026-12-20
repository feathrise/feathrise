//! 场景地表的快照提取、历史恢复与选中层权重读取。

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
    target.validate()?; // 在写入任何草稿字段前复核目标两图完整性。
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
