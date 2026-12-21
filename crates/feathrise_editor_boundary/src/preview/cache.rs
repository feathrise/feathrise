//! 空气墙辅助线按视口异步筛选；显示预算不限制作者数据、碰撞或命中列表。

use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use feathrise_scene_content::{SceneBoundariesAsset, SceneBoundaryCapture, SceneId};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, PartialEq)]
struct Identity {
    epoch: u64,
    scene_id: SceneId,
    revision: u64,
    center: Vec2,
    radius: f32,
    selected: Option<usize>,
}

struct Output {
    identity: Identity,
    paths: BTreeMap<usize, Vec<usize>>,
}

#[derive(Default)]
pub(crate) struct PreviewCache {
    epoch: u64,
    source: Option<(SceneId, u64)>,
    capture: SceneBoundaryCapture,
    document: Option<Arc<SceneBoundariesAsset>>,
    desired: Option<Identity>,
    installed: Option<Output>,
    task: Option<Task<Output>>, // 旧任务完成前保留槽，移动相机不堆积后台任务。
}

impl PreviewCache {
    pub(super) fn invalidate(&mut self) {
        if self.source.take().is_none() && self.desired.is_none() {
            return;
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.desired = None;
        self.document = None;
        self.installed = None;
        self.capture = default(); // 离开工具/场景后旧CPU任务仍持有槽，迟到结果由epoch拒收。
    }
    pub(super) fn update(
        &mut self,
        document: &SceneBoundariesAsset,
        revision: u64,
        center: Vec2,
        radius: f32,
        selected: Option<usize>,
    ) {
        let identity = Identity {
            epoch: self.epoch,
            scene_id: document.scene_id.clone(),
            revision,
            center,
            radius,
            selected,
        };
        self.desired = Some(identity.clone());
        if let Some(output) = self.task.as_mut().and_then(check_ready) {
            self.task = None;
            if self.desired.as_ref() == Some(&output.identity) {
                self.installed = Some(output);
            }
        }
        if self
            .source
            .as_ref()
            .is_none_or(|(map, old)| map != &document.scene_id || *old != revision)
        {
            self.source = Some((document.scene_id.clone(), revision));
            self.capture = default();
            self.document = None;
            self.installed = None; // 旧索引不能访问新数组，后台任务仍保留single-flight槽。
        }
        if self.document.is_none() {
            if !self.capture.step(document, 4096, 64) {
                return;
            }
            self.document = self.capture.take().map(Arc::new);
        }
        if self.task.is_some()
            || self
                .installed
                .as_ref()
                .is_some_and(|output| output.identity == identity)
        {
            return;
        }
        let document = Arc::clone(self.document.as_ref().expect("完整预览快照"));
        self.task = Some(AsyncComputeTaskPool::get().spawn(async move { build(&document, identity) }));
    }

    pub(super) fn paths(&self) -> impl Iterator<Item = (&usize, &Vec<usize>)> {
        self.installed.iter().flat_map(|output| output.paths.iter())
    }

}

fn build(document: &SceneBoundariesAsset, identity: Identity) -> Output {
    let mut output = Output {
        identity,
        paths: BTreeMap::new(),
    };
    let view = Rect::from_center_size(
        output.identity.center,
        Vec2::splat(output.identity.radius * 2.0),
    );
    let mut budget = 4096; // 稳定帧最多12k gizmo线；密集总览缩放后可查看其余细节。
    let selected = output.identity.selected;
    for index in selected
        .into_iter()
        .chain((0..document.paths.len()).filter(|index| Some(*index) != selected))
    {
        let Some(path) = document.paths.get(index).filter(|path| path.visible) else {
            continue;
        };
        if let Some(surface) = &path.surface {
            let [min, max] = surface.bounds();
            if Some(index) == selected || overlaps(view, Rect::from_corners(min.xz(), max.xz())) {
                output.paths.entry(index).or_default();
                budget -= 1;
                if budget == 0 { break; }
            }
            continue;
        }
        let len = path.points.len();
        let count = len.saturating_sub(1) + usize::from(path.closed && len >= 3);
        for segment in 0..count {
            if budget == 0 {
                break;
            }
            let a = Vec2::from_array(path.points[segment]);
            let b = Vec2::from_array(path.points[(segment + 1) % len]);
            if !overlaps(view, Rect::from_corners(a, b)) {
                continue;
            }
            output.paths.entry(index).or_default().push(segment);
            budget -= 1;
        }
        if budget == 0 {
            break;
        }
    }
    output
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.min.cmple(b.max).all() && b.min.cmple(a.max).all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_uses_edited_surface_bounds_after_original_points_are_removed() {
        let scene_id = SceneId::parse("MAP-wall-view").unwrap();
        let mut doc = SceneBoundariesAsset::rectangular_default(
            &scene_id, [-10.0; 2], [10.0; 2], 0.0, 5.0,
        ).unwrap();
        let path = &mut doc.paths[0];
        let mut surface = path.editable_surface().unwrap();
        surface.origin.x += 500.0;
        path.points.clear();
        path.surface = Some(surface);
        let mut identity = Identity { epoch: 0, scene_id, revision: 1,
            center: Vec2::ZERO, radius: 40.0, selected: None };
        assert!(build(&doc, identity.clone()).paths.is_empty());
        identity.center.x = 500.0;
        assert!(build(&doc, identity).paths.contains_key(&0));
    }
}
