//! 四种视图着色与仅作用于当前视图的显示操作。

pub use feathrise_editor_core::viewport::{ShadingMode, ViewportShading};

#[derive(Clone, Copy)]
pub enum ShadingAction {
    Mode(ShadingMode),
    Menu,
    Xray,
    Cavity,
    Normals,
    Studio,
    Background,
}
