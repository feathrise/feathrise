//! 每份场景会话拥有两条方向相反的命令序列。文件级文档不进入这里。
mod stack;
use bevy::prelude::Resource;
use feathrise_scene_content::ScenePortalRecord;
pub use stack::{HistoryEntry, HistoryStack};
use std::collections::BTreeSet;

/// 一次笔划内单个高度样本的前后值。
#[derive(Clone, Debug)]
pub struct HeightChange {
    pub index: usize, // GLB原顶点顺序下标。
    pub before: f32,  // 笔划首次触及时的世界Y。
    pub after: f32,   // 笔划完成后的世界Y。
}

/// R8或RGBA8作者源中一个字节的局部可撤销差分。
#[derive(Clone)]
pub struct ByteChange {
    pub index: usize, // 作者源连续字节下标。
    pub before: u8,   // 操作前值。
    pub after: u8,    // 操作后值。
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HistoryUsage {
    pub commands: usize,    // 所有会改变水表现的作者命令总数。
    pub samples: usize,     // WaterStroke两类局部差分样本数。
    pub mask_bytes: usize,  // WaterLayersChanged中按Arc指针去重后的Vec容量。
    pub asset_bytes: usize, // 完整SceneWaterAsset及其字符串/Vec堆容量估算。
}

/// 按所有权身份合并同一版本的重复引用，只读容量，避免遍历像素和顶点。
#[derive(Default)]
pub struct HistoryCharge {
    pub usage: HistoryUsage,
    pub seen_masks: BTreeSet<usize>,
    pub seen_terrain: BTreeSet<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayAction {
    Wait,
    Cancel,
    WaitWithStatus(&'static str),
    Ready,
}

/// 传送点身份和显示名随同一条命令恢复，作者预览仍归当前场景所有。
#[derive(Clone)]
pub enum PortalChange {
    Added(ScenePortalRecord), // 新增点始终追加，撤销时可O(1)移除末项。
    /// 删除已有源点时保存原数组位置及预览所有权，保证撤销恢复精确顺序和画面。
    Removed {
        index: usize,              // 删除前在当前场景传送数组中的稳定位置。
        record: ScenePortalRecord, // 完整作者记录供撤销原样插回。
        had_author_preview: bool,  // 仅未保存新增点需要在撤销时重建作者预览。
    },
    /// 作者传送点名称按稳定ID保存前后值，默认命名状态与文字必须原子撤销。
    LabelChanged {
        portal_id: String,       // 当前场景内稳定ID，名称重名不参与定位。
        before_label: String,    // 修改前保存的作者名称或默认快照。
        before_customized: bool, // 修改前是否仍采用自动“前往目标场景”命名。
        after_label: String,     // 修改后已去除首尾空白的作者名称。
        after_customized: bool,  // 显式应用名称后固定为true。
    },
}

pub enum PortalUpdate<'a> {
    Removed {
        id: &'a str,
        preview: bool,
    },
    Restored {
        record: &'a ScenePortalRecord,
        preview: bool,
    },
    Renamed(&'a ScenePortalRecord),
}

#[derive(Clone, Copy, Resource)]
pub struct SceneHistory {
    pub portal: for<'a> fn(
        &'a mut Vec<ScenePortalRecord>,
        &'a PortalChange,
        bool,
    ) -> Result<PortalUpdate<'a>, String>,
    pub prune: fn(usize, &dyn Fn(usize, &mut HistoryCharge)) -> usize,
    pub admit: fn(bool, bool, bool, bool) -> ReplayAction,
    pub water_stroke:
        fn(&mut [u8], Option<&mut [[f32; 3]]>, &[ByteChange], &[HeightChange], bool) -> bool,
    pub merge:
        fn(usize, &mut dyn Iterator<Item = Option<u64>>, &[(u64, usize)]) -> Vec<(usize, usize)>,
}
