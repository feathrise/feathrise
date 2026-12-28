//! 独立 GLB 可见树的异步构建、代次核验与选区恢复。只采用仍指向当前目录的完整结果。

use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, futures::check_ready}};
use feathrise_editor_core::retirement::AuthoringRetirement;
use feathrise_editor_scene_model::tree::{
    asset::{AssetTreeFrame, ProjectAssetTree, Source, Work},
    content as data,
};
use std::sync::{Arc, Weak, atomic::{AtomicBool, Ordering}};

pub fn projection() -> ProjectAssetTree {
    ProjectAssetTree(project)
}

fn project(frame: AssetTreeFrame<'_>, commands: &mut Commands) {
    let AssetTreeFrame { state, mut selection, wanted, loaded, same_display, compact } = frame;
    let key = wanted.filter(|_| loaded.is_some());
    let index = loaded.and_then(Result::ok);
    let changed_file = state.selected.as_ref().map(Source::key) != key;
    if changed_file || state.selected.as_ref().and_then(|source| source.index.as_ref()).map(Weak::as_ptr) != index.map(Arc::as_ptr) {
        // 只有模型实例换代而文件目录相同，仍可沿用原可见窗口、滚动位置和分支开合。
        let same_index = same_display && index.is_some_and(|index| state.complete.as_ref()
            .and_then(|(source, _)| source.index.as_ref()).is_some_and(|old| old.as_ptr() == Arc::as_ptr(index)));
        let mut retained_row = None;
        if !same_index && let (Some((root, path, _)), Some(index)) = (wanted, index)
            && let Some(old) = state.selected.as_ref().or_else(|| state.complete.as_ref().map(|(source, _)| source))
                .filter(|s| s.root == root && s.path == path)
            && let Some(pick) = selection.as_mut().filter(|s| s.path.as_ref() == Some(&old.absolute) && s.properties.is_some())
        {
            // 在途任务留在原槽等轮询回收，旧请求和旧组不能越过目录交接。
            state.content_request = None;
            let pending = state.pose_pick == Some(pick.revision);
            retained_row = old.index.as_ref().and_then(Weak::upgrade)
                .and_then(|previous| index.reloaded_row(&previous, state.selected_row, pick.item))
                .filter(|&raw| index.tree_depth(raw).is_some())
                .filter(|_| pick.retain_verified_primary(state.selection_document.clone()));
            index.refresh_properties(retained_row, pick);
            if pending { state.pose_pick = retained_row.map(|_| pick.revision); }
        }
        state.selected = key.map(|(root, path, generation)| Source::new(root, path, generation, index));
        state.revision = state.revision.wrapping_add(1);
        if same_index {
            let selected = state.selected.clone().unwrap();
            state.complete.as_mut().unwrap().0 = selected;
        } else if !same_display || loaded.is_some() {
            state.clear_selection();
            if let Some(raw) = retained_row { state.select_rows(raw, 0, Default::default()); }
            state.branch_edit = None;
        }
        if changed_file && !same_display {
            state.pose_pick = None;
            state.scroll_revision = state.scroll_revision.wrapping_add(1);
            state.root_collapsed = false;
        }
    }

    let retired = (!same_display).then(|| state.complete.take()).flatten();
    let mut discarded = None;
    if let Some(work) = &state.work && Some(&work.source) != state.selected.as_ref() {
        work.cancel.store(true, Ordering::Release);
    }
    if let Some(result) = state.work.as_mut().and_then(|work| check_ready(&mut work.task)) {
        let work = state.work.take().unwrap();
        if !work.cancel.load(Ordering::Acquire) && Some(&work.source) == state.selected.as_ref() {
            // 同一文件上个完整投影持续显示，直到本次目录与折叠索引可以一次替换。
            discarded = state.complete.replace((work.source, result));
            state.revision = state.revision.wrapping_add(1);
        } else {
            discarded = Some((work.source, result));
        }
    }
    if retired.is_some() || discarded.is_some() {
        let obsolete = (retired, discarded);
        commands.queue(move |world: &mut World| {
            world.get_resource_or_init::<AuthoringRetirement>().push(obsolete);
        });
    }
    if let Some((_, Ok(tree))) = state.complete.as_mut() && tree.set_compact(compact) {
        // 显示序号已经改变，旧行池事件和未完成的范围选区不能换绑到新行。
        state.revision = state.revision.wrapping_add(1);
        state.queued_toggles.clear();
        state.branch_edit = None;
    }
    if state.result().is_some() && (state.pending_selection.is_some() || !state.queued_toggles.is_empty()) {
        state.advance_selection();
    }
    if let Some(pick) = selection { state.poll_rows(pick); }
    if state.work.is_some() || state.result().is_some() { return; }
    let Some((source, index)) = state.selected.clone().zip(loaded) else { return; };
    let request = index.map(Arc::clone).map_err(str::to_owned);
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let task = AsyncComputeTaskPool::get().spawn(async move { data::Tree::new(request?, &worker_cancel) });
    state.work = Some(Work { source, cancel, task });
}
