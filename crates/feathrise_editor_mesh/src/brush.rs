//! 共享同一份工作网格，每次后台操作只派发一次，顶点和邻接遍历均留在实现内部。

use feathrise_editor_mesh_model::brush::BrushOperations;

pub(crate) const BRUSH: BrushOperations = BrushOperations {
    select: crate::loops::select,
    slide: crate::loops::slide,
    stroke: crate::sculpt::stroke,
    validate_displacement: crate::sculpt::validate_displacement,
    influence: crate::proportional::influence,
};
