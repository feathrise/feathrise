//! 场景与动画共同识别建模临时表面的来源组件。

use bevy::prelude::*;

/// 原图元保留真实身份，表面组仅提供整体显隐，不代表新的 GLB 节点。
#[derive(Component, Clone, Copy, Debug)]
pub struct NodeSurfaceGroup { pub node: Entity }

/// 候选组同样只属于一个真实节点，使用时还须核对实际父级。
#[derive(Component, Clone, Copy, Debug)]
pub struct NodeSurfaceCandidate { pub node: Entity }

/// 临时图元引用真实原图元，不能把候选冒充另一份 GLB 图元身份。
#[derive(Component)]
pub struct CandidateSource { pub group: Entity, pub original: Entity }
