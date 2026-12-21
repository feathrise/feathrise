//! 场景局部历史只持有全局命令的位置，全局命令本身只保留一份。
use std::collections::BTreeMap;

/// 相同位置稳定排序，切走后在其他场景新增的全局命令排在末尾。
pub(super) fn merge(
    local_len: usize,
    ids: &mut dyn Iterator<Item = Option<u64>>,
    order: &[(u64, usize)],
) -> Vec<(usize, usize)> {
    let positions: BTreeMap<_, _> = order.iter().copied().collect();
    let mut slots: Vec<_> = ids
        .enumerate()
        .map(|(index, id)| {
            let slot = id
                .and_then(|key| positions.get(&key).copied())
                .unwrap_or(local_len)
                .min(local_len);
            (slot, index)
        })
        .collect();
    slots.sort_by_key(|&(position, _)| position);
    slots
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_order_survives_local_pruning_and_newer_entries_append() {
        let mut ids = [Some(3), Some(4), Some(6), Some(9)].into_iter();
        assert_eq!(
            merge(2, &mut ids, &[(3, 1), (4, 1), (6, 3)]),
            [(1, 0), (1, 1), (2, 2), (2, 3)]
        );
    }
}
