//! 两个内嵌动画容器共用图元索引，材质和变换在同一候选帧完成后一起发布。

use super::{BindingState, Channel, NODES_PER_FRAME, Pose, SceneMotionMaterialSample};
use bevy::{ecs::system::SystemParam, prelude::*};
use std::{collections::BTreeMap, sync::{Arc, Weak}};

pub(super) fn sample(channels: &[Channel], time: f32) -> BTreeMap<usize, SceneMotionMaterialSample> {
    let mut result = BTreeMap::<usize, SceneMotionMaterialSample>::new();
    for channel in channels.iter().filter(|c| c.is_material() && !c.keys.is_empty()) {
        let value = channel.sample(time);
        if !value.iter().all(|v| v.is_finite()) { continue; }
        match (channel.path.as_str(), value.as_slice()) {
            ("baseColorFactor", &[r, g, b]) => result.entry(channel.node).or_default().color =
                Some([r, g, b].map(|v| v.clamp(0.0, 1.0))),
            ("roughnessFactor", &[r]) => result.entry(channel.node).or_default().roughness = Some(r.clamp(0.0, 1.0)),
            _ => {}
        }
    }
    result
}

/// 每个被键控的图元只持有一份私有副本。保留材质槽本来的贴图、透明度及未键控分量。
#[derive(Component)]
pub(crate) struct Animated {
    source: Handle<StandardMaterial>,
    private: Handle<StandardMaterial>,
    sample: SceneMotionMaterialSample,
}

fn properties(base: &StandardMaterial, sample: SceneMotionMaterialSample) -> (Color, f32) {
    let color = sample.color.map_or(base.base_color, |[r, g, b]| Color::srgba(r, g, b, base.base_color.alpha()));
    (color, sample.roughness.unwrap_or(base.perceptual_roughness))
}

impl Animated {
    /// 材质槽修改与撤销作用于源句柄。保留当前帧的动画分量，禁止把临时副本当作槽的原始值。
    pub(crate) fn source(&self, mesh: &MeshMaterial3d<StandardMaterial>) -> Option<&Handle<StandardMaterial>> {
        (mesh.0 == self.private).then_some(&self.source)
    }

    pub(crate) fn replace_source(&mut self, materials: &mut Assets<StandardMaterial>, source: &Handle<StandardMaterial>) -> bool {
        if self.source == *source { return true; }
        let Some(mut base) = materials.get(source).cloned() else { return false; };
        let Some(mut private) = materials.get_mut(&self.private) else { return false; };
        (base.base_color, base.perceptual_roughness) = properties(&base, self.sample);
        *private = base;
        self.source = source.clone();
        true
    }
}

#[derive(Default)]
struct Cursor {
    pose: Weak<Pose>,
    next: Option<(usize, usize)>,
}

#[derive(SystemParam)]
pub(crate) struct MaterialStage<'w, 's> {
    cursor: Local<'s, Cursor>,
    assets: Option<ResMut<'w, Assets<StandardMaterial>>>,
    meshes: Query<'w, 's, (&'static mut MeshMaterial3d<StandardMaterial>, Option<&'static mut Animated>)>,
}

impl MaterialStage<'_, '_> {
    /// 按节点、图元顺序只访问本帧和上次有键的节点。中途取消的半帧也从各容器自己的记录恢复。
    pub(super) fn stage(&mut self, binding: &mut BindingState, bank: usize, pose: &Arc<Pose>, commands: &mut Commands) -> bool {
        if !binding.embedded() { return true; }
        let bank = &mut binding.banks[bank];
        if pose.materials.is_empty() && bank.animated_nodes.is_empty() { return true; }
        if self.cursor.pose.as_ptr() != Arc::as_ptr(pose) {
            self.cursor.pose = Arc::downgrade(pose);
            self.cursor.next = Some((0, 0));
        }
        for _ in 0..NODES_PER_FRAME {
            let Some((start, primitive)) = self.cursor.next else { return true; };
            let current = pose.materials.range(start..).next().map(|(&node, _)| node);
            let previous = bank.animated_nodes.range(start..).next().copied();
            let Some(node) = current.into_iter().chain(previous).min() else {
                self.cursor.next = None;
                return true;
            };
            let sample = pose.materials.get(&node).copied().unwrap_or_default();
            let first = if node == start { primitive } else { 0 };
            let Some((&(_, index), &entity)) = bank.primitives.range((node, first)..=(node, usize::MAX)).next() else {
                if sample.is_empty() { bank.animated_nodes.remove(&node); }
                self.cursor.next = Some((node + 1, 0));
                continue;
            };
            if !self.apply(entity, sample, commands) { return false; }
            if !sample.is_empty() { bank.animated_nodes.insert(node); }
            self.cursor.next = Some((node, index + 1));
        }
        false
    }

    fn apply(&mut self, entity: Entity, sample: SceneMotionMaterialSample, commands: &mut Commands) -> bool {
        let Ok((mut mesh, mut active)) = self.meshes.get_mut(entity) else { return true; };
        let owned = active.as_deref_mut().filter(|v| v.source(&mesh).is_some());
        if sample.is_empty() {
            // 材质被其他工具接管后不得在退出动画时用旧句柄覆盖。
            if let Some(value) = owned { mesh.0 = value.source.clone(); }
            if active.is_some() { commands.entity(entity).try_remove::<Animated>(); }
            return true;
        }
        let Some(assets) = self.assets.as_deref_mut() else { return false; };
        let source = owned.as_ref().map_or(&mesh.0, |v| &v.source).clone();
        let Some(base) = assets.get(&source) else { return false; };
        let (color, roughness) = properties(base, sample);
        if let Some(value) = owned && assets.contains(&value.private) {
            if value.sample != sample {
                let mut private = assets.get_mut(&value.private).expect("已核对私有材质");
                private.base_color = color;
                private.perceptual_roughness = roughness;
                value.sample = sample;
            }
            return true;
        }
        let mut private = base.clone();
        private.base_color = color;
        private.perceptual_roughness = roughness;
        mesh.0 = assets.add(private);
        commands.entity(entity).try_insert(Animated { source, private: mesh.0.clone(), sample });
        true
    }
}
