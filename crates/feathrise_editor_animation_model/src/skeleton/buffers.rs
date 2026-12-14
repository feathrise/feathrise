//! 动画与权重共用的骨架轮廓双缓冲：候选层分批准备，完整后一次切换。

use bevy::{camera::visibility::RenderLayers, prelude::*};
use std::collections::VecDeque;

use super::{DEPTH_BIAS, LINE_WIDTH, SELECTED_LINE_WIDTH};
use crate::media::SceneEditorOwnedEntity;

struct LineBatch {
    entity: Entity,
    handle: Handle<GizmoAsset>,
}

#[derive(Default)]
struct SkeletonBank {
    batches: Vec<[Option<LineBatch>; 2]>,
    retiring: bool,
}

/// 每个调用方独立持有状态和渲染层，但共用分批登记、切换及回收流程。
#[derive(Default)]
pub struct SkeletonBuffers {
    banks: [SkeletonBank; 2],
    front: usize,
    written: usize,
    camera: Option<Entity>,
}

impl SkeletonBuffers {
    pub fn camera(&self) -> Option<Entity> {
        self.camera
    }

    /// 退出或频繁换源也只回收一批，避免在单帧销毁整个骨架。
    pub fn maintain(&mut self, commands: &mut Commands) {
        if let Some(bank) = self.banks.iter_mut().find(|bank| bank.retiring && !bank.batches.is_empty()) {
            despawn_batch(commands, bank.batches.pop().unwrap());
        }
    }

    pub fn discard_candidate(&mut self) {
        self.written = 0;
        self.banks[1 - self.front].retiring = true;
    }

    pub fn clear(&mut self, commands: &mut Commands, layers: [usize; 2]) {
        if let Some(camera) = self.camera.take() {
            set_camera_layer(commands, camera, layers, None);
        }
        self.written = 0;
        for bank in &mut self.banks {
            bank.retiring = true;
        }
    }

    /// 每次最多登记一批；相机保留旧层，直至全部候选轮廓就绪。
    pub fn stage<M: Component + Default>(
        &mut self,
        commands: &mut Commands,
        assets: &mut Assets<GizmoAsset>,
        batches: &mut VecDeque<[GizmoAsset; 2]>,
        layers: [usize; 2],
    ) -> bool {
        let back = 1 - self.front;
        let bank = &mut self.banks[back];
        bank.retiring = false;
        if let Some(batch) = batches.pop_front() {
            if self.written == bank.batches.len() {
                bank.batches.push([None, None]);
            }
            for ((slot, lines), width) in bank.batches[self.written]
                .iter_mut().zip(batch).zip([LINE_WIDTH, SELECTED_LINE_WIDTH])
            {
                if has_lines(&lines) {
                    if let Some(batch) = slot.as_ref()
                        && commands.get_entity(batch.entity).is_ok()
                        && let Some(mut asset) = assets.get_mut(&batch.handle)
                    {
                        *asset = lines;
                        continue;
                    }
                    if let Some(batch) = slot.take() {
                        commands.entity(batch.entity).try_despawn();
                    }
                    let handle = assets.add(lines);
                    let entity = spawn_skeleton_lines(commands, M::default(), handle.clone(),
                        RenderLayers::layer(layers[back]), width);
                    *slot = Some(LineBatch { entity, handle });
                } else if let Some(batch) = slot.take() {
                    commands.entity(batch.entity).try_despawn();
                }
            }
            self.written += 1;
        } else if bank.batches.len() > self.written {
            // 候选骨架缩短时先分批清掉旧尾块，再准许整层显示。
            despawn_batch(commands, bank.batches.pop().unwrap());
        }
        batches.is_empty() && bank.batches.len() == self.written
    }

    /// 只在最后一批准备完成后调用，另一层的槽位留给后续换代复用。
    pub fn publish(&mut self, commands: &mut Commands, camera: Entity, layers: [usize; 2]) {
        if let Some(previous) = self.camera.replace(camera) && previous != camera {
            set_camera_layer(commands, previous, layers, None);
        }
        self.front = 1 - self.front;
        self.written = 0;
        set_camera_layer(commands, camera, layers, Some(layers[self.front]));
    }
}

/// 骨架轮廓与跨帧不变的运动轨迹共用编辑器前景深度、图层和销毁归属。
pub fn spawn_skeleton_lines(commands: &mut Commands, marker: impl Component, handle: Handle<GizmoAsset>,
    layers: RenderLayers, width: f32) -> Entity
{
    commands.spawn((marker, SceneEditorOwnedEntity,
        Gizmo { handle, depth_bias: DEPTH_BIAS, line_config: GizmoLineConfig { width, ..default() } },
        layers,
    )).id()
}

