//! 传送点和边界按同一选择票据分帧收集，未完成的批次不参与命中。
use bevy::prelude::*;
use feathrise_scene_content::{SceneBoundariesAsset,SceneBoundaryCapture,ScenePortalRecord};
#[derive(Clone, Default)]
pub struct Snapshot {
    pub portals: Vec<(usize, String, String, Vec3)>, // 每批仅捕获选择所需字段。
    pub boundaries: Option<SceneBoundariesAsset>,      // 固定点数上限的小型文档。
    pub next: usize,                                 // 新票据从零开始，草稿修订变化整体丢弃。
    pub boundary_capture: SceneBoundaryCapture,        // 同一选择票据分帧捕获，不在点击帧复制整张墙表。
}

impl Snapshot {
    pub fn capture_batch(&mut self, portals: &[ScenePortalRecord], boundaries: Option<&SceneBoundariesAsset>) -> bool {
        if self.boundaries.is_some() {
            return true;
        } // 完成后重复探测不再次take并清空已发布输入。
        let end = self
            .next
            .saturating_add(256)
            .min(portals.len()); // 不在点击帧克隆整张传送表。
        for index in self.next..end {
            let portal = &portals[index]; // 每帧最多256个小记录。
            self.portals.push((
                index,
                portal.id.clone(),
                portal.label.chars().take(128).collect(),
                Vec3::from_array(portal.position),
            )); // 列表显示名称有界，稳定ID不截断。
        }
        self.next = end; // 仅完整捕获后才允许后台几何查询。
        if end != portals.len() {
            return false;
        }
        if let Some(source) = boundaries {
            if !self.boundary_capture.step(source, 4096, 64) {
                return false;
            }
            self.boundaries = self.boundary_capture.take();
        }
        true
    }

}
