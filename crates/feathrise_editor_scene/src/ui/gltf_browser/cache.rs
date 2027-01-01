//! 展开需求驱动的Scene0强句柄缓存、热更失效与有界采用系统。

use std::collections::BTreeSet; // 已消费的热更路径进入single-flight待失效集合。

use bevy::gltf::GltfAssetLabel; // 每个唯一展开GLB只请求Scene0子资产。
use bevy::prelude::*; // ECS系统参数、资产资源与Handle。

use super::retirement::BrowserRetiredGeneration; // 取消、折叠和热更替换均分帧析构旧代。
use super::{
    BrowserLoadingTicket, CachedGltfAsset, CachedGltfAssetPhase, EditorGltfBrowserState,
    MAX_GLTF_ASSET_DEMAND_PATHS_PER_FRAME, MAX_GLTF_ASSET_EVENTS_PER_FRAME,
    MAX_GLTF_ASSET_POLLS_PER_FRAME,
}; // 强句柄缓存和全部帧预算集中在模块入口定义。
mod hot_reload; // 资产事件突发、全缓存游标与失效背压独立按路径预算收口。
mod file;
pub(super) use file::FileJob;
mod session; // F12关闭、退役推进与各有界状态机编排独立收口。
mod signature_sync; // 摆放结构观察、分帧签名与资产需求过渡独立于Scene0加载缓存。

use hot_reload::collect_invalidated_paths; // 会话编排消费固定预算的热更路径集合。

pub(crate) use session::refresh_gltf_browser_cache; // 模块入口保持原系统路径不变。
#[cfg(test)]
use session::release_browser_session; // 关闭回归直接验证活动字段即时撤下。

/// 同一路径、同一内容修订只入公平队列一次；热更后的旧票由固定预算自然丢弃。
fn enqueue_loading_path(state: &mut EditorGltfBrowserState, asset_path: &str) {
    let Some(content_revision) = state
        .assets
        .get(asset_path)
        .map(|cached| cached.content_revision)
    else {
        return; // 已释放路径不产生无主票据。
    };
    if let Some(queued_revision) = state.queued_revision_by_path.get_mut(asset_path) {
        *queued_revision = content_revision; // 已有物理票只更新目标修订，连续热更不增长队列长度。
        return;
    }
    state
        .queued_revision_by_path
        .insert(asset_path.to_owned(), content_revision);
    state.loading_queue.push_back(BrowserLoadingTicket {
        asset_path: asset_path.to_owned(),
        content_revision,
    }); // 每个路径至多一张物理票，出队时从索引读取其最新内容修订。
}

/// 只移除仍属于指定修订的当前排队身份，不能让旧票擦掉热更后的新票。
fn clear_queued_revision(state: &mut EditorGltfBrowserState, asset_path: &str, revision: u64) {
    if state.queued_revision_by_path.get(asset_path) == Some(&revision) {
        state.queued_revision_by_path.remove(asset_path);
    }
}

/// 缓存移除或阶段改变前，从O(1)状态摘要计数中撤销旧值。
fn remove_asset_summary(
    state: &mut EditorGltfBrowserState,
    phase: CachedGltfAssetPhase,
) {
    match phase {
        CachedGltfAssetPhase::Loading => {
            state.loading_asset_count = state.loading_asset_count.saturating_sub(1)
        }
        CachedGltfAssetPhase::Failed => {
            state.failed_asset_count = state.failed_asset_count.saturating_sub(1)
        }
        CachedGltfAssetPhase::Ready => {}
    }
}

/// 缓存新增或阶段改变后，把新值计入O(1)状态摘要。
fn add_asset_summary(
    state: &mut EditorGltfBrowserState,
    phase: CachedGltfAssetPhase,
) {
    match phase {
        CachedGltfAssetPhase::Loading => {
            state.loading_asset_count = state.loading_asset_count.saturating_add(1)
        }
        CachedGltfAssetPhase::Failed => {
            state.failed_asset_count = state.failed_asset_count.saturating_add(1)
        }
        CachedGltfAssetPhase::Ready => {}
    }
}

/// 只调和一个资产路径；展开/折叠和结构换代都由外层固定路径预算调用。
enum AssetPathReconcile {
    Changed,   // 路径的强句柄生命周期确实发生变化。
    Unchanged, // 当前缓存已经符合最新需求。
    Deferred,  // 正常退役槽占用中，路径已重新排队等待。
}