fn despawn_batch(commands: &mut Commands, batch: [Option<LineBatch>; 2]) {
    for lines in batch.into_iter().flatten() {
        commands.entity(lines.entity).try_despawn();
    }
}

pub fn has_lines(asset: &GizmoAsset) -> bool {
    let asset_buffer = asset.buffer();
    let buffer = asset_buffer.buffer();
    !buffer.strip_positions.is_empty() || !buffer.list_positions.is_empty()
}

fn set_camera_layer(commands: &mut Commands, camera: Entity, layers: [usize; 2], active: Option<usize>) {
    commands.queue(move |world: &mut World| {
        let Ok(mut camera) = world.get_entity_mut(camera) else { return };
        let original = camera.get::<RenderLayers>().cloned().unwrap_or_default();
        let mut updated = original.clone().without(layers[0]).without(layers[1]);
        if let Some(active) = active { updated = updated.with(active); }
        if updated != original { camera.insert(updated); }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::SystemState;

    #[derive(Component, Default)]
    struct AnimationLines;
    #[derive(Component, Default)]
    struct WeightLines;

    fn batch() -> [GizmoAsset; 2] {
        let mut lines = GizmoAsset::default();
        lines.linestrip([Vec3::ZERO, Vec3::X], Color::WHITE);
        [lines, GizmoAsset::default()]
    }

    #[test]
    fn independent_buffers_keep_other_layer_and_discard_old_candidate_tail() {
        let mut world = World::new();
        world.init_resource::<Assets<GizmoAsset>>();
        let camera = world.spawn(RenderLayers::layer(0)).id();
        let mut system = SystemState::<(Commands, ResMut<Assets<GizmoAsset>>)>::new(&mut world);
        let mut animation = SkeletonBuffers::default();
        let mut weights = SkeletonBuffers::default();
        let mut first = VecDeque::from([batch()]);
        {
            let (mut commands, mut assets) = system.get_mut(&mut world).unwrap();
            assert!(animation.stage::<AnimationLines>(&mut commands, &mut assets, &mut first, [21, 22]));
            animation.publish(&mut commands, camera, [21, 22]);
        }
        system.apply(&mut world);
        let mut other = VecDeque::from([batch()]);
        {
            let (mut commands, mut assets) = system.get_mut(&mut world).unwrap();
            assert!(weights.stage::<WeightLines>(&mut commands, &mut assets, &mut other, [32, 33]));
            weights.publish(&mut commands, camera, [32, 33]);
        }
        system.apply(&mut world);
        assert_eq!(world.get::<RenderLayers>(camera), Some(&RenderLayers::from_layers(&[0, 22, 33])));

        let mut obsolete = VecDeque::from([batch(), batch(), batch()]);
        for _ in 0..2 {
            let (mut commands, mut assets) = system.get_mut(&mut world).unwrap();
            assert!(!animation.stage::<AnimationLines>(&mut commands, &mut assets, &mut obsolete, [21, 22]));
            system.apply(&mut world);
        }
        assert_eq!(world.get::<RenderLayers>(camera), Some(&RenderLayers::from_layers(&[0, 22, 33])));
        animation.discard_candidate();
        let mut replacement = VecDeque::from([batch()]);
        {
            let (mut commands, mut assets) = system.get_mut(&mut world).unwrap();
            assert!(!animation.stage::<AnimationLines>(&mut commands, &mut assets, &mut replacement, [21, 22]));
        }
        system.apply(&mut world);
        {
            let (mut commands, mut assets) = system.get_mut(&mut world).unwrap();
            assert!(animation.stage::<AnimationLines>(&mut commands, &mut assets, &mut replacement, [21, 22]));
            animation.publish(&mut commands, camera, [21, 22]);
        }
        system.apply(&mut world);
        assert_eq!(world.get::<RenderLayers>(camera), Some(&RenderLayers::from_layers(&[0, 21, 33])));
        let active = world.iter_entities().filter(|entity| entity.contains::<AnimationLines>()
            && entity.get::<RenderLayers>() == Some(&RenderLayers::layer(21))).count();
        assert_eq!(active, 1, "废弃候选的尾块不能混入新骨架");
        {
            let (mut commands, _) = system.get_mut(&mut world).unwrap();
            animation.clear(&mut commands, [21, 22]);
        }
        system.apply(&mut world);
        assert_eq!(world.get::<RenderLayers>(camera), Some(&RenderLayers::from_layers(&[0, 33])));
    }

    #[test]
    fn accepts_lines_without_a_linestrip() {
        let mut asset = GizmoAsset::default();
        assert!(!has_lines(&asset));
        asset.line(Vec3::ZERO, Vec3::X, Color::WHITE);
        assert!(has_lines(&asset));
    }
}
