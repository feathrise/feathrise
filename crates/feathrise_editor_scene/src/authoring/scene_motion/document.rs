//! 主场景多动画目录、独立草稿和原子 GLB 保存。

use super::*;
use bevy::gltf::gltf::binary::Glb;
use feathrise_editor_animation_model::data::{GlbExternalSnapshot, new_scene_clip_id};
use feathrise_scene_content::{SCENE_MOTION_MATERIAL_TRACKS_EXTRA as MATERIALS, SceneMotionMaterialTracks};
use crate::ui::gltf_browser::{main_file::MainFile, mounted::MountedFile};

#[path = "clip_directory.rs"]
mod directory;
#[path = "retime.rs"]
mod retime;
use directory::ClipDirectory;
pub(crate) use directory::SceneTreeClip;

const CLIP_ID: &str = "feathrise_clip_id";
const DRAFTS: &str = "feathrise_scene_animation_drafts";
// 轨道按摆放 ID 排序且至少有一个键。总览按下标读取，草稿与片段历史共享未改的轨道。
type Tracks = Arc<Vec<Arc<SceneMotionTrack>>>;

#[derive(Clone)]
struct SceneClip {
    id: String,
    name: String,
    timing: SceneMotionTiming,
    tracks: Tracks,
    regions: Arc<Vec<MotionRegion>>,
    /// 复制片段时仍可从原片段保留采样器和未进入作者投影的通道。
    source_id: Option<String>,
    keys_changed: bool,
}

#[derive(Clone, Default)]
struct SceneClips {
    items: Vec<SceneClip>,
    directory: ClipDirectory,
}

impl SceneClip {
    fn empty(id: String, name: String, timing: SceneMotionTiming) -> Self {
        Self {
            id,
            name,
            timing,
            tracks: Tracks::default(),
            regions: Arc::default(),
            source_id: None,
            keys_changed: false,
        }
    }

    fn find_track(&self, placement: &str) -> Result<usize, usize> {
        self.tracks
            .binary_search_by(|track| track.placement_id.as_str().cmp(placement))
    }

    fn track(&self, placement: &str) -> Option<&SceneMotionTrack> {
        Some(&self.tracks[self.find_track(placement).ok()?])
    }
}

/// 剧情演出按稳定 ID 复用最后一次落盘的姿态轨道。未保存的动画改动继续在动画面板独立编辑。
#[derive(Clone)]
struct SavedCinematicClip {
    id: String,
    name: String,
    timing: SceneMotionTiming,
    tracks: Tracks,
}

fn saved_cinematic_clips(clips: &[SceneClip]) -> Arc<Vec<SavedCinematicClip>> {
    let mut playable: Vec<_> = clips.iter().filter(|clip| !clip.tracks.is_empty())
        .map(|clip| SavedCinematicClip {
            id: clip.id.clone(),
            name: clip.name.clone(),
            timing: clip.timing,
            tracks: clip.tracks.clone(),
        }).collect();
    playable.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    Arc::new(playable)
}

/// 历史共享轨道，不复制整份 GLB；插入和删除保留目录位置。
#[derive(Clone)]
pub struct SceneMotionClipChange {
    clip: SceneClip,
    index: usize,
    added: bool,
}

#[derive(Clone, Default)]
pub(crate) struct SceneMotionDocument {
    /// 项目内同一 GLB 草稿共享来源令牌，重开文件后旧操作与剪贴板自动失效。
    pub(crate) source: Arc<()>,
    // 场景保存和 Blender 保存只共享本代片段和目录。原保存门归还前作者不能修改这份内容。
    clips: Arc<SceneClips>,
    active: Option<usize>,
    file: Option<Arc<MainFile>>,
    /// 已读取的文件提供索引和再绑定依据，删除草稿仍须移除对应的原片段。
    original: Arc<BTreeMap<String, EditableClip>>,
    saved_cinematic_clips: Arc<Vec<SavedCinematicClip>>,
    has_saved_animation: bool,
    available: bool,
    pub(crate) dirty: bool,
    // 场景动画读取、网格草稿和保存共用打开时冻结的外链，不在编码时另取磁盘版本。
    external: Option<GlbExternalSnapshot>,
    // 只追踪有键对象的增删；改帧值不会触发通道树的全量重建。
    track_structure_revision: u64,
}

impl SceneMotionDocument {
    #[cfg(any(test, feature = "validation"))]
    pub(crate) fn from_glb(
        path: &Path,
        bytes: Vec<u8>,
        placements: &ScenePlacementsAsset,
    ) -> Result<Self, String> {
        let external = bevy::tasks::block_on(GlbExternalSnapshot::capture_async(path, Arc::new(bytes.clone())))?;
        Self::from_glb_frozen(path, bytes, placements, external)
    }