fn reconcile_asset_path(
    state: &mut EditorGltfBrowserState,
    asset_server: &AssetServer,
    asset_path: &str,
) -> AssetPathReconcile {
    let placed = state.selection_validation_path.as_deref() == Some(asset_path)
        || state.asset_demand_counts.get(asset_path).is_some_and(|count| *count > 0);
    // 展开实例和当前精确网格共用同一份缓存，即使树收起也可继续校验所选网格。
    if placed || state.standalone_path.as_deref() == Some(asset_path) {
        let wants_scene = placed || state.standalone_resource_generation.is_none();
        if state.assets.get(asset_path).is_some_and(|cached| cached.handle.is_some() == wants_scene) {
            return AssetPathReconcile::Unchanged;
        }
        // 独立文件复用根加载器已登记的标签。纯材质库只走原有文件目录任务，不请求不存在的 Scene0。
        let source = feathrise_scene_content::gltf_source::placement_asset_path(asset_path);
        let handle = source.filter(|_| wants_scene).map(|path| {
            let label = GltfAssetLabel::Scene(0).from_asset(path.into_owned());
            // load 复用已加载的身份，也会重试先前加载失败的同名标签。
            let handle = asset_server.load(label);
            state.asset_paths_by_id.insert(handle.id(), asset_path.to_owned());
            handle
        });
        if let Some(cached) = state.assets.get_mut(asset_path) {
            if let Some(old) = cached.handle.take() { state.asset_paths_by_id.remove(&old.id()); }
            cached.handle = handle;
            if cached.phase != CachedGltfAssetPhase::Loading || state.file_job.as_ref().is_some_and(|job| job.path == asset_path) {
                state.pending_asset_invalidations.insert(asset_path.to_owned());
            }
            return AssetPathReconcile::Changed;
        }
        state.assets.insert(
            asset_path.to_owned(),
            CachedGltfAsset {
                file: None,
                draft: None, error: None,
                handle,                               // 仅展开需求期间强持有。
                phase: CachedGltfAssetPhase::Loading, // 固定轮询预算渐进推进。
                content_revision: 1,                  // 后续每次相关热更事件确定递增。
            },
        );
        add_asset_summary(state, CachedGltfAssetPhase::Loading);
        enqueue_loading_path(state, asset_path);
        return AssetPathReconcile::Changed;
    }

    if state.assets.contains_key(asset_path) && !state.retirement.can_enqueue_normal()
    {
        return AssetPathReconcile::Deferred; // 保留完整缓存/草稿，不能为连续折叠堆第二退役代。
    }
    let Some((old_phase, old_handle_id)) = state
        .assets
        .get(asset_path)
        .map(|cached| (cached.phase, cached.handle.as_ref().map(Handle::id)))
    else {
        state.queued_revision_by_path.remove(asset_path); // 没有缓存时仍清掉可能的旧队列身份。
        return AssetPathReconcile::Unchanged;
    };
    remove_asset_summary(state, old_phase); // 摘要在缓存所有权移动前精确撤销。
    let (owned_path, cached) = state
        .assets
        .remove_entry(asset_path)
        .expect("缓存快照刚从同一BTreeMap路径取得"); // 同时取得原键，避免再复制资产路径。
    if let Some(job) = &state.file_job { job.cancel_path(asset_path); }
    let mut retired = BrowserRetiredGeneration::default();
    retired.cached_asset(owned_path, cached); // 强句柄及旧网格逐项退役。
    state.retirement.enqueue_normal_reserved(retired); // release构建也必须真实转移旧缓存所有权。
    if let Some(old_handle_id) = old_handle_id
        && state.asset_paths_by_id.get(&old_handle_id)
        .is_some_and(|path| path == asset_path)
    {
        state.asset_paths_by_id.remove(&old_handle_id); // 迟到事件不再唤醒已释放路径。
    }
    state.queued_revision_by_path.remove(asset_path); // 队列中的旧票稍后按固定预算跳过。
    AssetPathReconcile::Changed
}

/// 每帧只采用固定数量单路径需求变化，避免8192项结构换代叠成一帧峰值。
fn process_asset_demand_budget(
    state: &mut EditorGltfBrowserState,
    asset_server: &AssetServer,
) -> bool {
    let mut changed = false;
    for _ in 0..MAX_GLTF_ASSET_DEMAND_PATHS_PER_FRAME {
        let path = if let Some(path) = state.asset_demand_changes.pop_first() {
            Some(path) // 直接UI动作优先，点击后尽快请求或释放对应Scene0。
        } else if let Some(transition) = state.asset_demand_transition.as_mut() {
            transition
                .stale_paths
                .pop_first()
                .map(|(path, _)| path)
                .or_else(|| transition.wanted_paths.pop_first())
        } else {
            None
        };
        let Some(path) = path else {
            break; // 本帧已无待调和路径。
        };
        match reconcile_asset_path(state, asset_server, &path) {
            AssetPathReconcile::Changed => changed = true,
            AssetPathReconcile::Unchanged => {}
            AssetPathReconcile::Deferred => {
                state.asset_demand_changes.insert(path); // single-flight集合合并同路径最新需求。
                break; // 退役槽释放前不在同一帧反复pop/insert。
            }
        }
    }
    if state
        .asset_demand_transition
        .as_ref()
        .is_some_and(|transition| {
            transition.stale_paths.is_empty() && transition.wanted_paths.is_empty()
        })
    {
        state.asset_demand_transition = None; // 完整收口后释放空过渡集合。
    }
    changed
}

