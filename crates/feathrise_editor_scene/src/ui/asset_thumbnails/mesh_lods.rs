//! 档位卡片按草稿内容版本借用文件浏览器的串行烘焙相机、GPU 回执及分帧回收队列。
use super::{
    jobs::attach_probe,
    resources::{ThumbnailJob, ThumbnailState},
    types::{JobPhase, ThumbnailResult},
};
use feathrise_editor_core::PresetWorkspaceState;
use crate::ui::{
    asset_preview::{
        mesh_assembly::{Assembly, Sources},
        types::EmbeddedModelKey,
    },
    vegetation_preset_editor::{PresetLodThumbnail, PresetWorkspaceEditorPage},
};
use bevy::prelude::*;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct LodCache {
    pub owner: Option<(u64, u64)>,
    pub active: Option<(EmbeddedModelKey, Assembly)>,
    pub next: Option<usize>,
    entries: HashMap<usize, ThumbnailResult>,
}

impl ThumbnailState {
    pub(super) fn finish_job(&mut self, path: &str, result: ThumbnailResult) {
        if let Some((key, _)) = &self.lods.active {
            self.lods.entries.insert(key.lod, result);
        } else if let Some(entry) = self.cache.get_mut(path) {
            entry.result = result;
        }
    }
}

#[cfg(feature = "validation")]
pub(crate) fn validation_lod_progress(world: &World) -> Result<String, String> {
    let state = world.get_resource::<ThumbnailState>().ok_or("未安装公共缩略图服务")?;
    for (index, result) in &state.lods.entries {
        if let ThumbnailResult::Failed(error) = result {
            return Err(format!("LOD{index} 缩略图失败：{error}"));
        }
    }
    let job = state.active.as_ref().map(|job| {
        (
            job.phase as u8,
            job.probes.len(),
            job.probes
                .iter()
                .filter(|p| p.ready.load(std::sync::atomic::Ordering::Acquire))
                .count(),
        )
    });
    Ok(format!(
        "owner={:?} next={:?} active={:?} complete={} render={job:?}",
        state.lods.owner,
        state.lods.next,
        state.lods.active.as_ref().map(|(key, build)| (key.lod, build.count)),
        state.lods.entries.len()
    ))
}

pub(super) fn sync_cards(
    mut state: ResMut<ThumbnailState>,
    workspace: Option<Res<PresetWorkspaceState>>,
    presets: Option<Res<crate::ui::vegetation_preset_editor::VegetationPresetEditorState>>,
    editor: Option<Res<crate::resources::SceneEditorState>>,
    page: Query<(&ComputedNode, &UiGlobalTransform), With<PresetWorkspaceEditorPage>>,
    mut cards: Query<(&PresetLodThumbnail, &ComputedNode, &UiGlobalTransform, &mut ImageNode)>,
) {
    let owner = workspace
        .as_deref()
        .filter(|_| editor.as_ref().is_some_and(|e| e.open))
        .and_then(|w| presets.as_ref()?.mesh_preview(w.active_tab))
        .map(|s| (s.key.tab, s.key.revision));
    if state.lods.owner != owner {
        state.lods.owner = owner;
        state.lods.entries.clear();
        state.lods.next = None;
    }
    if owner.is_none() {
        return;
    }
    let clip = page
        .single()
        .ok()
        .map(|(node, at)| Rect::from_center_size(at.translation, node.size()));
    let mut next: Option<usize> = None;
    let mut visible = HashSet::new();
    for (card, node, at, mut image) in &mut cards {
        let rect = Rect::from_center_size(at.translation, node.size());
        let in_view = clip.is_some_and(|clip| clip.intersect(rect).size().min_element() > 0.0);
        if in_view {
            visible.insert(card.0);
        }
        let handle = if !in_view {
            None
        } else {
            match state.lods.entries.get(&card.0) {
                Some(ThumbnailResult::Ready(handle)) => Some(handle),
                Some(ThumbnailResult::Failed(_)) => None,
                _ => {
                    next = Some(next.map_or(card.0, |index| index.min(card.0)));
                    None
                }
            }
        };
        let color = if handle.is_some() { Color::WHITE } else { Color::NONE };
        if image.color != color || handle.is_some_and(|h| h != &image.image) {
            image.image = handle.cloned().unwrap_or_default();
            image.color = color;
        }
    }
    // 只淘汰滚出正文的快照，档位与部件数量由作者决定。被淘汰的图片不再被隐藏卡片持有。
    if next.is_some() && state.lods.entries.len() >= super::constants::CACHE_CAPACITY {
        if let Some(old) = state.lods.entries.keys().find(|i| !visible.contains(i)).copied() {
            state.lods.entries.remove(&old);
        } else {
            next = None;
        }
    }
    if state.lods.next != next {
        state.lods.next = next;
    }
}

pub(super) fn advance(
    commands: &mut Commands,
    state: &mut ThumbnailState,
    job: &mut ThumbnailJob,
    source: Option<(&PresetWorkspaceState, &crate::ui::vegetation_preset_editor::VegetationPresetEditorState)>,
    sources: Option<&mut Sources>,
    server: &AssetServer,
    meshes: &Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
) -> Result<(), String> {
    let (key, build) = state.lods.active.as_mut().ok_or("档位缩略图已取消")?;
    let source = source
        .and_then(|(w, presets)| presets.mesh_lod_preview(w.active_tab, key.lod, None))
        .filter(|s| s.key == *key)
        .ok_or("档位内容已变化")?;
    let root = job.root.ok_or("缺少缩略图组合根")?;
    if let Some(part) = build.step(
        commands,
        server,
        meshes,
        materials,
        sources.ok_or("缺少模型源资产")?,
        &source,
        root,
        feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_THUMBNAIL_LAYER,
    )? {
        attach_probe(commands, job, part.entity, part.mesh, part.material);
        if build.count == source.parts.len()
            && let Some(bounds) = build.bounds
        {
            job.minimum = bounds.minimum;
            job.maximum = bounds.maximum;
            job.phase = JobPhase::RevealPending;
        }
    }
    Ok(())
}
