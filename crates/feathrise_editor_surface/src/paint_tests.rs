//! 画布四槽归一化、锁定、覆盖与擦除的纯算法回归。

use super::paint_indexed_weights;

fn writable_surface_layer(_: u32) -> (bool, bool) { (true, false) }

#[test]
fn indexed_surface_paint_keeps_four_weights_exact() {
    let (indices, weights) = paint_indexed_weights([0, 0, 0, 0], [255, 0, 0, 0], 3, 8, false, 0.5, writable_surface_layer);
    assert_eq!(weights.iter().map(|value| *value as u16).sum::<u16>(), 255);
    assert!(
        indices
            .into_iter()
            .zip(weights)
            .any(|(id, weight)| id == 3 && weight > 0)
    );
}

#[test]
fn fifth_material_stably_replaces_the_smallest_local_contributor() {
    let (indices, weights) =
        paint_indexed_weights([8, 2, 5, 1], [100, 80, 60, 15], 7, 10, false, 0.5, writable_surface_layer);
    assert_eq!(weights.iter().map(|value| *value as u16).sum::<u16>(), 255);
    assert!(indices.contains(&7));
    assert!(!indices.contains(&1));
}

#[test]
fn erasing_surface_redistributes_weight_to_existing_layers() {
    let (indices, weights) = paint_indexed_weights([3, 0, 0, 0], [200, 55, 0, 0], 3, 4, true, 0.5, writable_surface_layer);
    let selected = indices
        .iter()
        .zip(weights)
        .find_map(|(id, weight)| (*id == 3).then_some(weight))
        .unwrap_or_default();
    let fallback = indices
        .iter()
        .zip(weights)
        .find_map(|(id, weight)| (*id == 0).then_some(weight))
        .unwrap_or_default();
    assert!(selected < 200);
    assert!(fallback > 55);
}

#[test]
fn painting_surface_preserves_locked_slot_and_uses_only_the_remaining_budget() {
    let (indices, weights) = paint_indexed_weights(
        [8, 2, 5, 1], [100, 80, 60, 15], 7, 10, false, 0.5, |id| (true, id == 1),
    );
    assert_eq!((indices[3], weights[3]), (1, 15));
    assert!(indices.contains(&7));
    assert!(!indices.contains(&5));
    assert_eq!(weights.into_iter().map(u16::from).sum::<u16>(), 255);

    let full = ([8, 2, 5, 1], [100, 80, 60, 15]);
    assert_eq!(paint_indexed_weights(full.0, full.1, 7, 10, false, 1.0, |id| (true, id != 7)), full);
    let one = ([1, 0, 0, 0], [255, 0, 0, 0]);
    assert_eq!(paint_indexed_weights(one.0, one.1, 7, 10, false, 1.0, |id| (true, id == 1)), one);
}

#[test]
fn erasing_surface_preserves_locked_slot_and_refuses_locked_fallback() {
    let state = |id| (true, id == 0);
    let (indices, weights) = paint_indexed_weights([3, 0, 2, 0], [200, 35, 20, 0], 3, 4, true, 0.5, state);
    assert_eq!((indices, weights), ([2, 0, 3, 0], [120, 35, 100, 0]));

    let no_fallback = ([3, 0, 0, 0], [200, 55, 0, 0]);
    assert_eq!(paint_indexed_weights(no_fallback.0, no_fallback.1, 3, 4, true, 1.0, state), no_fallback);
    assert_eq!(paint_indexed_weights(no_fallback.0, no_fallback.1, 0, 4, true, 1.0, state), no_fallback);
}

#[test] // 清空后重新绘制和擦除不得在裸地区自动恢复第一层。
fn empty_surface_brush_uses_selected_layer_and_erase_keeps_blank() {
    assert_eq!(
        paint_indexed_weights([0; 4], [0; 4], 1, 2, true, 1.0, writable_surface_layer),
        ([0; 4], [0; 4])
    ); // 空白擦除无副作用。
    assert_eq!(
        paint_indexed_weights([0; 4], [0; 4], 1, 2, false, 0.0, writable_surface_layer),
        ([0; 4], [0; 4])
    ); // 笔刷边缘零强度保持裸地。
    assert_eq!(
        paint_indexed_weights([0; 4], [0; 4], 1, 2, false, 0.5, writable_surface_layer),
        ([1, 0, 0, 0], [255, 0, 0, 0])
    ); // 首次有效贡献来自所选层。
} // 空画布笔刷回归结束。
