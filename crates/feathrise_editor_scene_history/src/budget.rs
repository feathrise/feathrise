//! 从最新命令向前累计。第一笔超限命令及之前的全部命令必须一起退役。
use feathrise_editor_scene_model::history::HistoryCharge;

const MAX_RETAINED_WATER_UNDO_SAMPLES: usize = 262_144 * 4; // 最多保留四笔满预算R8/GLB顶点局部差分。
const MAX_RETAINED_WATER_MASK_SNAPSHOT_BYTES: usize = 160 * 1024 * 1024; // 八张4096² R8结构快照及一代写侧仍有明确硬上限。
const MAX_RETAINED_WATER_ASSET_BYTES: usize = 128 * 1024 * 1024; // 完整水网前后快照合计堆内存硬上限。
pub const MAX_RETAINED_WATER_COMMANDS: usize = 256; // 小型水位/参数命令也不得无界增长。

pub(super) fn prune(len: usize, charge: &dyn Fn(usize, &mut HistoryCharge)) -> usize {
    prefix(len, MAX_RETAINED_WATER_MASK_SNAPSHOT_BYTES, charge)
}

pub fn prefix(len: usize, mask_budget: usize, charge: &dyn Fn(usize, &mut HistoryCharge)) -> usize {
    let mut cost = HistoryCharge::default();
    for index in (0..len).rev() {
        charge(index, &mut cost);
        let usage = cost.usage;
        if usage.samples > MAX_RETAINED_WATER_UNDO_SAMPLES
            || usage.mask_bytes > mask_budget
            || usage.asset_bytes > MAX_RETAINED_WATER_ASSET_BYTES
            || usage.commands > MAX_RETAINED_WATER_COMMANDS
        {
            // 单笔快照可以大于缓存预算，仍须保留最新一笔的完整前后版本。
            return (index + 1).min(len - 1);
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eviction_visits_the_retained_suffix_once_and_keeps_an_oversized_last_command() {
        let prefix_len = prefix(100, 8, &|index, cost| {
            assert!(index >= 96);
            if index != 97 {
                cost.usage.mask_bytes += 4;
            }
        });
        assert_eq!(prefix_len, 97);
        assert_eq!(prefix(3, 8, &|_, cost| cost.usage.mask_bytes += 9), 2);
        assert_eq!(prefix(0, 0, &|_, _| unreachable!()), 0);
    }
}
