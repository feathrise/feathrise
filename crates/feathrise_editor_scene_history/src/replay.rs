//! 等待正在提交的笔划，文件保存期间取消请求，避免修改已经冻结的草稿。
use feathrise_editor_scene_model::history::{ByteChange, HeightChange, ReplayAction};

pub(super) fn admit(pending: bool, saving: bool, surface: bool, water: bool) -> ReplayAction {
    if pending {
        ReplayAction::Wait
    } else if saving {
        ReplayAction::Cancel
    } else if surface {
        ReplayAction::WaitWithStatus("当前地表作者操作正在后台完成；收口后会自动继续撤销/重做")
    } else if water {
        ReplayAction::WaitWithStatus("当前水笔刷段正在等待作者源并收口；完成后会自动继续撤销/重做")
    } else {
        ReplayAction::Ready
    }
}

/// 在确认全部下标与GLB顶点存在后一次恢复河水复合笔划，避免撤销过程只成功一半。
pub fn apply_water_stroke_diffs(
    mask: &mut [u8],                        // 当前稳定层R8作者源。
    mut positions: Option<&mut [[f32; 3]]>, // 纯Shift命令允许没有地形顶点差分。
    mask_changes: &[ByteChange],            // R8局部前后值。
    height_changes: &[HeightChange],        // GLB顶点Y局部前后值。
    undoing: bool,                          // true取before，false取after。
) -> bool {
    let mask_indices_valid = mask_changes.iter().all(|change| change.index < mask.len()); // 先验证全部R8下标再写任何值。
    let height_indices_valid = if height_changes.is_empty() {
        true // Shift擦除命令没有GLB地形依赖。
    } else {
        positions.as_deref().is_some_and(|values| {
            height_changes
                .iter()
                .all(|change| change.index < values.len()) // GLB顶点必须存在且全部下标有效。
        })
    };
    if !mask_indices_valid || !height_indices_valid {
        return false; // 任一侧无效时两份作者源都保持命令应用前状态。
    }
    for change in mask_changes {
        mask[change.index] = if undoing {
            change.before // 撤销恢复本笔开始前R8。
        } else {
            change.after // 重做恢复本笔完成后R8。
        };
    }
    if let Some(values) = positions.as_deref_mut() {
        for change in height_changes {
            values[change.index][1] = if undoing {
                change.before // 撤销恢复本笔开始前世界Y。
            } else {
                change.after // 重做恢复本笔完成后世界Y。
            };
        }
    }
    true // 两份差分已经作为一个内存操作完整采用。
}
