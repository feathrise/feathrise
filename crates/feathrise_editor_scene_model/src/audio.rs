//! 资产预览与试听插件只交换当前输入权限、挂载工厂和轻量的播放位置。

use bevy::prelude::*;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Resource, Clone, Copy)]
pub struct AudioScenes {
    pub panel: fn() -> Box<dyn Scene>,
}

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioSystems {
    Input,
    Drive,
    Presentation,
}

/// 在处理按钮和切换媒体后分别取一次当前事实，避免把切换前的授权交给新文件。
#[derive(Resource, Default)]
pub struct AudioHost {
    pub asset_root: PathBuf,
    pub open: bool,
    pub owner: Option<Option<u64>>, // Some(None) 侧栏，Some(Some(id)) 中央标签，None 隐藏。
    pub input_allowed: bool,
}

/// 文件移动回执必须读取实时播放头，不能取上一次界面刷新时的位置。时钟不持有采样数据。
pub trait AudioClock: Send + Sync {
    fn position(&self) -> f64;
}

#[derive(Resource, Default)]
pub struct AudioReadout {
    pub mouse_owned: bool,
    pub wheel_owned: bool,
    pub file: Option<(PathBuf, String)>,
    pub position: f64,
    pub clock: Option<Arc<dyn AudioClock>>,
}

impl AudioReadout {
    pub fn position_for(&self, root: &Path, path: &str) -> Option<f64> {
        let (active_root, active_path) = self.file.as_ref()?;
        (active_root == root && active_path == path).then(|| {
            self.clock
                .as_ref()
                .map_or(self.position, |clock| clock.position())
        })
    }

    pub fn owns_mouse(&self) -> bool {
        self.mouse_owned
    }

    pub fn owns_wheel(&self) -> bool {
        self.wheel_owned || self.mouse_owned
    }
}
