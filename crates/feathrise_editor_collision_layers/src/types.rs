//! 分栏和矩阵共用的页签、编辑模式与待处理操作。
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Layout {
    #[default]
    Details,
    Matrix,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum DetailPage {
    #[default]
    Relations,
    References,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NameEdit {
    Add,
    Rename,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pending {
    ReferenceRead,
    Name,
}
