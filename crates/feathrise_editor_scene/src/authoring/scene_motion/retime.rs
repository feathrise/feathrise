//! 场景动作裁剪和变速在原关键帧任务中执行。变换和材质共用 GLB 的时间、切线及边界计算。

use super::*;

impl SceneMotionDocument {
    /// 独立裁剪副本沿用原 source_id，保存时未接管的通道由 merge_channels 完整带回。
    pub(crate) fn trimmed_clip(&self, start: f32, end: f32) -> Result<SceneMotionClipChange, String> {
        let id = self.active_clip_id().ok_or("当前没有动画片段")?;
        let mut clip = self.copied_clip(id, "-裁剪")?;
        if !start.is_finite() || !end.is_finite() || start < 0.0 || end <= start || end > clip.timing.duration_seconds {
            return Err("裁剪范围须在动作时间内，且结束时间大于开始时间".into());
        }
        clip.timing.duration_seconds = end - start;
        clip.tracks = retime(&clip.tracks, end - start, |curve| {
            curve.keys = curve.trimmed_keys(start, end)?;
            Ok(())
        })?;
        clip.keys_changed = true;
        Ok(SceneMotionClipChange { clip, index: self.clips.items.len(), added: true })
    }

    pub(crate) fn scaled_tracks(tracks: &Tracks, from: f32, to: f32) -> Result<Tracks, String> {
        if !to.is_finite() || to <= 0.0 { return Err("目标时长必须是正数".into()); }
        if from == to { return Err("目标时长与当前时长相同".into()); }
        retime(tracks, to, |curve| curve.scale_times(from, to))
    }
}

fn retime(tracks: &Tracks, duration: f32, edit: impl Fn(&mut Channel) -> Result<(), String>) -> Result<Tracks, String> {
    let mut result = Vec::with_capacity(tracks.len());
    for original in tracks.iter() {
        let mut track = (**original).clone();
        track.duration_seconds = duration;
        // 颜色和粗糙度均按三个线性分量存储。这里只借用 VEC3 运算，仍写回原材质轨。
        for (path, keys) in [
            ("translation", &mut track.position),
            ("rotation", &mut track.rotation),
            ("scale", &mut track.scale),
            ("baseColorFactor", &mut track.material.color),
            ("roughnessFactor", &mut track.material.roughness),
        ] {
            if keys.is_empty() { continue; }
            let mut curve = original.curve(path).cloned().unwrap_or_else(|| {
                let vector = matches!(path, "baseColorFactor" | "roughnessFactor");
                SceneMotionTrack::linear_curve(if vector { "translation" } else { path }, keys)
            });
            edit(&mut curve)?;
            curve.validate()?;
            *keys = project_channel(&curve);
            if path == "rotation" || original.curves.contains_key(path) {
                track.curves.insert(path, Arc::new(curve));
            }
        }
        track.validate()?;
        result.push(Arc::new(track));
    }
    Ok(Arc::new(result))
}
