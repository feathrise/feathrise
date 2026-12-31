//! 主场景多动画目录、独立草稿、历史与保存回执。文件编解码由场景 GLB 库负责。

use super::*;
use feathrise_editor_animation_model::data::{GlbExternalSnapshot, new_scene_clip_id};
use feathrise_editor_documents_model::session::cinematic::SavedClips;
use crate::tree::main_file::MainFile;

#[path = "clip_directory.rs"]
mod directory;
#[path = "retime.rs"]
mod retime;
use directory::ClipDirectory;
pub use directory::SceneTreeClip;

// 轨道按摆放 ID 排序且至少有一个键。总览按下标读取，草稿与片段历史共享未改的轨道。
type Tracks = Arc<Vec<Arc<SceneMotionTrack>>>;

#[derive(Clone)]
pub struct SceneClip {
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
        Self::decoded(id, name, timing, Vec::new(), Vec::new())
    }

    /// 解码器交付独立片段，原槽归属和编辑标记由文档在整表采用时统一设置。
    pub fn decoded(id: String, name: String, timing: SceneMotionTiming,
        tracks: Vec<Arc<SceneMotionTrack>>, regions: Vec<MotionRegion>) -> Self {
        Self {
            id, name, timing, tracks: Arc::new(tracks), regions: Arc::new(regions),
            source_id: None, keys_changed: false,
        }
    }

    pub fn id(&self) -> &str { &self.id }
    pub fn name(&self) -> &str { &self.name }
    pub fn timing(&self) -> SceneMotionTiming { self.timing }
    pub fn tracks(&self) -> &[Arc<SceneMotionTrack>] { &self.tracks }
    pub fn regions(&self) -> &[MotionRegion] { &self.regions }
    pub fn source_id(&self) -> Option<&str> { self.source_id.as_deref() }
    pub fn keys_changed(&self) -> bool { self.keys_changed }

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

#[derive(Default)]
struct CinematicCatalog(Vec<SavedCinematicClip>);

impl CinematicCatalog {
    fn find(&self, id: &str) -> Option<&SavedCinematicClip> {
        let index = self.0.binary_search_by(|clip| clip.id.as_str().cmp(id)).ok()?;
        self.0.get(index)
    }
}

/// 目录和预览读取同一个已保存快照；时间轴仅借用名字，实际轨道留在场景动画域。
impl SavedClips for CinematicCatalog {
    fn count(&self) -> usize { self.0.len() }

    fn at(&self, index: usize) -> Option<(&str, &str)> {
        let clip = self.0.get(index)?;
        Some((&clip.id, &clip.name))
    }

    fn name(&self, id: &str) -> Option<&str> {
        self.find(id).map(|clip| clip.name.as_str())
    }
}

fn saved_cinematic_clips(clips: &[SceneClip]) -> Arc<CinematicCatalog> {
    let mut playable: Vec<_> = clips.iter().filter(|clip| !clip.tracks.is_empty())
        .map(|clip| SavedCinematicClip {
            id: clip.id.clone(),
            name: clip.name.clone(),
            timing: clip.timing,
            tracks: clip.tracks.clone(),
        }).collect();
    playable.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    Arc::new(CinematicCatalog(playable))
}

/// 历史共享轨道，不复制整份 GLB；插入和删除保留目录位置。
#[derive(Clone)]
pub struct SceneMotionClipChange {
    clip: SceneClip,
    index: usize,
    added: bool,
}

#[derive(Clone, Default)]
pub struct SceneMotionDocument {
    /// 项目内同一 GLB 草稿共享来源令牌，重开文件后旧操作与剪贴板自动失效。
    pub source: Arc<()>,
    // 场景保存和 Blender 保存只共享本代片段和目录。原保存门归还前作者不能修改这份内容。
    clips: Arc<SceneClips>,
    active: Option<usize>,
    file: Option<Arc<MainFile>>,
    /// 已读取的文件提供索引和再绑定依据，删除草稿仍须移除对应的原片段。
    original: Arc<BTreeMap<String, EditableClip>>,
    saved_cinematic_clips: Arc<CinematicCatalog>,
    has_saved_animation: bool,
    available: bool,
    pub dirty: bool,
    // 场景动画读取、网格草稿和保存共用打开时冻结的外链，不在编码时另取磁盘版本。
    external: Option<GlbExternalSnapshot>,
    // 只追踪有键对象的增删；改帧值不会触发通道树的全量重建。
    track_structure_revision: u64,
}

