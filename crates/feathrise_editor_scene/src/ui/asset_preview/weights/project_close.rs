//! 权重必须先进入模型文档历史，工程保存再沿原 GLB 保存事务执行。

use super::resources::WeightEditor;
use crate::standalone::project_close::types::{ProjectCloseSnapshot, SaveItem};
use bevy::prelude::*;

pub(crate) fn collect(
    world: &World,
    snapshot: &mut ProjectCloseSnapshot,
    _items: &mut Vec<SaveItem>,
) {
    let Some(state) = world.get_resource::<WeightEditor>() else {
        return;
    };
    if state.busy() {
        snapshot.pending("正在将蒙皮笔画写入模型文档历史");
    } else if state.dirty() {
        snapshot.blocked("蒙皮草稿尚未进入模型文档，请返回权重工具处理后再关闭工程");
    }
}
