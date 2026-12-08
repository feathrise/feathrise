//! 为正在比较的图元记录独立 Mesh 资产代次，不被其他资产的逐帧更新打断。

use std::collections::HashMap;
use bevy::{asset::{AssetEvent, AssetId}, ecs::{change_detection::{DetectChanges, Tick}, message::Messages}, prelude::*};
use super::mesh_equivalence::MeshVersions;

const EVENTS_PER_FRAME: usize = 256;

struct Watched {
    users: usize,
    version: u64,
}

/// 仅跟踪实际在途比较使用的句柄；事件积压时先撤销所有既有证明。
///
/// 【功能设计】此索引反映已收口的 AssetEvent。调用方还必须约束目标资产的写入
/// 和事件屏障顺序，不能把一次历史事件查询当作对未来写入的所有权。
#[derive(Resource, Default)]
pub(crate) struct MeshAssetVersions {
    watched: HashMap<AssetId<Mesh>, Watched>,
    next: u64,
    barrier: u64,
    backlogged: bool,
    before_assets: Option<Tick>,
    before_events: Option<Tick>,
    flushed_tick: Option<Tick>,
}

impl MeshAssetVersions {
    fn next_version(&mut self) -> u64 {
        self.next = self.next.wrapping_add(1).max(1);
        self.next
    }

    pub(crate) fn watch(&mut self, id: AssetId<Mesh>) {
        if let Some(entry) = self.watched.get_mut(&id) {
            entry.users += 1;
        } else {
            let version = self.next_version();
            self.watched.insert(id, Watched { users: 1, version });
        }
    }

    pub(crate) fn unwatch(&mut self, id: AssetId<Mesh>) {
        let Some(entry) = self.watched.get_mut(&id) else { return; };
        entry.users -= 1;
        if entry.users == 0 { self.watched.remove(&id); }
    }

    /// 未登记的句柄或尚未处理完的事件不能取得显示票据。
    pub(crate) fn pair(&self, original: AssetId<Mesh>, candidate: AssetId<Mesh>) -> Option<MeshVersions> {
        if self.backlogged || self.flushed_tick.is_none() { return None; }
        Some(MeshVersions { original: self.watched.get(&original)?.version,
            candidate: self.watched.get(&candidate)?.version, barrier: self.barrier })
    }

    /// 认领必须安排在本帧事件收口之后；收口后的任何写入都要求延迟到下一帧。
    /// 跨帧比较只看两个具体句柄的代次，不因其他资产的更新反复丢弃进度。
    pub(crate) fn caught_up(&self, assets_tick: Tick) -> bool {
        !self.backlogged && self.flushed_tick == Some(assets_tick)
    }

    /// 一组已认领资产共用此代次；任何已登记句柄变化都会撤销跨帧的整组证明。
    pub(crate) fn barrier(&self) -> u64 { self.barrier }

    fn invalidate(&mut self, id: AssetId<Mesh>) {
        if !self.watched.contains_key(&id) { return; }
        let version = self.next_version();
        self.watched.get_mut(&id).expect("刚核对的网格句柄仍存在").version = version;
        // 先前已核验的其他图元也属于同一画面：不能只检查当前正在处理的那一项。
        self.barrier = self.barrier.wrapping_add(1);
    }
}

/// 收口前保存资源 tick，供收口后识别插入在两者之间的迟写。
pub(crate) fn before_flush(mut versions: ResMut<MeshAssetVersions>, meshes: Res<Assets<Mesh>>,
    events: Res<Messages<AssetEvent<Mesh>>>) {
    versions.before_assets = Some(meshes.last_changed());
    versions.before_events = Some(events.last_changed());
}