    pub(crate) fn from_glb_frozen(
        path: &Path,
        bytes: Vec<u8>,
        placements: &ScenePlacementsAsset,
        external: GlbExternalSnapshot,
    ) -> Result<Self, String> {
        let file = MountedFile::from_scene_bytes(path, &bytes)?;
        let glb = external.open_document(bytes)?;
        if glb.read_only { return Err("动画需要可写入的 GLB 缓冲".into()); }
        let ids = placements
            .placements
            .iter()
            .map(|record| record.id.as_str())
            .collect();
        let material_targets = placements.placements.iter().filter(|record| record.asset_target.is_builtin_mesh())
            .map(|record| record.id.as_str()).collect();
        let nodes = glb.inspect_glb(|json, _| placement_nodes(json, &ids));
        let file = MainFile::new(file, &nodes);
        let mut clips = Vec::new();
        let mut original = BTreeMap::new();
        let owned: Vec<_> = glb
            .clips
            .iter()
            .filter(|clip| {
                glb.clip_extra(clip.source_index, OWNER)
                    .and_then(Value::as_bool)
                    == Some(true)
            })
            .collect();
        // 旧文件保持原来的首个可编辑片段选择。新保存明确标记全部归属片段。
        let candidates = if owned.is_empty() {
            active_clip(&glb, &nodes).into_iter().collect()
        } else {
            owned
        };
        let editable_slots: HashSet<_> = candidates.iter().map(|clip| clip.source_index).collect();
        for clip in candidates {
            let index = clip.source_index;
            let id = glb
                .clip_extra(index, CLIP_ID)
                .and_then(Value::as_str)
                .filter(|id| valid_text(id))
                .map_or_else(|| format!("scene-clip-{index}"), str::to_owned);
            let materials = glb.clip_extra(index, MATERIALS).map(SceneMotionMaterialTracks::deserialize)
                .transpose().map_err(|error| format!("场景动画材质无效：{error}"))?.unwrap_or_default();
            let duration_seconds = glb
                .clip_extra(index, DURATION)
                .and_then(Value::as_f64)
                .map(|value| value as f32)
                .filter(|value| value.is_finite() && *value > 0.0)
                .unwrap_or(0.0)
                // 与运行时一样只计算参与当前场景的摆放轨道；未接管的骨骼等通道
                // 保留原数据，但不能在裁剪片段重开时把时长重新拉长。
                .max(clip.channels.iter().filter(|c| nodes.contains_key(&c.node)
                    && matches!(c.path.as_str(), "translation" | "rotation" | "scale"))
                    .filter_map(|c| c.keys.last()).map(|key| key.time).fold(0.0, f32::max))
                .max(material_end(&materials, &ids)?);
            let duration_seconds = if duration_seconds > 0.0 { duration_seconds } else { 1.0 / 30.0 };
            let playback = glb
                .clip_extra(index, PLAYBACK)
                .cloned()
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default();
            let auto_play = glb
                .clip_extra(index, AUTO_PLAY)
                .and_then(Value::as_bool)
                .unwrap_or_default();
            let timing = SceneMotionTiming {
                duration_seconds,
                playback,
                auto_play,
            };
            let mut item = SceneClip::empty(id.clone(), clip.name.clone(), timing);
            if let Some(raw) = glb.clip_extra(index, TRIGGERS) {
                let regions: Vec<MotionRegion> = serde_json::from_value(raw.clone()).map_err(|e| format!("动画触发区域无效：{e}"))?;
                if regions.iter().any(|r| !r.valid()) { return Err("动画触发区域的坐标或尺寸无效".into()); }
                item.regions = Arc::new(regions);
            }
            item.source_id = Some(id.clone());
            item.tracks = Arc::new(read_tracks(&glb, Some(clip), &nodes, timing, materials, &ids, &material_targets));
            let binding = glb.inspect_glb(|json, _| {
                EditableClip::read(json, index, |node| nodes.get(&node).map(String::as_str))
            });
            if original.insert(id, binding).is_some() {
                return Err("主场景 GLB 的动画片段 ID 重复".into());
            }
            clips.push(item);
        }
        let empty = glb.inspect_glb(|json, _| load_drafts(json, placements.scene_id.as_str()));
        for (index, empty) in empty.into_iter().enumerate() {
            let id = empty
                .id
                .filter(|id| valid_text(id))
                .unwrap_or_else(|| format!("scene-draft-{index}"));
            if clips.iter().any(|clip| clip.id == id) {
                return Err("主场景的空动画片段 ID 重复".into());
            }
            let mut timing = empty.timing;
            timing.duration_seconds = timing.duration_seconds.max(material_end(&empty.feathrise_material_tracks, &ids)?);
            let mut item = SceneClip::empty(id, empty.name, timing);
            if empty.regions.iter().any(|r| !r.valid()) { return Err("动画草稿含无效触发区域".into()); }
            item.regions = Arc::new(empty.regions);
            item.tracks = Arc::new(read_tracks(&glb, None, &nodes, timing, empty.feathrise_material_tracks, &ids, &material_targets));
            clips.push(item);
        }
        let active = (!clips.is_empty()).then_some(0);
        let directory = ClipDirectory::from_file(&file, &original, &clips);
        let has_saved_animation = !editable_slots.is_empty() || directory.foreign_count() != 0
            || clips.iter().any(|clip| !clip.tracks.is_empty());
        let saved_cinematic_clips = saved_cinematic_clips(&clips);
        Ok(Self {
            source: Arc::new(()),
            clips: Arc::new(SceneClips { items: clips, directory }),
            active,
            file: Some(file),
            original: Arc::new(original),
            saved_cinematic_clips,
            has_saved_animation,
            available: true,
            dirty: false,
            external: Some(external),
            track_structure_revision: 0,
        })
    }

    pub(crate) fn available(&self) -> bool {
        self.available
    }
    pub(crate) fn has_saved_animation(&self) -> bool {
        self.has_saved_animation
    }
    pub(crate) fn clip_count(&self) -> usize {
        self.clips.items.len()
    }
    pub(crate) fn foreign_clip_count(&self) -> usize {
        self.clips.directory.foreign_count()
    }
    pub(crate) fn foreign_clip_by_source(&self, source: usize) -> Option<&str> {
        self.clips.directory.foreign_by_source(source)
    }
    pub(crate) fn main_file(&self) -> Option<&Arc<MainFile>> { self.file.as_ref() }

