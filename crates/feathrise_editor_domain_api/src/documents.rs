//! 外部作者文档的不可变版本与原场景事务端口；这里只拥有类型擦除值，不定义游戏格式。

use bevy::prelude::*;
use feathrise_scene_content::{SceneCatalogEntry, SceneId, authoring_transaction::PreparedWrite};
use std::{
    any::Any,
    path::{Path, PathBuf},
    sync::Arc,
};

pub type DomainValue = Arc<dyn Any + Send + Sync>;

/// 一笔领域操作只交接自己的前后版本。首次建立文档还没有可恢复的旧版，仍须结束旧重做分支。
pub struct DomainChange {
    pub domain: &'static str,
    pub before: Option<DomainValue>,
    pub after: DomainValue,
}

/// 游戏拥有正文、校验和编码实现；普通场景只调度唯一保存事务和来源冲突守卫。
#[derive(Clone)]
pub struct SceneDomainDocument {
    pub domain: &'static str,
    pub value: DomainValue,
    pub ops: &'static SceneDomainDocumentOps,
}

pub struct SceneDomainDocumentOps {
    pub dirty: fn(&dyn Any) -> bool,
    pub hash: fn(&dyn Any) -> &str,
    pub asset_path: fn(&dyn Any) -> &str,
    pub registration_required: fn(&dyn Any) -> bool,
    pub guard: fn(&Path, &dyn Any) -> Result<DomainSaveGuard, String>,
    pub prepare:
        for<'a> fn(&Path, &'a dyn Any) -> Result<Option<(PreparedWrite<'a>, String)>, String>,
    pub register: fn(&dyn Any, &mut SceneCatalogEntry) -> Result<(), String>,
    pub saved: fn(&dyn Any, &str) -> DomainValue,
    /// 同一次地面快照的绑定与修订成对传递，原生领域用修订核对后台补丁归属。
    pub follow_terrain:
        fn(&dyn Any, &feathrise_scene_content::TerrainBindingIndex, u64) -> Result<DomainValue, String>,
}

#[derive(Default)]
pub struct DomainSaveGuard {
    pub files: Vec<(PathBuf, String)>,
    pub catalog_hash: Option<String>,
}

impl SceneDomainDocument {
    pub fn dirty(&self) -> bool {
        (self.ops.dirty)(&*self.value)
    }
    pub fn hash(&self) -> &str {
        (self.ops.hash)(&*self.value)
    }
    pub fn asset_path(&self) -> &str {
        (self.ops.asset_path)(&*self.value)
    }
    pub fn registration_required(&self) -> bool {
        self.dirty() && (self.ops.registration_required)(&*self.value)
    }
    pub fn get<T: Any>(&self) -> Option<&T> {
        self.value.downcast_ref()
    }
    pub fn get_mut<T: Any + Clone + Send + Sync>(&mut self) -> Option<&mut T> {
        // 【功能设计】只有写侧需要唯一所有权；克隆的是外部类型自己的浅版本，不复制整个场景。
        if Arc::get_mut(&mut self.value).is_none() {
            self.value = Arc::new(self.get::<T>()?.clone());
        }
        Arc::get_mut(&mut self.value)?.downcast_mut()
    }
}

/// IO 任务在排队时捕获所属应用的加载端口，同一资产目录的其他会话不能接管迟到的读取。
pub type SceneDomainLoader =
    Arc<dyn Fn(&Path, &SceneId) -> Result<SceneDomainDocument, String> + Send + Sync>;

/// 世界动作由原系统在Commands采用边界调用，游戏仍拥有自己的多文档状态与算法。
#[derive(Resource, Clone)]
pub struct SceneDomainAdapter {
    pub load: SceneDomainLoader,
    pub park: fn(&mut World, SceneId),
    pub restore: fn(&mut World, SceneId, bool),
    pub close: fn(&mut World, SceneId),
    pub recover: fn(&mut World) -> bool,
    pub history: fn(&mut World, bool) -> Result<(), String>,
}
