//! 场景摆放实例的生命周期索引，按对象、来源和活动批次复核同一显示根。

use std::collections::HashMap; // 稳定placement ID直接命中同时存在的活动、候选与退役小集合。

use bevy::prelude::*;
use feathrise_scene_content::SceneId; // 同名placement不能跨场景提供作者写入目标。

#[derive(Debug)]
struct RootIdentity {
    scene: SceneId,
    placement: String,
    slot: usize,
    source: String,
    source_slot: usize,
}

/// 全局实例根按稳定placement ID登记；每个ID只会并存少量批次代次。
///
/// 【功能设计】正式场景可有8192条placement，数值左拖每一档都必须O(1)定位目标。
/// 根的Add/Remove生命周期只更新一个HashMap槽，候选与退役根仍留在同ID小数组中，
/// 读端同时复核场景、稳定 ID、内层活动门与所属外层批次。
#[derive(Resource, Debug, Default)]
pub struct PlacementInstanceIndex {
    roots_by_scene: HashMap<SceneId, HashMap<String, Vec<Entity>>>, // 同图同ID通常不超过活动、候选和少量退役根；跨场景身份独立回收。
    roots_by_source: HashMap<String, Vec<Entity>>, // 同一 GLB 的实时引用直接命中，源编辑不遍历整个场景。
    source_revisions: HashMap<String, u64>,
    next_source_revision: u64,
    identity_by_root: HashMap<Entity, RootIdentity>, // 反向槽位让同ID根退出时无需遍历集合。
    outer_revisions: HashMap<Entity, u64>,           // 仅登记尚存的子场景实例与活动批次。
    membership_revision: u64, // 成员、作者快照或World来源变化时撤销已有实例清单。
    next_root_revision: u64,
    root_revisions: HashMap<Entity, u64>, // 未保存草稿只认领选中实例，其他同源根变化不影响它。
}

impl PlacementInstanceIndex {
    pub fn root_revision(&self, root: Entity) -> Option<u64> {
        self.root_revisions.get(&root).copied()
    }

    /// 只记录生命周期修订。归属、实例代次和批次由调用端在实际组件上读取，避免缓存原位变更前的值。
    pub fn outer_activity_revision(&self, owner: Entity, batch: Entity) -> Option<u64> {
        Some(*self.outer_revisions.get(&owner)?.max(self.outer_revisions.get(&batch)?))
    }

    fn next_revision(&mut self) -> u64 {
        self.next_root_revision = self
            .next_root_revision
            .checked_add(1)
            .expect("场景实例凭据已耗尽");
        self.next_root_revision
    }

    fn record_root_change(&mut self, root: Entity) {
        let Some(source) = self
            .identity_by_root
            .get(&root)
            .map(|identity| identity.source.clone())
        else {
            return;
        };
        let revision = self.next_revision();
        self.root_revisions.insert(root, revision);
        self.record_source_change(&source);
    }

    fn record_source_change(&mut self, source: &str) {
        self.next_source_revision = self
            .next_source_revision
            .checked_add(1)
            .expect("场景来源成员凭据已耗尽");
        self.source_revisions
            .insert(source.to_owned(), self.next_source_revision);
    }

    pub fn roots_for_source(&self, source: &str) -> &[Entity] {
        self.roots_by_source.get(source).map_or(&[], Vec::as_slice)
    }

    pub fn source_revision(&self, source: &str) -> Option<u64> {
        self.source_revisions.get(source).copied()
    }

    pub fn roots_for(&self, scene_id: &SceneId, placement_id: &str) -> &[Entity] {
        self.roots_by_scene
            .get(scene_id)
            .and_then(|placements| placements.get(placement_id))
            .map_or(&[], Vec::as_slice)
    } // 作者遮蔽同时处理同ID活动/候选代次，不能用仅Active的写入入口遗漏Pending。

    pub fn membership_revision(&self) -> u64 {
        self.membership_revision // Presentation只比较标量，稳定帧不会枚举根。
    }

    fn register_identity_root(
        &mut self,
        root: Entity,
        scene: &SceneId,
        placement: &str,
        source: &str,
    ) {
        let roots = self
            .roots_by_scene
            .entry(scene.clone())
            .or_default()
            .entry(placement.to_owned())
            .or_default();
        let slot = roots.len();
        roots.push(root);
        let source_roots = self.roots_by_source.entry(source.to_owned()).or_default();
        let source_slot = source_roots.len();
        source_roots.push(root);
        self.identity_by_root.insert(
            root,
            RootIdentity {
                scene: scene.clone(),
                placement: placement.to_owned(),
                slot,
                source: source.to_owned(),
                source_slot,
            },
        );
    }

