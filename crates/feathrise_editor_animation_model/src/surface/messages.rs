//! 表面层级变化的定向通知，供既有材质和显隐流程增量更新。

use bevy::prelude::*;

#[derive(Message, Clone, Copy)]
pub enum SurfaceChange {
    /// 原图元在节点和原表面组之间移动；接收方按当前归属定向更新。
    Primitive(Entity),
    /// 一个候选图元已完整创建，接收方复核其当前来源后采用。
    Candidate(Entity),
}
