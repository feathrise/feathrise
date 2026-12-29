//! 材质轨沿用场景扩展字段名，和 glTF 标准通道分开计数。

use super::{Channel, Clip};

pub const COLOR: &str = "baseColorFactor";
pub const ROUGHNESS: &str = "roughnessFactor";

impl Channel {
    pub fn is_material(&self) -> bool { matches!(self.path.as_str(), COLOR | ROUGHNESS) }
}

impl Clip {
    // 材质行没有 glTF sampler 编号。后加的形态键和变换通道仍须连续编号。
    pub fn standard_channels(&self) -> impl DoubleEndedIterator<Item = &Channel> {
        self.channels.iter().filter(|channel| !channel.is_material())
    }
}
