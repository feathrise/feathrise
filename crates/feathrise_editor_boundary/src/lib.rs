//! 空气墙可视面、后台裁剪及碰撞发布。场景协调系统只借出已确认的文档与手势。

mod preview;
mod collision;
mod validation;

use bevy::prelude::*;

pub struct BoundaryPlugin;

impl Plugin for BoundaryPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(preview::renderer())
            .insert_resource(collision::publisher())
            .insert_resource(validation::validator());
    }
}
