//! 普通 GLB 动作片段的稳定身份、元数据及可撤销复制和删除。

use super::{reader::array, types::*};
use serde_json::Value;
use std::{
    sync::{Arc, atomic::{AtomicU64, Ordering}},
    time::{SystemTime, UNIX_EPOCH},
};

/// 场景树和资产动画工作台用同一身份格式，避免在同一 GLB 内复制出相同运行时身份。
pub fn new_scene_clip_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let instant = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    format!("scene-clip-{instant:x}-{:x}", NEXT.fetch_add(1, Ordering::Relaxed))
}

/// 在同一目标内复制或跨文件追加的场景动作都需要独立身份，不能沿用源文件的自动播放权。
pub(super) fn renew_scene_clip(animation: &mut Value) {
    if animation["extras"]["feathrise_scene_animation"].as_bool() == Some(true) {
        let extras = &mut animation["extras"];
        extras["feathrise_clip_id"] = Value::String(new_scene_clip_id());
        extras["feathrise_autoplay"] = Value::Bool(false);
    }
}

impl AnimationDocument {
    /// 历史与磁盘都按稳定片段身份编号。调用方只调整展示顺序时，编码保留既有动画槽位。
    pub(super) fn clips_in_file_order(&self) -> Vec<&Clip> {
        let mut ordered: Vec<_> = self.clips.iter().collect();
        ordered.sort_unstable_by_key(|clip| clip.source_index);
        ordered
    }

    /// 目录使用磁盘中的 GLB 数组序号。已打开会话再映射成其稳定片段身份。
    pub fn clip_id_from_disk_index(&self, index: usize) -> Option<usize> {
        self.source.original_clips.get(index).map(|clip| clip.source_index)
    }

    /// 时间轴和源文件树的草稿选区都按稳定身份定位，可跨改名、删除及保存后的重排。
    pub fn clip_position(&self, id: usize) -> Option<usize> {
        // 草稿目录可倒序展示，仍按当前顺序二分。磁盘数组另由 disk_clip_index 定位。
        let descending = self.clips.first()?.source_index > self.clips.last()?.source_index;
        self.clips.binary_search_by(|clip| {
            let order = clip.source_index.cmp(&id);
            if descending { order.reverse() } else { order }
        }).ok()
    }

    /// 已保存目录名称用于校验行身份，作者可能已改名或持有删除前的无名片段占位名称。
    pub fn disk_clip_name_matches(&self, index: usize, name: &str) -> bool {
        array(&self.source.json, "animations").get(index).is_some_and(|clip| {
            clip["name"].as_str().filter(|name| !name.trim().is_empty())
                .map_or_else(|| name == format!("动画 {}", index + 1), |disk_name| name == disk_name)
        })
    }

    pub(super) fn disk_clip_index(&self, id: usize) -> Option<usize> {
        self.source.original_clips.binary_search_by_key(&id, |clip| clip.source_index).ok()
    }

    pub(super) fn original_clip(&self, id: usize) -> Option<(&Clip, &Value)> {
        if let Some(index) = self.disk_clip_index(id) {
            let source = array(&self.source.json, "animations").get(index)?;
            Some((&self.source.original_clips[index], source))
        } else {
            self.retained_clips.get(&id).map(|clip| (&clip.original, &clip.animation))
        }
    }

    pub(super) fn next_clip_index(&self) -> usize {
        // 稀疏索引也能继续新建。删除或撤销后不可把旧目录序号误投递到另一份片段。
        self.clips.last().map_or(0, |last| last.source_index + 1)
            .max(self.preserved_channel_counts.len())
    }

    pub(super) fn unique_clip_name(&self, base: &str) -> String {
        let in_use = |name: &str| self.clips.iter().any(|clip| clip.name == name);
        if !in_use(base) {
            return base.to_owned();
        }
        (2..).map(|index| format!("{base} {index}")).find(|name| !in_use(name)).unwrap()
    }

