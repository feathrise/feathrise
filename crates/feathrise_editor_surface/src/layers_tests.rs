//! 删除场景局部层时的四槽重映射、空白像素与索引校验。

use super::remap_texel;

#[test] // 删除第一项需要把所有后继层向前压缩。
fn first_layer_deletion_compacts_all_later_indices_and_normalizes() {
    // 地表作者操作在受检输入下执行当前步骤。
    // 原第一层移除后，原第二层成为新保底。
    let (indices, weights) = // 回归检查当前作者定义、像素或生命周期不变量。
        remap_texel([0, 1, 2, 3], [55, 100, 50, 50], 0, 4, &[], Some(0)).expect("四槽输入有效"); // 剩余比例为2:1:1。
    assert_eq!(indices, [0, 1, 2, 0]); // 后继层依次左移，空槽回到合法索引零。
    assert_eq!(weights, [127, 64, 64, 0]); // 最大余数分配严格保持总权重255。
} // 首层删除回归结束。

#[test] // 删除中间层只改变其后的局部索引身份。
fn middle_layer_deletion_preserves_earlier_indices_and_merges_duplicates() {
    // 地表作者操作在受检输入下执行当前步骤。
    // 重复剩余索引先合并再归一化。
    let (indices, weights) = // 回归检查当前作者定义、像素或生命周期不变量。
        remap_texel([0, 2, 3, 3], [51, 51, 51, 102], 2, 4, &[], Some(0)).expect("重复索引按正式四槽语义聚合"); // 原第三层被删除。
    assert_eq!(indices, [0, 2, 0, 0]); // 原零层保持，原三层压缩到二层。
    assert_eq!(weights, [64, 191, 0, 0]); // 剩余51:153按整数守恒归一化为255。
} // 中间层和重复身份回归结束。

#[test] // 被删层独占的像素必须保持合法完整地表。
fn removed_only_texels_fall_back_to_first_remaining_layer() {
    // 地表作者操作在受检输入下执行当前步骤。
    // 删除首层和中间层都遵守删除后的局部零层回退。
    for removed in [0, 2] {
        // 依据完整作者条件选择有限处理分支。
        // 分别覆盖新保底来自原第二层和原第一层。
        assert_eq!(
            // 回归检查当前作者定义、像素或生命周期不变量。
            remap_texel([removed; 4], [100, 75, 80, 0], removed, 4, &[], Some(0)).expect("纯目标像素有效"), // 前置身份和长度检查已保证该测试或作者值存在。
            ([0; 4], [255, 0, 0, 0]) // 回归检查当前作者定义、像素或生命周期不变量。
        ); // 不留下零总权重或失效索引。
    } // 两种删除位置回退回归结束。
} // 纯目标像素回归结束。

#[test] // 清空后重新绘制留下的裸地区不能因删除其他层而被填满。
fn empty_surface_texels_remain_empty_when_other_layers_are_deleted() {
    // 保持无覆盖像素的零权重语义。
    assert_eq!(
        remap_texel([0, 1, 2, 0], [0; 4], 1, 3, &[], Some(0)).expect("合法无覆盖像素"),
        ([0; 4], [0; 4])
    ); // 删除中间层不制造基础层覆盖。
    assert!(remap_texel([0, 9, 0, 0], [0; 4], 1, 3, &[], Some(0)).is_err()); // 原空白像素的坏索引仍需报告。
} // 裸地保持回归结束。

#[test]
fn zero_weight_slot_still_rejects_invalid_layer_index() {
    assert!(remap_texel([0, 1, 9, 0], [255, 0, 0, 0], 1, 3, &[], Some(0)).is_err()); // 零权重槽越界也必须拒绝。
}