    fn remove_source_root(&mut self, root: Entity, source: &str, slot: usize) {
        let mut moved = None;
        let empty = self.roots_by_source.get_mut(source).is_some_and(|roots| {
            debug_assert_eq!(roots.get(slot), Some(&root));
            roots.swap_remove(slot);
            moved = roots.get(slot).copied();
            roots.is_empty()
        });
        if let Some(moved) = moved
            && let Some(identity) = self.identity_by_root.get_mut(&moved)
        {
            identity.source_slot = slot;
        }
        if empty {
            self.roots_by_source.remove(source);
            self.source_revisions.remove(source);
        } else {
            self.record_source_change(source);
        }
    }

    fn change_root_source(&mut self, root: Entity, source: &str) {
        let Some(identity) = self.identity_by_root.get(&root) else {
            return;
        };
        if identity.source == source {
            return;
        }
        let (old, slot) = (identity.source.clone(), identity.source_slot);
        self.remove_source_root(root, &old, slot);
        let roots = self.roots_by_source.entry(source.to_owned()).or_default();
        let slot = roots.len();
        roots.push(root);
        let identity = self
            .identity_by_root
            .get_mut(&root)
            .expect("换源根身份仍在");
        identity.source = source.to_owned();
        identity.source_slot = slot;
    }

    /// 同一实体被替换为另一条摆放身份时，也要撤销旧索引；不能只观察 Remove。
    fn remove_identity_root(&mut self, root: Entity, identity: RootIdentity) {
        self.remove_source_root(root, &identity.source, identity.source_slot);
        let mut moved = None;
        let empty_scene = self
            .roots_by_scene
            .get_mut(&identity.scene)
            .is_some_and(|placements| {
                let last = placements
                    .get_mut(&identity.placement)
                    .is_some_and(|roots| {
                        debug_assert_eq!(roots.get(identity.slot), Some(&root));
                        roots.swap_remove(identity.slot);
                        moved = roots.get(identity.slot).copied();
                        roots.is_empty()
                    });
                if last {
                    placements.remove(&identity.placement);
                }
                placements.is_empty()
            });
        if let Some(moved) = moved
            && let Some(location) = self.identity_by_root.get_mut(&moved)
        {
            location.slot = identity.slot; // 交换后维护反向槽位，不扫描同ID根。
        }
        if empty_scene {
            self.roots_by_scene.remove(&identity.scene);
        }
    }

    /// 场景的 Add 观察器只在首次登记时同步现有作者预览的遮蔽。
    pub fn add_root(
        &mut self, root: Entity, scene: &SceneId, placement: &str, source: &str,
    ) -> bool {
        if self.identity_by_root.contains_key(&root) {
            return false;
        }
        self.register_identity_root(root, scene, placement, source);
        self.invalidate_root(root);
        true
    }

    pub fn remove_root(&mut self, root: Entity) {
        self.root_revisions.remove(&root);
        if let Some(identity) = self.identity_by_root.remove(&root) {
            self.remove_identity_root(root, identity);
            self.membership_revision = self.membership_revision.wrapping_add(1);
        }
    }

    /// 同一路径也可能替换了作者快照。原位换源须撤销旧身份并重新归档。
    pub fn replace_root(
        &mut self, root: Entity, scene_id: &SceneId, placement_id: &str, source: &str,
    ) {
        if !self
            .identity_by_root
            .get(&root)
            .is_some_and(|old| &old.scene == scene_id && old.placement == placement_id)
        {
            if let Some(old) = self.identity_by_root.remove(&root) {
                self.remove_identity_root(root, old);
            }
            self.register_identity_root(root, scene_id, placement_id, source);
        } else {
            self.change_root_source(root, source);
        }
        self.invalidate_root(root);
    }

    pub fn invalidate_root(&mut self, root: Entity) {
        if self.identity_by_root.contains_key(&root) {
            self.membership_revision = self.membership_revision.wrapping_add(1);
            self.record_root_change(root);
        }
    }

    pub fn update_outer(&mut self, entity: Entity) {
        let revision = self.next_revision();
        self.outer_revisions.insert(entity, revision);
    }

    pub fn remove_outer(&mut self, entity: Entity) {
        self.outer_revisions.remove(&entity);
    }

    #[cfg(feature = "test-support")]
    pub fn outer_count(&self) -> usize {
        self.outer_revisions.len()
    }
}
