//! 普通 GLB 动作片段的稳定身份、元数据及可撤销复制和删除。

use super::{ContentItem, ContentKind, ContentSpan, reader::array, types::*};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::{AtomicBool, AtomicU64, Ordering}},
    time::{SystemTime, UNIX_EPOCH},
};

const COPY_SUFFIX: &str = " 副本";

#[cfg(test)]
mod tests;

/// 单项操作从首个可用名称开始。批量操作为每个前缀保留下一个序号，避免重名时反复扫描前面所有副本。
fn available_name(base: &str, next: &mut usize, used: impl Fn(&str) -> bool) -> String {
    loop {
        let name = if *next == 1 { base.to_owned() } else { format!("{base} {next}") };
        *next += 1;
        if !used(&name) { return name; }
    }
}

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
        available_name(base, &mut 1, |name| self.clips.iter().any(|clip| clip.name == name))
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
        let item = ContentItem { kind: ContentKind::Animation, id };
        let row = self.preview_content_renames(&[item], |_, _| name.into(), &AtomicBool::new(false))?
            .pop().ok_or("动画片段已改变")?;
        if let Some(error) = row.conflict { return Err(error); }
        Ok(row.new_name)
    }

    fn check_clip_writable(&self) -> Result<(), String> {
        if self.read_only {
            return Err("文件不是可写 GLB 或外部资源未完整冻结，仅可查看".into());
        }
        Ok(())
    }

    pub fn snapshot_clip(&self, position: usize) -> Result<ClipSnapshot, String> {
        self.check_clip_writable()?;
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
        self.copy_clip(position, COPY_SUFFIX)
    }

    pub(super) fn copy_clip(&self, position: usize, suffix: &str) -> Result<ClipSnapshot, String> {
        self.copy_with_name(position, suffix, |base| self.unique_clip_name(base))
    }

    /// 在工作槽的私有候选里顺序追加。源区间先统一解析，新增副本永远不会成为本次的输入。
    pub fn duplicate_selected_clips(
        &self, frozen: &[ContentSpan], expected: Option<usize>, cancel: &AtomicBool,
    ) -> Result<Arc<Self>, String> {
        let check = || if cancel.load(Ordering::Acquire) { Err("已取消创建动画副本，草稿已保留") } else { Ok(()) };
        check()?;
        self.check_clip_writable()?;
        let rows = self.tree_rows_checked(frozen, || cancel.load(Ordering::Acquire))?;
        let selected = self.resolve_content_cancellable(&rows, cancel)?;
        // 已投影的连续行在当前草稿中若少了一条也要拒绝。显式全选允许删除留下的空号。
        if selected.is_empty() || expected.is_some_and(|count| count != selected.len())
            || selected.iter().any(|item| item.kind != ContentKind::Animation) {
            return Err("请在当前 GLB 中重新选择要创建副本的动画".into());
        }
        check()?;
        // 已有名称借用原稿。新名称都以固定“ 副本”或“ 副本 N”结尾，同一前缀的递增序号已避免批内重名。
        let mut names = HashSet::with_capacity(self.clips.len());
        for clip in &self.clips {
            check()?;
            names.insert(clip.name.as_str());
        }
        let mut counters = HashMap::new();
        check()?;
        let mut draft = self.clone();
        // 逆序展示的行已经解析为稳定身份。只在候选里恢复文件顺序，再沿用单项的尾部分配和插入检查。
        if draft.clips.first().zip(draft.clips.last()).is_some_and(|(a, b)| a.source_index > b.source_index) {
            draft.clips.reverse();
        }
        for item in selected {
            check()?;
            let position = draft.clip_position(item.id).ok_or("动画片段已改变")?;
            let copy = draft.copy_with_name(position, COPY_SUFFIX, |base| {
                let next = counters.entry(base.to_owned()).or_insert(1);
                // 连续重名也要能中止查找。退出后先复核取消票据，再允许插入候选。
                available_name(base, next, |name| !cancel.load(Ordering::Acquire) && names.contains(name))
            })?;
            check()?;
            // 保留快照里的原始通道、时长、事件和场景标记，不能按导入动作的规则重新绑定或重采样。
            draft.insert_clip(draft.clips.len(), &copy.clip, Some(&copy))?;
        }
        check()?;
        Ok(Arc::new(draft))
    }

    fn copy_with_name(&self, position: usize, suffix: &str, name: impl FnOnce(&str) -> String) -> Result<ClipSnapshot, String> {
        let mut copy = self.snapshot_clip(position)?;
        // 读取器会为异常槽位保留只读占位。保存器要写入名称，不能把 null 补成对象或给数字加字段。
        if copy.retained.as_ref().is_some_and(|source| !source.animation.is_object()) {
            return Err(format!("「{}」的动画数据不是有效对象，无法创建副本", copy.clip.name));
        }
        let clip = Arc::make_mut(&mut copy.clip);
        clip.name = name(&format!("{}{suffix}", clip.name));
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