    /// 表面编辑和未挂接节点清理只同步节点目录，保留其他动画及撤销记录。
    pub(crate) fn set_main_file(&mut self, file: Option<Arc<MainFile>>) { self.file = file; }
    pub(crate) fn tree_clip_count(&self) -> usize { self.clips.directory.len() }
    pub(crate) fn tree_clip_at(&self, visible: usize) -> Option<SceneTreeClip<'_>> {
        self.clips.directory.at(visible, &self.clips.items)
    }
    pub(crate) fn clip_at(&self, index: usize) -> Option<(&str, &str)> {
        let clip = self.clips.items.get(index)?;
        Some((&clip.id, &clip.name))
    }

    /// 复用文件目录字段，场景片段的统计以当前已键控轨道为准，包含 GLB extras 中的材质通道。
    pub(crate) fn tree_clip_properties(&self, index: usize) -> Option<(Option<usize>, feathrise_editor_animation_model::request::GlbTreeProperties)> {
        use feathrise_editor_animation_model::request::GlbTreeProperties;
        let clip = self.clips.items.get(index)?;
        let source = self.original.get(&clip.id).map(|original| original.source_index);
        let channels: usize = clip.tracks.iter().map(|track| {
            [&track.position, &track.rotation, &track.scale, &track.material.color, &track.material.roughness]
                .into_iter().filter(|keys| !keys.is_empty()).count()
        }).sum();
        let mut properties = source.filter(|_| !clip.keys_changed)
            .and_then(|raw| self.file.as_ref()?.clip_properties(raw))
            .unwrap_or_else(|| GlbTreeProperties {
                name: clip.name.clone(), kind: "动画片段", section: "片段属性", local: None,
                fields: vec![("时长", String::new()), ("通道", String::new()), ("摆放轨道", format!("{} 条", clip.tracks.len())),
                    ("片段 ID", clip.id.clone())], action: Some(feathrise_editor_animation_model::request::GlbTreeAction::OpenClip),
            });
        properties.name.clone_from(&clip.name);
        for (field, value) in &mut properties.fields {
            *value = match *field {
                "时长" => format!("{:.3} 秒", clip.timing.duration_seconds),
                "通道" => format!("{channels} 条"),
                "目标节点" => format!("{} 个", clip.tracks.len()),
                _ => continue,
            };
        }
        Some((source, properties))
    }
    pub(crate) fn tree_properties_for(&self, id: &str) -> Option<(Option<usize>, feathrise_editor_animation_model::request::GlbTreeProperties)> {
        self.tree_clip_properties(self.index(id)?)
    }
    pub(crate) fn clips(&self) -> impl Iterator<Item = (&str, &str)> {
        self.clips.items
            .iter()
            .map(|clip| (clip.id.as_str(), clip.name.as_str()))
    }

    pub(crate) fn cinematic_clip_count(&self) -> usize {
        self.saved_cinematic_clips.len()
    }

    pub(crate) fn cinematic_clip_at(&self, index: usize) -> Option<(&str, &str)> {
        let clip = self.saved_cinematic_clips.get(index)?;
        Some((&clip.id, &clip.name))
    }

    fn saved_cinematic_clip(&self, id: &str) -> Option<&SavedCinematicClip> {
        let index = self.saved_cinematic_clips.binary_search_by(|clip| clip.id.as_str().cmp(id)).ok()?;
        self.saved_cinematic_clips.get(index)
    }

    pub(crate) fn cinematic_clip_name(&self, id: &str) -> Option<&str> {
        self.saved_cinematic_clip(id).map(|clip| clip.name.as_str())
    }

    pub(crate) fn cinematic_clip(&self, id: &str) -> Option<(SceneMotionTiming, &[Arc<SceneMotionTrack>])> {
        let clip = self.saved_cinematic_clip(id)?;
        Some((clip.timing, clip.tracks.as_slice()))
    }
    fn index(&self, id: &str) -> Option<usize> {
        self.clips.items.iter().position(|clip| clip.id == id)
    }
    fn active(&self) -> Option<&SceneClip> {
        self.clips.items.get(self.active?)
    }
    pub(crate) fn active_clip_index(&self) -> Option<usize> { self.active }
    pub(crate) fn active_clip_id(&self) -> Option<&str> {
        self.active().map(|clip| clip.id.as_str())
    }
    pub(crate) fn clip_name(&self) -> Option<&str> {
        self.active().map(|clip| clip.name.as_str())
    }
    pub(crate) fn clip_name_for(&self, id: &str) -> Option<&str> {
        self.clip_at(self.index(id)?).map(|(_, name)| name)
    }

    pub(crate) fn select_clip(&mut self, id: &str) -> bool {
        self.index(id).is_some_and(|index| self.select_clip_at(index))
    }

    /// 时间轴已经持有当前目录的下标，前后切片无需重新遍历名称或 ID。
    pub(crate) fn select_clip_at(&mut self, index: usize) -> bool {
        if index >= self.clips.items.len() { return false; }
        self.active = Some(index);
        true
    }

    pub(crate) fn timing(&self) -> SceneMotionTiming {
        self.active()
            .map_or_else(SceneMotionTiming::default, |clip| clip.timing)
    }

    pub(crate) fn clip_regions_at(&self, index: usize) -> &[MotionRegion] {
        self.clips.items.get(index).map_or(&[], |clip| clip.regions.as_slice())
    }

    #[cfg(any(test, feature = "validation"))]
    pub(crate) fn regions(&self, id: &str) -> Option<&[MotionRegion]> {
        Some(self.clip_regions_at(self.index(id)?))
    }

    /// 历史核对原位置和原值。移除后的撤销需按原下标插回，以保留相邻区域的顺序。
    pub(crate) fn change_region(
        &mut self, id: &str, index: usize, before: Option<MotionRegion>, after: Option<MotionRegion>,
    ) -> Result<(), String> {
        let clip = self.require_index(id)?;
        let regions = &mut Arc::make_mut(&mut self.clips).items[clip].regions;
        if index > regions.len()
            || before.is_some() && regions.get(index).copied() != before
            || after.is_some_and(|r| !r.valid())
        {
            return Err("动画触发区域已改变或尺寸无效".into());
        }
        let regions = Arc::make_mut(regions);
        match (before, after) {
            (Some(_), Some(value)) => regions[index] = value,
            (Some(_), None) => { regions.remove(index); }
            (None, Some(value)) => regions.insert(index, value),
            (None, None) => return Ok(()),
        }
        self.dirty = true;
        Ok(())
    }
    pub(crate) fn timing_for(&self, id: &str) -> Option<SceneMotionTiming> {
        Some(self.clips.items[self.index(id)?].timing)
    }
    pub(crate) fn set_timing(&mut self, timing: SceneMotionTiming) {
        if let Some(index) = self.active {
            Arc::make_mut(&mut self.clips).items[index].timing = timing;
            self.dirty = true;
        }
    }
    pub(crate) fn set_timing_for(
        &mut self,
        id: &str,
        timing: SceneMotionTiming,
    ) -> Result<(), String> {
        let index = self.require_index(id)?;
        Arc::make_mut(&mut self.clips).items[index].timing = timing;
        self.dirty = true;
        Ok(())
    }

    pub(crate) fn get(&self, placement: &str) -> Option<&SceneMotionTrack> {
        self.active()?.track(placement)
    }
    pub(crate) fn shared_track(&self, placement: &str) -> Option<Arc<SceneMotionTrack>> {
        let clip = self.active()?;
        Some(clip.tracks[clip.find_track(placement).ok()?].clone())
    }
    #[cfg(any(test, feature = "validation"))]
    pub(crate) fn get_for(&self, id: &str, placement: &str) -> Option<&SceneMotionTrack> {
        self.clips.items.get(self.index(id)?)?.track(placement)
    }
    /// 后台构建通道树只借用不可变快照，不在输入帧复制全部轨道。
    pub(crate) fn track_snapshot(&self) -> Option<(u64, Arc<Vec<Arc<SceneMotionTrack>>>)> {
        Some((self.track_structure_revision, self.active()?.tracks.clone()))
    }
    pub(crate) fn tracks(&self) -> impl Iterator<Item = &SceneMotionTrack> {
        self.active()
            .into_iter()
            .flat_map(|clip| clip.tracks.iter().map(Arc::as_ref))
    }
    /// 烘焙摆放变换前检查所有片段；只有变换曲线会与烘焙冲突。
    pub(crate) fn has_transform_track(&self, placement: &str) -> bool {
        self.clips.items
            .iter()
            .any(|clip| clip.track(placement).is_some_and(SceneMotionTrack::has_transform_keys))
    }
    #[cfg(any(test, feature = "validation"))]
    pub(crate) fn replace(&mut self, placement: &str, track: Option<SceneMotionTrack>) {
        let id = self.active_clip_id().expect("夹具片段").to_owned();
        let (_, before) = self.track_snapshot().unwrap();
        let mut after = before.clone();
        let rows = Arc::make_mut(&mut after);
        let slot = rows.binary_search_by(|row| row.placement_id.as_str().cmp(placement));
        let track = track.filter(|t| !t.is_empty()).map(|mut row| { row.placement_id = placement.to_owned(); row });
        match (slot, track) {
            (Ok(i), Some(row)) => rows[i] = Arc::new(row),
            (Err(i), Some(row)) => rows.insert(i, Arc::new(row)),
            (Ok(i), None) => { rows.remove(i); }
            (Err(_), None) => return,
        }
        self.replace_tracks(&id, &before, &after, None).unwrap();
    }
    /// 关键帧任务、撤销及重做按同一来源交换轨道表。保留相同对象数的编辑不会重排通道树。
    pub(crate) fn replace_tracks(&mut self, id: &str, expected: &Tracks, replacement: &Tracks,
        duration: Option<(f32, f32)>) -> Result<(), String> {
        let index = self.require_index(id)?;
        let clip = &mut Arc::make_mut(&mut self.clips).items[index];
        if !Arc::ptr_eq(&clip.tracks, expected) || duration.is_some_and(|(from, _)| from != clip.timing.duration_seconds) {
            return Err("场景动画已变化，请重新选择关键帧".into());
        }
        if expected.len() != replacement.len() {
            self.track_structure_revision = self.track_structure_revision.wrapping_add(1);
        }
        if let Some((_, to)) = duration { clip.timing.duration_seconds = to; }
        clip.tracks = replacement.clone();
        clip.keys_changed = true;
        self.dirty = true;
        Ok(())
    }


    fn require_index(&self, id: &str) -> Result<usize, String> {
        self.index(id).ok_or_else(|| "场景动画片段已变化".into())
    }

    fn add(&mut self, clip: SceneClip) -> SceneMotionClipChange {
        let clips = Arc::make_mut(&mut self.clips);
        let index = clips.items.len();
        clips.items.push(clip.clone());
        clips.directory.inserted(index, None);
        self.active = Some(index);
        self.dirty = true;
        SceneMotionClipChange {
            clip,
            index,
            added: true,
        }
    }
    pub(crate) fn create(&mut self, name: &str) -> Result<SceneMotionClipChange, String> {
        if !self.available {
            return Err("当前场景没有可编辑的主 GLB".into());
        }
        let name = name.trim();
        if !valid_text(name) {
            return Err("请输入有效的动画名称".into());
        }
        let name = self.unique_name(name);
        Ok(self.add(SceneClip::empty(
            new_scene_clip_id(),
            name,
            SceneMotionTiming::default(),
        )))
    }
    fn copied_clip(&self, id: &str, suffix: &str) -> Result<SceneClip, String> {
        let mut clip = self.clips.items[self.require_index(id)?].clone();
        clip.id = new_scene_clip_id();
        clip.name = self.unique_name(&format!("{}{suffix}", clip.name));
        // 新动作默认由作者明确触发，避免复制自动片段时干扰当前机关。
        clip.timing.auto_play = false;
        clip.regions = Arc::default();
        Ok(clip)
    }
    pub(super) fn duplicate(&mut self, id: &str) -> Result<SceneMotionClipChange, String> {
        let clip = self.copied_clip(id, " 副本")?;
        Ok(self.add(clip))
    }
    fn unique_name(&self, base: &str) -> String {
        let used = self.clips().map(|(_, name)| name).collect::<HashSet<_>>();
        if !used.contains(base) {
            return base.into();
        }
        (2..)
            .map(|index| format!("{base} {index}"))
            .find(|name| !used.contains(name.as_str()))
            .unwrap()
    }
    pub(crate) fn rename(
        &mut self,
        id: &str,
        name: &str,
    ) -> Result<Option<(String, String)>, String> {
        let index = self.require_index(id)?;
        let name = name.trim();
        if !valid_text(name) {
            return Err("请输入有效的动画名称".into());
        }
        let old = &mut Arc::make_mut(&mut self.clips).items[index].name;
        if *old == name {
            return Ok(None);
        }
        self.dirty = true;
        Ok(Some((
            std::mem::replace(old, name.to_owned()),
            name.to_owned(),
        )))
    }
    pub(super) fn remove(&mut self, id: &str) -> Result<SceneMotionClipChange, String> {
        let index = self.require_index(id)?;
        let clip = self.remove_at(index);
        Ok(SceneMotionClipChange {
            clip,
            index,
            added: false,
        })
    }
    fn remove_at(&mut self, index: usize) -> SceneClip {
        let clips = Arc::make_mut(&mut self.clips);
        clips.directory.removed(index);
        self.active = self.active.and_then(|active| {
            if active == index {
                None
            } else {
                Some(active - usize::from(active > index))
            }
        });
        self.dirty = true;
        clips.items.remove(index)
    }
    pub(crate) fn apply_clip_history(
        &mut self,
        change: &SceneMotionClipChange,
        undoing: bool,
    ) -> Result<(), String> {
        if change.added != undoing {
            if self.index(&change.clip.id).is_some() || change.index > self.clips.items.len() {
                return Err("场景动画列表已变化，无法恢复该片段".into());
            }
            if let Some(active) = &mut self.active {
                *active += usize::from(*active >= change.index);
            }
            let clips = Arc::make_mut(&mut self.clips);
            clips.items.insert(change.index, change.clip.clone());
            clips.directory.inserted(change.index, self.original.get(&change.clip.id).map(|clip| clip.source_index));
            self.active = self.active.or(Some(change.index));
            self.dirty = true;
        } else {
            let index = self.require_index(&change.clip.id)?;
            self.remove_at(index);
        }
        Ok(())
    }

    /// 整份场景保存只复制和重写一次 GLB，其他文件动画和原始缓冲按原样带回。
    pub(crate) fn encode_glb(
        &self,
        path: &Path,
        bytes: Vec<u8>,
        placements: &ScenePlacementsAsset,
        placements_changed: bool,
    ) -> Result<(Vec<u8>, Self), String> {
        let glb = if let Some(external) = &self.external {
            let document = external.open_document(bytes)?;
            if document.read_only { return Err("动画需要可写入的 GLB 缓冲".into()); }
            document
        } else {
            AnimationDocument::from_glb_bytes(path, bytes)?
        };
        let ids: HashSet<_> = placements
            .placements
            .iter()
            .map(|record| record.id.as_str())
            .collect();
        let nodes = glb.inspect_glb(|json, _| placement_nodes(json, &ids));
        let target_nodes: BTreeMap<_, _> = nodes
            .iter()
            .map(|(&node, id)| (id.as_str(), node))
            .collect();
        let scene_id = placements.scene_id.as_str();
        let marker = glb
            .inspect_glb(|json, _| scene_marker(json, scene_id))
            .ok_or("场景 GLB 根身份已变化")?;
        let retain_geometry = glb.inspect_glb(|json, bin| {
            json["nodes"][marker]["extras"]["feathrise_geometry_hash"]
                .as_str()
                .is_some_and(|hash| feathrise_editor_animation_model::data::GlbStructure::scene_geometry_hash(json, bin) == hash)
        });
        let bindings = glb.inspect_glb(|json, _| self.bindings(json, &nodes, placements_changed));
        let original_slots: BTreeMap<_, _> =
            bindings.iter().map(|(&id, &index)| (index, id)).collect();

        let mut saved = self.clone();
        // 保存回执由 worker 物化独立列表，归还保存门时不与待退役旧文档共享写侧。
        let mut clips = self.clips.items.clone();
        let mut encoded = Vec::new();
        let mut plan = Vec::with_capacity(clips.len());
        let mut colliders = BTreeMap::new();
        for item in &mut clips {
            let source = item
                .source_id
                .as_deref()
                .and_then(|id| bindings.get(id).copied());
            let slot = bindings.get(item.id.as_str()).copied();
            let last_material = item.tracks.iter().filter(|track| ids.contains(track.placement_id.as_str()))
                .map(|track| track.material.end_seconds()).fold(0.0, f32::max);
            let duration = item.timing.duration_seconds;
            if !duration.is_finite() || duration <= 0.0 || duration + 1e-6 < last_material {
                return Err("场景动画结束帧必须容纳所有关键帧".into());
            }
            let rebuilt = if item.keys_changed || source.is_none() {
                let mut clip = Clip {
                    name: item.name.clone(),
                    source_index: 0,
                    channels: Vec::new(),
                };
                for track in item.tracks.iter() {
                    if let Some(&node) = target_nodes.get(track.placement_id.as_str()) {
                        append_track(&mut clip, &glb, node, track)?;
                    }
                }
                if duration + 1e-6 < clip.duration() {
                    return Err("场景动画结束帧必须容纳所有关键帧".into());
                }
                if !clip.channels.is_empty() {
                    encoded.push(clip);
                    true
                } else {
                    false
                }
            } else {
                false
            };
            for track in item.tracks.iter() {
                if let Some(&node) = target_nodes.get(track.placement_id.as_str()) {
                    let collider = colliders.entry(node).or_insert(None);
                    if collider.is_none() && track.has_transform_keys() {
                        *collider = track.collider;
                    }
                }
            }
            plan.push((slot, source, item.keys_changed, rebuilt));
            if item.tracks.iter().any(|track| !ids.contains(track.placement_id.as_str())) {
                Arc::make_mut(&mut item.tracks).retain(|track| ids.contains(track.placement_id.as_str()));
            }
            item.keys_changed = false;
        }

        let bytes = glb.encode_scene_clips(
            encoded.iter().map(|clip| (clip, json!({}))),
            |json, bin, encoded| {
                let root = json.as_object_mut().ok_or("场景 GLB 结构无效")?;
                let original = root
                    .remove("animations")
                    .and_then(|value| match value {
                        Value::Array(entries) => Some(entries),
                        _ => None,
                    })
                    .unwrap_or_default();
                let mut replacements = BTreeMap::new();
                let mut appended = Vec::new();
                let mut empty = Vec::new();
                let mut encoded = encoded.into_iter();
                for (item, (slot, source, edited, rebuilt)) in clips.iter().zip(plan) {
                    let materials: BTreeMap<_, _> = item.tracks.iter().filter(|track| !track.material.is_empty())
                        .map(|track| (track.placement_id.as_str(), &track.material)).collect();
                    let raw = source.and_then(|index| original.get(index)).cloned();
                    let entry = if edited || source.is_none() {
                        merge_channels(
                            raw,
                            rebuilt.then(|| encoded.next().expect("已编码片段顺序匹配")),
                            &nodes,
                        )?
                    } else {
                        raw
                    };
                    if let Some(mut entry) = entry {
                        update_entry(&mut entry, item)?;
                        if materials.is_empty() {
                            entry["extras"].as_object_mut().expect("已准备动画属性").remove(MATERIALS);
                        } else {
                            entry["extras"][MATERIALS] = json!(materials);
                        }
                        if let Some(slot) = slot {
                            replacements.insert(slot, entry);
                        } else {
                            appended.push(entry);
                        }
                    } else {
                        // 纯材质片段也由自身片段 ID 标识。没有节点通道时写入原场景根片段目录。
                        let mut draft = json!(EmptySceneAnimation {
                            id: Some(item.id.clone()),
                            name: item.name.clone(),
                            timing: item.timing,
                            regions: item.regions.as_ref().clone(),
                            feathrise_material_tracks: SceneMotionMaterialTracks::new(),
                        });
                        if !materials.is_empty() { draft[MATERIALS] = json!(materials); }
                        empty.push(draft);
                    }
                }
                let animations: Vec<_> = original
                    .into_iter()
                    .enumerate()
                    .filter_map(|(slot, entry)| {
                        replacements
                            .remove(&slot)
                            .or_else(|| (!original_slots.contains_key(&slot)).then_some(entry))
                    })
                    .chain(appended)
                    .collect();
                saved.has_saved_animation = !animations.is_empty()
                    || empty.iter().any(|entry| entry.get(MATERIALS).is_some());
                if !animations.is_empty() {
                    root.insert("animations".into(), Value::Array(animations));
                }

                for (node, collider) in colliders {
                    if let Some(extras) = json["nodes"][node]["extras"].as_object_mut() {
                        if let Some(collider) = collider {
                            extras.insert(COLLIDER.into(), json!(collider));
                        } else {
                            extras.remove(COLLIDER);
                        }
                    }
                }
                if retain_geometry {
                    refresh_geometry_hash(json, bin, marker);
                }
                let extras = json["nodes"][marker]["extras"]
                    .as_object_mut()
                    .ok_or("场景 GLB 根属性无效")?;
                extras.insert(OWNER.into(), json!(true));
                extras.remove(SCENE_ANIMATION_DRAFT_EXTRA);
                extras.remove(DRAFTS);
                if empty.len() == 1 {
                    extras.insert(SCENE_ANIMATION_DRAFT_EXTRA.into(), json!(&empty[0]));
                } else if !empty.is_empty() {
                    extras.insert(DRAFTS.into(), json!(empty));
                }

                let original: BTreeMap<_, _> = json["animations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter(|(_, entry)| entry["extras"][OWNER].as_bool() == Some(true))
                    .filter_map(|(index, entry)| {
                        Some((
                            entry["extras"][CLIP_ID].as_str()?.to_owned(),
                            EditableClip::read(json, index, |node| {
                                nodes.get(&node).map(String::as_str)
                            }),
                        ))
                    })
                    .collect();
                for item in &mut clips {
                    item.source_id = original.contains_key(&item.id).then(|| item.id.clone());
                }
                saved.original = Arc::new(original);
                saved.dirty = false;
                Ok(())
            },
        )?;
        let file = MainFile::new_with_previous(MountedFile::from_scene_bytes(path, &bytes)?, &nodes, self.file.as_deref());
        let directory = ClipDirectory::from_file(&file, &saved.original, &clips);
        saved.file = Some(file);
        saved.saved_cinematic_clips = saved_cinematic_clips(&clips);
        saved.clips = Arc::new(SceneClips { items: clips, directory });
        Ok((bytes, saved))
    }

    /// 即使文件没有动画，保存后的节点、网格及灯光目录也必须与实际写出的 GLB 同步。
    pub(crate) fn refresh_file(&self, path: &Path, bytes: &[u8], placements: &ScenePlacementsAsset) -> Result<Self, String> {
        let glb = Glb::from_slice(bytes).map_err(|error| error.to_string())?;
        let json: Value = serde_json::from_slice(&glb.json).map_err(|error| error.to_string())?;
        let mut saved = self.clone();
        let ids = placements.placements.iter().map(|record| record.id.as_str()).collect();
        let file = MainFile::new_with_previous(MountedFile::from_scene_bytes(path, bytes)?,
            &placement_nodes(&json, &ids), self.file.as_deref());
        // 仅保存摆放时也生成独占片段快照，避免下一帧普通编辑复制整张片段表。
        let clips = self.clips.items.clone();
        let directory = ClipDirectory::from_file(&file, &saved.original, &clips);
        saved.has_saved_animation = file.animation_names().next().is_some()
            || clips.iter().any(|clip| !clip.tracks.is_empty());
        saved.clips = Arc::new(SceneClips { items: clips, directory });
        saved.file = Some(file);
        Ok(saved)
    }

    fn bindings<'a>(
        &'a self,
        json: &Value,
        nodes: &BTreeMap<usize, String>,
        placements_changed: bool,
    ) -> BTreeMap<&'a str, usize> {
        let explicit: BTreeMap<_, _> = json["animations"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(_, clip)| clip["extras"][OWNER].as_bool() == Some(true))
            .filter_map(|(index, clip)| Some((clip["extras"][CLIP_ID].as_str()?, index)))
            .collect();
        let ids = nodes.values().map(String::as_str).collect();
        self.original
            .iter()
            .filter_map(|(id, old)| {
                let index = explicit.get(id.as_str()).copied().or_else(|| {
                    if !placements_changed {
                        return Some(old.source_index);
                    }
                    old.rebind(json, |node| nodes.get(&node).map(String::as_str), &ids)
                        .map(|clip| clip.source_index)
                })?;
                Some((id.as_str(), index))
            })
            .collect()
    }
}

