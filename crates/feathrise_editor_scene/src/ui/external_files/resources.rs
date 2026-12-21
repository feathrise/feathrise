//! 菜单只读取完整的安装快照，检测期间保留上一次结果。

use bevy::prelude::*;

#[derive(Resource, Clone, Default, PartialEq, Eq)]
pub(crate) struct ExternalEditors(pub(super) [bool; 3]);