    /// 整段变换和跨文件动作导入都必须覆盖全部原通道，包括解析器跳过的只读轨道。
    pub fn check_complete_channels(&self, clip: &Clip) -> Result<(), String> {
        self.check_event_track(clip)?;
        let count = self.preserved_channel_counts.get(clip.source_index).copied().unwrap_or(0);
        // 材质行没有原轨编号，不能代替读取时跳过的只读通道。
        if clip.channels.is_empty()
            || clip.standard_channels().take(count).map(|channel| channel.source_index).ne(0..count)
        {
            return Err(format!("「{}」含只读通道或没有可编辑的通道，无法处理整个片段", clip.name));
        }
        if let Some((_, animation)) = self.original_clip(clip.source_index) {
            // 未识别扩展可能另外引用采样器或时间轴，无法随整段改绑或改时。
            let channels = array(animation, "channels");
            if std::iter::once(animation).chain(array(animation, "samplers")).chain(channels)
                .chain(channels.iter().map(|channel| &channel["target"]))
                .any(|part| part.get("extensions").is_some_and(|ext| ext.as_object().is_none_or(|obj| !obj.is_empty())))
            {
                return Err(format!("片段「{}」含有无法处理的动画扩展", clip.name));
            }
        }
        Ok(())
    }

    pub fn renamed_clip_name(&self, id: usize, name: &str) -> Result<String, String> {
        if self.read_only {
            return Err("文件不是可写 GLB 或外部资源未完整冻结，仅可查看".into());
        }
        let existing = self.clips.iter().find(|clip| clip.source_index == id).ok_or("动画片段已改变")?;
        let name = name.trim();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err("请输入可显示的动画名称".into());
        }
        if existing.name != name && self.clips.iter().any(|clip| clip.name == name) {
            return Err("已有同名动画，请使用不同的名称".into());
        }
        Ok(name.to_owned())
    }

    pub fn snapshot_clip(&self, position: usize) -> Result<ClipSnapshot, String> {
        if self.read_only {
            return Err("文件不是可写 GLB 或外部资源未完整冻结，仅可查看".into());
        }
        let clip = self.clips.get(position).ok_or("动画片段已改变")?;
        let retained = if let Some(index) = self.disk_clip_index(clip.source_index) {
            let animation = array(&self.source.json, "animations").get(index).ok_or("原动画片段不存在")?;
            Some(Arc::new(RetainedClip { original: self.source.original_clips[index].clone(), animation: animation.clone() }))
        } else {
            self.retained_clips.get(&clip.source_index).cloned()
        };
        Ok(ClipSnapshot {
            clip: Arc::new(clip.clone()),
            duration: self.clip_durations.get(&clip.source_index).cloned(),
            retained,
            preserved_channels: self.preserved_channel_counts.get(clip.source_index).copied().unwrap_or(0),
        })
    }

    pub fn duplicate_clip(&self, position: usize) -> Result<ClipSnapshot, String> {
        self.copy_clip(position, " 副本")
    }

    pub(super) fn copy_clip(&self, position: usize, suffix: &str) -> Result<ClipSnapshot, String> {
        let mut copy = self.snapshot_clip(position)?;
        let clip = Arc::make_mut(&mut copy.clip);
        clip.name = self.unique_clip_name(&format!("{}{suffix}", clip.name));
        clip.source_index = self.next_clip_index();
        if let Some(retained) = &mut copy.retained
            && retained.animation["extras"]["feathrise_scene_animation"] == true
        {
            renew_scene_clip(&mut Arc::make_mut(retained).animation);
        }
        Ok(copy)
    }

    pub(crate) fn insert_clip(&mut self, position: usize, clip: &Clip, snapshot: Option<&ClipSnapshot>) -> Result<(), String> {
        let id = clip.source_index;
        if position > self.clips.len()
            || position.checked_sub(1).is_some_and(|previous| self.clips[previous].source_index >= id)
            || self.clips.get(position).is_some_and(|next| next.source_index <= id)
        {
            return Err("动画片段已改变，请重新选择".into());
        }
        if self.preserved_channel_counts.len() <= id {
            self.preserved_channel_counts.resize(id + 1, 0);
        }
        if let Some(snapshot) = snapshot {
            self.preserved_channel_counts[id] = snapshot.preserved_channels;
            if let Some(duration) = &snapshot.duration {
                self.clip_durations.insert(id, duration.clone());
            }
            if let Some(source) = &snapshot.retained {
                self.retained_clips.insert(id, source.clone());
            }
        }
        self.removed_clips.remove(&id);
        let mut clip = clip.clone();
        self.prepare_material_channels(&[], &mut clip.channels);
        self.clips.insert(position, clip);
        Ok(())
    }

    pub(crate) fn remove_clip(&mut self, position: usize, id: usize) -> Result<(), String> {
        if self.clips.get(position).is_none_or(|clip| clip.source_index != id) {
            return Err("动画片段已改变，请重新选择".into());
        }
        self.retained_clips.remove(&id);
        self.clip_durations.remove(&id);
        self.removed_clips.insert(id);
        self.clips.remove(position);
        Ok(())
    }
}