fn valid_text(text: &str) -> bool {
    !text.trim().is_empty() && !text.chars().any(char::is_control)
}

fn load_drafts(json: &Value, scene_id: &str) -> Vec<EmptySceneAnimation> {
    let Some(marker) = scene_marker(json, scene_id) else {
        return Vec::new();
    };
    if let Some(entries) = json["nodes"][marker]["extras"][DRAFTS].as_array() {
        return entries
            .iter()
            .filter_map(|value| EmptySceneAnimation::deserialize(value).ok())
            .filter(|entry| {
                valid_text(&entry.name)
                    && entry.timing.duration_seconds.is_finite()
                    && entry.timing.duration_seconds > 0.0
            })
            .collect();
    }
    read_empty_clip(json, scene_id).into_iter().collect()
}

fn material_end(materials: &SceneMotionMaterialTracks, ids: &HashSet<&str>) -> Result<f32, String> {
    let mut end: f32 = 0.0;
    for (id, track) in materials.iter().filter(|(id, _)| ids.contains(id.as_str())) {
        track.validate().map_err(|error| format!("摆放 {id}：{error}"))?;
        end = end.max(track.end_seconds());
    }
    Ok(end)
}

fn read_tracks(
    glb: &AnimationDocument,
    clip: Option<&Clip>,
    nodes: &BTreeMap<usize, String>,
    timing: SceneMotionTiming,
    materials: SceneMotionMaterialTracks,
    ids: &HashSet<&str>,
    material_targets: &HashSet<&str>,
) -> Vec<Arc<SceneMotionTrack>> {
    let new_track = |id: &str| SceneMotionTrack {
        placement_id: id.to_owned(),
        duration_seconds: timing.duration_seconds,
        playback: timing.playback,
        position: Vec::new(),
        rotation: Vec::new(),
        scale: Vec::new(),
        material: Default::default(),
        curves: Default::default(),
        supports_material: material_targets.contains(id),
        collider: None,
    };
    let mut tracks: BTreeMap<_, _> = materials.into_iter().filter_map(|(id, material)| {
        (ids.contains(id.as_str()) && !material.is_empty())
            .then(|| (id.clone(), SceneMotionTrack { material, ..new_track(&id) }))
    }).collect();
    for channel in clip.into_iter().flat_map(|clip| &clip.channels) {
        let Some(id) = nodes
            .get(&channel.node)
            .filter(|_| matches!(channel.path.as_str(), "translation" | "rotation" | "scale"))
        else {
            continue;
        };
        let track = tracks
            .entry(id.clone())
            .or_insert_with(|| new_track(id));
        if !track.has_transform_keys() {
            track.collider = glb.node_extra(channel.node, COLLIDER)
                .and_then(|value| SceneMotionCollider::deserialize(value).ok());
        }
        let (path, keys) = match channel.path.as_str() {
            "rotation" => ("rotation", &mut track.rotation),
            "scale" => ("scale", &mut track.scale),
            _ => ("translation", &mut track.position),
        };
        *keys = project_channel(channel);
        // 欧拉角无法还原原始四元数的符号，插值和切线也不在 XYZ 投影中。
        if path == "rotation" || channel.interpolation != "LINEAR" {
            track.curves.insert(path, Arc::new(channel.clone()));
        }
    }
    tracks
        .into_values()
        .filter(|track| !track.is_empty())
        .map(Arc::new)
        .collect()
}

