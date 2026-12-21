//! 同一碰撞目录的操作按钮及输入字段。
use super::*;

#[derive(Component, Clone, Copy)]
pub(super) enum Action {
    Close,
    Layout(Layout),
    DetailPage(DetailPage),
    Select(CollisionLayerId),
    Rule(CollisionLayerId, CollisionLayerId, CollisionResponse),
    EditName(NameEdit),
    SaveName,
    CancelName,
    Delete,
    ReferenceScope(ReferenceScope),
    Reload,
}
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Search,
    Name,
}