/// 保存任务只能借用这次冻结的片段和来源。不可修改活动目录、当前选区或已保存的演出轨道。
pub struct SceneMotionInput<'a> {
    pub clips: &'a [SceneClip],
    pub original: &'a BTreeMap<String, EditableClip>,
    pub external: Option<&'a GlbExternalSnapshot>,
}

impl SceneMotionDocument {
    /// 重开文件分配新来源令牌。沿用旧文件首片段的选择规则，只读片段也计入已保存动画。
    pub fn from_decoded(file: Arc<MainFile>, external: GlbExternalSnapshot,
        original: BTreeMap<String, EditableClip>, clips: Vec<SceneClip>) -> Self {
        let mut document = Self {
            active: (!clips.is_empty()).then_some(0),
            available: true,
            external: Some(external),
            ..Self::default()
        };
        document.adopt_clips(file, original, clips);
        document.has_saved_animation = !document.original.is_empty() || document.foreign_clip_count() != 0
            || document.clips.items.iter().any(|clip| !clip.tracks.is_empty());
        document
    }

    pub fn encoding_input(&self) -> SceneMotionInput<'_> {
        SceneMotionInput {
            clips: &self.clips.items,
            original: &self.original,
            external: self.external.as_ref(),
        }
    }

    /// 保存成功的候选沿用本代令牌与选区。仅在后台物化独立片段表，未变的轨道仍与历史共享。
    pub fn with_encoded_motion(&self, file: Arc<MainFile>, original: BTreeMap<String, EditableClip>,
        ids: &HashSet<&str>, has_saved_animation: bool) -> Self {
        let mut clips = self.clips.items.clone();
        for item in &mut clips {
            if item.tracks.iter().any(|track| !ids.contains(track.placement_id.as_str())) {
                Arc::make_mut(&mut item.tracks).retain(|track| ids.contains(track.placement_id.as_str()));
            }
        }
        let mut saved = self.clone();
        saved.adopt_clips(file, original, clips);
        saved.has_saved_animation = has_saved_animation;
        saved
    }

    fn adopt_clips(&mut self, file: Arc<MainFile>, original: BTreeMap<String, EditableClip>, mut clips: Vec<SceneClip>) {
        for item in &mut clips {
            item.source_id = original.contains_key(&item.id).then(|| item.id.clone());
            item.keys_changed = false;
        }
        self.original = Arc::new(original);
        self.saved_cinematic_clips = saved_cinematic_clips(&clips);
        self.dirty = false;
        self.rebuild_directory(file, clips);
    }

    /// 仅写摆放也要交回独占的片段表，不能清空未提交的编辑或发布新的演出轨道。
    pub fn with_refreshed_file(&self, file: Arc<MainFile>) -> Self {
        let mut saved = self.clone();
        saved.has_saved_animation = file.animation_names().next().is_some()
            || self.clips.items.iter().any(|clip| !clip.tracks.is_empty());
        saved.rebuild_directory(file, self.clips.items.clone());
        saved
    }

    fn rebuild_directory(&mut self, file: Arc<MainFile>, items: Vec<SceneClip>) {
        let directory = ClipDirectory::from_file(&file, &self.original, &items);
        self.clips = Arc::new(SceneClips { items, directory });
        self.file = Some(file);
    }

    pub fn available(&self) -> bool {
        self.available
    }
    pub fn has_saved_animation(&self) -> bool {
        self.has_saved_animation
    }
    pub fn clip_count(&self) -> usize {
        self.clips.items.len()
    }
    pub fn foreign_clip_count(&self) -> usize {
        self.clips.directory.foreign_count()
    }
    pub fn foreign_clip_by_source(&self, source: usize) -> Option<&str> {
        self.clips.directory.foreign_by_source(source)
    }
    pub fn main_file(&self) -> Option<&Arc<MainFile>> { self.file.as_ref() }

    /// 表面编辑和未挂接节点清理只同步节点目录，保留其他动画及撤销记录。
    pub fn set_main_file(&mut self, file: Option<Arc<MainFile>>) { self.file = file; }
    pub fn tree_clip_count(&self) -> usize { self.clips.directory.len() }
    pub fn tree_clip_at(&self, visible: usize) -> Option<SceneTreeClip<'_>> {
        self.clips.directory.at(visible, &self.clips.items)
    }
    pub fn clip_at(&self, index: usize) -> Option<(&str, &str)> {
        let clip = self.clips.items.get(index)?;
        Some((&clip.id, &clip.name))
    }

    /// 复用文件目录字段，场景片段的统计以当前已键控轨道为准，包含 GLB extras 中的材质通道。
    pub fn tree_clip_properties(&self, index: usize) -> Option<(Option<usize>, feathrise_editor_animation_model::request::GlbTreeProperties)> {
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
    pub fn tree_properties_for(&self, id: &str) -> Option<(Option<usize>, feathrise_editor_animation_model::request::GlbTreeProperties)> {
        self.tree_clip_properties(self.index(id)?)
    }
    pub fn clips(&self) -> impl Iterator<Item = (&str, &str)> {
        self.clips.items
            .iter()
            .map(|clip| (clip.id.as_str(), clip.name.as_str()))
    }

    pub fn cinematic_clips(&self) -> Arc<dyn SavedClips> {
        self.saved_cinematic_clips.clone()
    }

    pub fn cinematic_clip(&self, id: &str) -> Option<(SceneMotionTiming, &[Arc<SceneMotionTrack>])> {
        let clip = self.saved_cinematic_clips.find(id)?;
        Some((clip.timing, clip.tracks.as_slice()))
    }
    fn index(&self, id: &str) -> Option<usize> {
        self.clips.items.iter().position(|clip| clip.id == id)
    }
    fn active(&self) -> Option<&SceneClip> {
        self.clips.items.get(self.active?)
    }
    pub fn active_clip_index(&self) -> Option<usize> { self.active }
    pub fn active_clip_id(&self) -> Option<&str> {
        self.active().map(|clip| clip.id.as_str())
    }
    pub fn clip_name(&self) -> Option<&str> {
        self.active().map(|clip| clip.name.as_str())
    }
    pub fn clip_name_for(&self, id: &str) -> Option<&str> {
        self.clip_at(self.index(id)?).map(|(_, name)| name)
    }

    pub fn select_clip(&mut self, id: &str) -> bool {
        self.index(id).is_some_and(|index| self.select_clip_at(index))
    }

    /// 时间轴已经持有当前目录的下标，前后切片无需重新遍历名称或 ID。
    pub fn select_clip_at(&mut self, index: usize) -> bool {
        if index >= self.clips.items.len() { return false; }
        self.active = Some(index);
        true
    }

    pub fn timing(&self) -> SceneMotionTiming {
        self.active()
            .map_or_else(SceneMotionTiming::default, |clip| clip.timing)
    }

    pub fn clip_regions_at(&self, index: usize) -> &[MotionRegion] {
        self.clips.items.get(index).map_or(&[], |clip| clip.regions.as_slice())
    }

    #[cfg(any(test, feature = "validation", feature = "test-support"))]
    pub fn regions(&self, id: &str) -> Option<&[MotionRegion]> {
        Some(self.clip_regions_at(self.index(id)?))
    }

    /// 历史核对原位置和原值。移除后的撤销需按原下标插回，以保留相邻区域的顺序。
    pub fn change_region(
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
    pub fn timing_for(&self, id: &str) -> Option<SceneMotionTiming> {
        Some(self.clips.items[self.index(id)?].timing)
    }
    pub fn set_timing(&mut self, timing: SceneMotionTiming) {
        if let Some(index) = self.active {
            Arc::make_mut(&mut self.clips).items[index].timing = timing;
            self.dirty = true;
        }
    }
    pub fn set_timing_for(
        &mut self,
        id: &str,
        timing: SceneMotionTiming,
    ) -> Result<(), String> {
        let index = self.require_index(id)?;
        Arc::make_mut(&mut self.clips).items[index].timing = timing;
        self.dirty = true;
        Ok(())
    }

    pub fn get(&self, placement: &str) -> Option<&SceneMotionTrack> {
        self.active()?.track(placement)
    }
    pub fn shared_track(&self, placement: &str) -> Option<Arc<SceneMotionTrack>> {
        let clip = self.active()?;
        Some(clip.tracks[clip.find_track(placement).ok()?].clone())
    }
    #[cfg(any(test, feature = "validation", feature = "test-support"))]
    pub fn get_for(&self, id: &str, placement: &str) -> Option<&SceneMotionTrack> {
        self.clips.items.get(self.index(id)?)?.track(placement)
    }
    /// 后台构建通道树只借用不可变快照，不在输入帧复制全部轨道。
    pub fn track_snapshot(&self) -> Option<(u64, Arc<Vec<Arc<SceneMotionTrack>>>)> {
        Some((self.track_structure_revision, self.active()?.tracks.clone()))
    }
    pub fn tracks(&self) -> impl Iterator<Item = &SceneMotionTrack> {
        self.active()
            .into_iter()
            .flat_map(|clip| clip.tracks.iter().map(Arc::as_ref))
    }
    /// 合并将消耗来源对象，材质动画和变换动画都不能失去目标。
    pub fn has_placement_track(&self, placement: &str) -> bool {
        self.clips.items.iter().any(|clip| clip.track(placement).is_some())
    }

    /// 只处理本次从活动场景明确移除的目标，绝不以“当前找不到”代替删除记录。
    /// 仅删除摆放时也要重写指向它的材质键，否则下次打开会出现悬空的稳定 ID。
    pub fn without_removed_material_targets(&self, removed: &HashSet<&str>) -> Option<Self> {
        if removed.is_empty() { return None; }
        let matches = |track: &Arc<SceneMotionTrack>| !track.material.is_empty() && removed.contains(track.placement_id.as_str());
        let mut candidate = None;
        for (index, clip) in self.clips.items.iter().enumerate() {
            if !clip.tracks.iter().any(matches) { continue; }
            let next = candidate.get_or_insert_with(|| self.clone());
            let item = &mut Arc::make_mut(&mut next.clips).items[index];
            Arc::make_mut(&mut item.tracks).retain(|track| !matches(track));
            next.dirty = true;
        }
        candidate
    }
    /// 烘焙摆放变换前检查所有片段；只有变换曲线会与烘焙冲突。
    pub fn has_transform_track(&self, placement: &str) -> bool {
        self.clips.items
            .iter()
            .any(|clip| clip.track(placement).is_some_and(SceneMotionTrack::has_transform_keys))
    }
    #[cfg(any(test, feature = "validation", feature = "test-support"))]
    pub fn replace(&mut self, placement: &str, track: Option<SceneMotionTrack>) {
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
    pub fn replace_tracks(&mut self, id: &str, expected: &Tracks, replacement: &Tracks,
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
    pub fn create(&mut self, name: &str) -> Result<SceneMotionClipChange, String> {
        if !self.available {
            return Err("当前场景没有可编辑的主 GLB".into());
        }
        let name = name.trim();
        if !valid_clip_text(name) {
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
    pub fn duplicate(&mut self, id: &str) -> Result<SceneMotionClipChange, String> {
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
    pub fn rename(
        &mut self,
        id: &str,
        name: &str,
    ) -> Result<Option<(String, String)>, String> {
        let index = self.require_index(id)?;
        let name = name.trim();
        if !valid_clip_text(name) {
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
    pub fn remove(&mut self, id: &str) -> Result<SceneMotionClipChange, String> {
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
    pub fn apply_clip_history(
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
}

pub fn valid_clip_text(text: &str) -> bool {
    !text.trim().is_empty() && !text.chars().any(char::is_control)
}

impl SceneMotionClipChange {
    pub fn id(&self) -> &str { &self.clip.id }
}