fn append_track(
    clip: &mut Clip,
    glb: &AnimationDocument,
    node: usize,
    track: &SceneMotionTrack,
) -> Result<(), String> {
    track.validate()?;
    for (path, keys) in [
        ("translation", &track.position),
        ("rotation", &track.rotation),
        ("scale", &track.scale),
    ] {
        if keys.is_empty() {
            continue;
        }
        // 以当前作者通道为准，不能按投影键值相同推断切线或插值未变。
        let mut channel = track.curve(path).cloned().unwrap_or_else(|| SceneMotionTrack::linear_curve(path, keys));
        channel.node = node;
        channel.node_name.clone_from(&glb.nodes[node].name);
        clip.push_existing_channel(channel)?;
    }
    Ok(())
}

/// 合并作者轨道时只替换摆放的 TRS，原片段的骨骼、形态键及扩展通道仍指向原采样器。
fn merge_channels(
    mut raw: Option<Value>,
    encoded: Option<Value>,
    nodes: &BTreeMap<usize, String>,
) -> Result<Option<Value>, String> {
    let Some(mut original) = raw.take() else {
        return Ok(encoded);
    };
    let fields = original.as_object_mut().ok_or("场景动画源片段无效")?;
    let mut channels = fields
        .remove("channels")
        .and_then(|value| match value {
            Value::Array(entries) => Some(entries),
            _ => None,
        })
        .unwrap_or_default();
    channels.retain(|channel| {
        let target = &channel["target"];
        let node = target["node"]
            .as_u64()
            .and_then(|node| usize::try_from(node).ok());
        !node.is_some_and(|node| nodes.contains_key(&node))
            || !matches!(
                target["path"].as_str(),
                Some("translation" | "rotation" | "scale")
            )
    });
    // 只保留未改轨道实际使用的原采样器，连续保存不会重复累积失去通道的条目。
    let samplers = fields
        .get_mut("samplers")
        .and_then(Value::as_array_mut)
        .ok_or("场景动画原采样器无效")?;
    let previous = std::mem::take(samplers);
    let mut remap = BTreeMap::new();
    for channel in &mut channels {
        let index = channel["sampler"]
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .filter(|&index| index < previous.len())
            .ok_or("场景动画原采样器索引无效")?;
        let mapped = remap.entry(index).or_insert_with(|| {
            let next = samplers.len();
            samplers.push(previous[index].clone());
            next
        });
        channel["sampler"] = json!(*mapped);
    }
    if let Some(encoded) = encoded {
        let offset = samplers.len();
        samplers.extend(
            encoded["samplers"]
                .as_array()
                .into_iter()
                .flatten()
                .cloned(),
        );
        for mut channel in encoded["channels"]
            .as_array()
            .into_iter()
            .flatten()
            .cloned()
        {
            let index = channel["sampler"].as_u64().ok_or("动画采样器索引无效")?;
            channel["sampler"] = json!(index + offset as u64);
            channels.push(channel);
        }
    }
    if channels.is_empty() {
        return Ok(None);
    }
    fields.insert("channels".into(), Value::Array(channels));
    Ok(Some(original))
}