/// 必须安排在 AssetEventSystems 后；溢出或收口后的迟写都会撤销旧证明。
pub(crate) fn collect(mut versions: ResMut<MeshAssetVersions>, meshes: Res<Assets<Mesh>>,
    messages: Res<Messages<AssetEvent<Mesh>>>, mut events: MessageReader<AssetEvent<Mesh>>) {
    if events.len() > EVENTS_PER_FRAME && !versions.backlogged {
        versions.barrier = versions.barrier.wrapping_add(1);
        versions.backlogged = true;
    }
    for event in events.read().take(EVENTS_PER_FRAME) {
        let id = match *event {
            AssetEvent::Added { id } | AssetEvent::Modified { id } | AssetEvent::Removed { id }
            | AssetEvent::Unused { id } | AssetEvent::LoadedWithDependencies { id } => id,
        };
        versions.invalidate(id);
    }
    if events.is_empty() { versions.backlogged = false; }
    let assets_tick = meshes.last_changed();
    let events_tick = messages.last_changed();
    let unchanged = versions.before_assets == Some(assets_tick);
    // Bevy 的 asset_events 在同一个系统 tick 内取出队列并写消息；若资源 tick
    // 随后再次改变，说明有系统在 flush 和当前检查之间写入了尚未发布的事件。
    let flushed = versions.before_events != Some(events_tick) && events_tick == assets_tick;
    let clean = versions.before_assets.is_some() && (unchanged || flushed);
    if !clean || unchanged && versions.flushed_tick.is_some_and(|previous| previous != assets_tick) {
        // 发生未收口写入，或资源变了却没有对应事件：旧比较不能继续使用。
        versions.barrier = versions.barrier.wrapping_add(1);
    }
    versions.flushed_tick = clean.then_some(assets_tick);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (App, Handle<Mesh>, Handle<Mesh>, Handle<Mesh>) {
        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>().init_resource::<MeshAssetVersions>()
            .add_message::<AssetEvent<Mesh>>().add_systems(Update, (before_flush, collect).chain());
        let (a, b, other) = {
            let assets = app.world().resource::<Assets<Mesh>>();
            (assets.reserve_handle(), assets.reserve_handle(), assets.reserve_handle())
        };
        let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
        versions.watch(a.id()); versions.watch(b.id());
        drop(versions);
        app.update();
        (app, a, b, other)
    }

    #[test]
    fn only_watched_mesh_events_change_the_pair_version() {
        let (mut app, a, b, other) = fixture();
        let original = app.world().resource::<MeshAssetVersions>().pair(a.id(), b.id()).unwrap();
        app.world_mut().write_message(AssetEvent::Modified { id: other.id() });
        app.update();
        assert_eq!(app.world().resource::<MeshAssetVersions>().pair(a.id(), b.id()), Some(original));
        app.world_mut().write_message(AssetEvent::Modified { id: b.id() });
        app.update();
        let changed = app.world().resource::<MeshAssetVersions>().pair(a.id(), b.id()).unwrap();
        assert_eq!(changed.original, original.original);
        assert_ne!(changed.candidate, original.candidate);
    }

    #[test]
    fn changing_an_earlier_watched_mesh_revokes_the_whole_batch() {
        let (mut app, a, b, other) = fixture();
        app.world_mut().resource_mut::<MeshAssetVersions>().watch(other.id());
        let original = app.world().resource::<MeshAssetVersions>().pair(a.id(), b.id()).unwrap();

        // 另一个已核验图元发生变化，即使当前比较的两个句柄未变，也要撤销整组证明。
        app.world_mut().write_message(AssetEvent::Modified { id: other.id() });
        app.update();
        let changed = app.world().resource::<MeshAssetVersions>().pair(a.id(), b.id()).unwrap();
        assert_eq!(changed.original, original.original);
        assert_eq!(changed.candidate, original.candidate);
        assert_ne!(changed.barrier, original.barrier);
    }

    #[test]
    fn event_backlog_blocks_new_proofs_and_revokes_old_ones() {
        let (mut app, a, b, other) = fixture();
        let original = app.world().resource::<MeshAssetVersions>().pair(a.id(), b.id()).unwrap();
        for _ in 0..(EVENTS_PER_FRAME + 1) {
            app.world_mut().write_message(AssetEvent::Modified { id: other.id() });
        }
        app.update();
        assert_eq!(app.world().resource::<MeshAssetVersions>().pair(a.id(), b.id()), None);
        app.update();
        let next = app.world().resource::<MeshAssetVersions>().pair(a.id(), b.id()).unwrap();
        assert_ne!(next.barrier, original.barrier);
    }

    #[test]
    fn released_and_reused_handle_never_reuses_old_version() {
        let (mut app, a, b, _) = fixture();
        let original = app.world().resource::<MeshAssetVersions>().pair(a.id(), b.id()).unwrap();
        let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
        versions.unwatch(a.id()); versions.watch(a.id());
        assert_ne!(versions.pair(a.id(), b.id()).unwrap().original, original.original);
    }

    #[test]
    fn write_after_event_barrier_delays_adoption() {
        let (mut app, _, _, _) = fixture();
        app.update();
        let tick = app.world().get_resource_ref::<Assets<Mesh>>().unwrap().last_changed();
        assert!(app.world().resource::<MeshAssetVersions>().caught_up(tick));
        app.world_mut().increment_change_tick();
        app.world_mut().resource_mut::<Assets<Mesh>>().add(Mesh::from(Cuboid::default()));
        let tick = app.world().get_resource_ref::<Assets<Mesh>>().unwrap().last_changed();
        assert!(!app.world().resource::<MeshAssetVersions>().caught_up(tick));
        app.update();
        let tick = app.world().get_resource_ref::<Assets<Mesh>>().unwrap().last_changed();
        assert!(app.world().resource::<MeshAssetVersions>().caught_up(tick));
    }

    #[test]
    fn write_between_flush_and_collection_cannot_be_acknowledged() {
        #[derive(Resource)]
        struct Enabled(bool);
        fn simulated_flush(mut meshes: ResMut<Assets<Mesh>>, mut events: MessageWriter<AssetEvent<Mesh>>,
            enabled: Res<Enabled>) {
            if enabled.0 {
                let handle = meshes.add(Mesh::from(Cuboid::default()));
                events.write(AssetEvent::Added { id: handle.id() });
            }
        }
        fn late_write(mut meshes: ResMut<Assets<Mesh>>, enabled: Res<Enabled>) {
            if enabled.0 { meshes.add(Mesh::from(Cuboid::default())); }
        }
        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>().init_resource::<MeshAssetVersions>()
            .insert_resource(Enabled(true)).add_message::<AssetEvent<Mesh>>()
            .add_systems(Update, (before_flush, simulated_flush, late_write, collect).chain());
        app.update();
        let tick = app.world().get_resource_ref::<Assets<Mesh>>().unwrap().last_changed();
        assert!(!app.world().resource::<MeshAssetVersions>().caught_up(tick));
        app.world_mut().resource_mut::<Enabled>().0 = false;
        app.update();
        let tick = app.world().get_resource_ref::<Assets<Mesh>>().unwrap().last_changed();
        assert!(app.world().resource::<MeshAssetVersions>().caught_up(tick));
    }
}
