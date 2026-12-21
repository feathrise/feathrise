//! 工程根和已登记资产根共用固定栏。来源在扫描前完成绑定，打开请求等采用后再路由。
pub mod components;
pub mod resources;
pub mod types;

use bevy::prelude::*;

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProjectBrowserTaskSet;

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProjectSourceBound;

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProjectRows;