fn update_entry(entry: &mut Value, item: &SceneClip) -> Result<(), String> {
    let fields = entry.as_object_mut().ok_or("场景动画条目无效")?;
    fields.insert("name".into(), json!(item.name));
    let previous = fields.entry("extras").or_insert_with(|| json!({}));
    if !previous.is_object() {
        let preserved = std::mem::take(previous);
        *previous = json!({"feathrise_source_extras": preserved});
    }
    let SceneMotionTiming {
        duration_seconds,
        playback,
        auto_play,
    } = item.timing;
    let extras = previous
        .as_object_mut()
        .expect("已确保动画属性是 JSON 对象");
    for (key, value) in [
        (OWNER, json!(true)),
        (CLIP_ID, json!(item.id)),
        (DURATION, json!(duration_seconds)),
        (PLAYBACK, json!(playback)),
        (AUTO_PLAY, json!(auto_play)),
    ] {
        extras.insert(key.into(), value);
    }
    if item.regions.is_empty() { extras.remove(TRIGGERS); }
    else { extras.insert(TRIGGERS.into(), json!(item.regions.as_slice())); }
    Ok(())
}

impl super::super::EditorAuthoringSession {
    fn scene_motion(&mut self) -> Result<&mut SceneMotionDocument, String> {
        self.draft
            .as_mut()
            .map(|draft| &mut draft.motion)
            .ok_or_else(|| "当前未加载场景".into())
    }

