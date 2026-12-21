//! 仅场景集成夹具可读真实票据和结果，或重放一次点击回调。仍执行正式输入和滚动系统。
pub use crate::{
    replacement::AssetReplaceState,
    resources::AssetSearchState,
    types::{ContentIdentity, ResultRow},
    workspace::{PanelScope, ReferenceWorkspace},
};
use bevy::{ecs::system::RunSystemOnce, prelude::*};

impl AssetSearchState {
    pub fn idle(&self) -> bool {
        self.task.is_none() && self.pending.is_none() && !self.reference_requested && self.jump.is_none()
    }
}

pub fn search_input(world: &mut World) { world.run_system_once(crate::control::input).unwrap(); }
pub fn search_scroll(world: &mut World) {
    world.run_system_once(crate::control::scroll).unwrap();
    world.run_system_once(crate::host::publish).unwrap();
}
pub fn reference_input(world: &mut World) { world.run_system_once(crate::workspace::input).unwrap(); }
pub fn replace_input(world: &mut World) { world.run_system_once(crate::replacement::control::input).unwrap(); }
pub fn replace_scroll(world: &mut World) {
    world.run_system_once(crate::replacement::control::scroll).unwrap();
    world.run_system_once(crate::replacement::publish).unwrap();
}