/// 将固定路径集合切回Loading；上一份完整网格缓存保留到新修订原子采用。
fn invalidate_cached_paths(state: &mut EditorGltfBrowserState, paths: BTreeSet<String>) -> bool {
    state.pending_asset_invalidations.extend(paths); // 已消费事件先并入single-flight路径集合，背压时不会丢失。
    let mut changed = false;
    for _ in 0..MAX_GLTF_ASSET_EVENTS_PER_FRAME {
        let Some(path) = state.pending_asset_invalidations.pop_first() else {
            break; // 本帧已经收口全部待失效路径。
        };
        let Some(old_phase) = state.assets.get(&path).map(|cached| cached.phase)
        else {
            continue; // 同帧需求调和可能已经释放路径。
        };
        if let Some(job) = &state.file_job { job.cancel_path(&path); }
        remove_asset_summary(state, old_phase);
        let cached = state.assets.get_mut(&path).expect("路径刚从当前缓存读取");
        cached.phase = CachedGltfAssetPhase::Loading;
        cached.content_revision = cached.content_revision.wrapping_add(1); // 完成值必须匹配这一修订。
        add_asset_summary(state, CachedGltfAssetPhase::Loading);
        enqueue_loading_path(state, &path);
        changed = true;
    }
    changed
}

/// 把加载或分帧读取失败收口为Failed；有上一版完整缓存时继续原子保留。
fn mark_asset_failed(state: &mut EditorGltfBrowserState, path: &str) -> bool {
    let Some(old_phase) = state.assets.get(path).map(|cached| cached.phase)
    else {
        return false;
    };
    remove_asset_summary(state, old_phase);
    let cached = state.assets.get_mut(path).expect("路径刚从当前缓存读取");
    cached.phase = CachedGltfAssetPhase::Failed;
    add_asset_summary(state, CachedGltfAssetPhase::Failed);
    state.queued_revision_by_path.remove(path);
    true
}

/// 文件读取和内容目录解析在后台进行。每帧用有限个路径票据寻找下一项。
fn process_loading_budget(
    state: &mut EditorGltfBrowserState,
    animation: Option<&crate::ui::asset_preview::AnimationEditorState>,
    root: &std::path::Path,
) -> bool {
    let changed = file::poll(state, animation);
    if state.file_job.is_some() { return changed; }
    let poll_count = state
        .loading_queue
        .len()
        .min(MAX_GLTF_ASSET_POLLS_PER_FRAME);
    for _ in 0..poll_count {
        let Some(ticket) = state.loading_queue.pop_front() else {
            break;
        };
        let path = ticket.asset_path;
        let Some(content_revision) = state.queued_revision_by_path.get(&path).copied() else {
            continue; // 路径已经释放，迟到物理票只消耗一次固定预算。
        };
        let _ticket_was_coalesced = ticket.content_revision != content_revision; // 热更可更新索引而复用同一物理票。
        let Some((phase, id)) = state
            .assets
            .get(&path)
            .filter(|cached| cached.content_revision == content_revision)
            .map(|cached| (cached.phase, cached.handle.as_ref().map(Handle::id)))
        else {
            clear_queued_revision(state, &path, content_revision); // 已释放或身份异常票在预算内丢弃。
            continue;
        };
        if phase != CachedGltfAssetPhase::Loading {
            clear_queued_revision(state, &path, content_revision);
            continue;
        }
        clear_queued_revision(state, &path, content_revision);
        let absolute = root.join(&path);
        let draft = animation.and_then(|state| state.sessions.get(&absolute)).map(|s| s.document.clone());
        state.assets.get_mut(&path).unwrap().draft = draft.as_ref().map(std::sync::Arc::downgrade);
        // 主场景只在默认场景为 Scene0 且没有独立草稿时共享目录；外部绑定仍由后台构建。
        let shared = state.main_file.as_ref().filter(|main| draft.is_none()
            && state.main_glb_path.as_deref() == Some(&path) && main.file.path == absolute
            && main.file.index.default_scene() == 0).map(|main| main.file.index.clone());
        state.file_job = Some(FileJob::start(root.to_owned(), path, content_revision, id, draft, shared));
        break;
    }
    changed
}

#[cfg(test)]
#[path = "cache/tests.rs"]
mod tests; // 过期Scene0结果拒收与F12关闭取消由无AssetServer测试锁定。