    fn record_clip_change(&mut self, change: SceneMotionClipChange) -> String {
        let id = change.clip.id.clone();
        self.undo
            .push(super::super::EditorCommand::SceneMotionClipChanged(
                Box::new(change),
            ));
        // 由原输入系统统一将已作废的重做历史移交后台释放。
        id
    }

    pub(crate) fn new_scene_motion_clip(&mut self, name: &str) -> Result<String, String> {
        let change = self.scene_motion()?.create(name)?;
        Ok(self.record_clip_change(change))
    }

    pub(crate) fn duplicate_scene_motion_clip(&mut self, id: &str) -> Result<String, String> {
        let change = self.scene_motion()?.duplicate(id)?;
        Ok(self.record_clip_change(change))
    }

    pub(crate) fn add_trimmed_scene_motion_clip(&mut self, change: SceneMotionClipChange) -> Result<String, String> {
        let motion = self.scene_motion()?;
        motion.apply_clip_history(&change, false)?;
        motion.select_clip(&change.clip.id);
        Ok(self.record_clip_change(change))
    }

    pub(crate) fn remove_scene_motion_clip(&mut self, id: &str) -> Result<(), String> {
        let change = self.scene_motion()?.remove(id)?;
        self.record_clip_change(change);
        Ok(())
    }

    pub(crate) fn rename_scene_motion_clip(&mut self, id: &str, name: &str) -> Result<(), String> {
        if let Some((before, after)) = self.scene_motion()?.rename(id, name)? {
            self.undo
                .push(super::super::EditorCommand::SceneMotionNameChanged {
                    clip_id: id.into(),
                    before,
                    after,
                });
        }
        Ok(())
    }
}
