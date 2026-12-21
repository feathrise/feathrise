//! 共用一份选择插件，场景只提供已核验的相机、地面和作者工具上下文。
mod cursor;
mod grid;
#[cfg(test)]
mod tests;
use feathrise_editor_scene_model::selection::snapping::SnapOperations;

pub const OPERATIONS: SnapOperations = SnapOperations {
    advance: cursor::advance,
    reference: grid::reference_grid,
    marker: grid::marker,
};
