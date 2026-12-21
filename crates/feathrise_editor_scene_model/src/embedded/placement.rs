//! 只读的手势身份和已冻结选区，投影器按固定预算请求成员的最终位置。
use crate::selection::multi::SelectedMember;
use feathrise_scene_content::{SceneId, embedded_placement_preview::PlacementPreviewKind};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub scene_id: SceneId,
    pub revision: u64,
    pub structure: u64,
    pub owner: u64,
    pub kind: u8,
    pub single: Option<(usize, String)>,
}

#[derive(Clone)]
pub enum Members {
    Single(String),
    Group(Arc<Vec<SelectedMember>>),
}

impl Members {
    pub fn len(&self) -> usize {
        match self {
            Self::Single(_) => 1,
            Self::Group(items) => items.len(),
        }
    }
    pub fn id(&self, index: usize) -> &str {
        match self {
            Self::Single(id) => {
                assert_eq!(index, 0);
                id
            }
            Self::Group(items) => &items[index].id,
        }
    }
}

#[derive(Clone)]
pub struct Source {
    pub key: Key,
    pub members: Members,
    pub kind: PlacementPreviewKind,
    pub transform: [f32; 16],
    pub original_transform: [f32; 16],
    pub finished: bool,
    pub committed: bool,
}
