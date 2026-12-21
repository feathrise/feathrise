//! 独立积水画笔只持有本次已受理的落点参数，不引用场景草稿。
use bevy::prelude::Vec3;

#[derive(Clone, Copy)] // 最多只合并一个尾样本，形成固定背压。
pub struct PuddleSample {
    // 已经在视口中确认的落点与参数。
    pub world: Vec3, // 米制地形命中。
    pub radius: f32, // 公共笔刷半径。
    pub amount: f32, // 按真实时间累计的强度。
    pub erase: bool, // Shift明确擦除到零。
} // 结束采样参数。
