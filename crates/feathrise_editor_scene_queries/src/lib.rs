//! 真实地面、拾取与预览的共享输入。只读快照和操作签名供执行插件共用，不安装第二套系统。
//! 文档、选择身份与工具状态由 scene_model 持有，它不依赖本库或场景运行插件。

pub mod terrain_ground;
pub mod terrain;
pub mod grounding;
pub mod snapping;
pub mod layer_query;
pub mod subscenes;
pub mod volume_sculpt;
pub mod boundary;
pub mod scope;
pub mod vegetation;
pub mod water;

#[cfg(test)]
mod tests;
