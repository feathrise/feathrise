//! 模型标签保存已打开场景的主 GLB 时，场景和 Blender 都采用同一份已写盘的文件。

use super::*;

impl Inspection {
    pub(in crate::authoring::blender_mesh) fn has_main_file(&self) -> bool {
        self.versions.iter().any(|version| version.main.is_some())
    }
}

pub(in crate::authoring::blender_mesh) fn adopt_model_save(
    world: &mut World, mut inspection: Inspection, saved: Arc<[u8]>,
) -> Result<Pending, String> {
    if inspection.has_drafts() {
        return Err("模型已保存，主场景仍有同一文件的草稿，请先确认要保留的版本".into());
    }
    let mut mains = inspection.versions.iter().filter_map(|version|
        Some((version.scene.clone(), version.main.as_ref()?.3.clone())));
    let (scene, baseline) = mains.next().ok_or("原主场景文档已关闭或更换")?;
    if mains.next().is_some() { return Err("多个场景文档使用同一个主 GLB".into()); }
    let relative = inspection.relative.as_deref().ok_or("缺少主场景 GLB 路径")?;
    let (slot, session, _) = open_drafts(world).find(|(slot, _, _)| slot.scene == scene)
        .ok_or("原主场景文档已关闭或更换")?;
    if session.saving { return Err("当前场景仍在写入，请稍后重试".into()); }
    let relative = session.draft.as_ref().and_then(|draft| main_path(draft, relative))
        .ok_or("主场景 GLB 路径已更换")?;
    let path = inspection.root.join(&relative);
    inspection.owners.push(Owner { slot, path: relative.clone(), main_file: true });
    inspection.verify_owners(world)?;
    // 权威的模型回执已经落盘。按场景原读取协议重建摆放、目录与动画，并复核相同源字节。
    let read_main_scene_glb = world.resource::<SceneIo>().read_main_scene_glb;
    let running = IoTaskPool::get().spawn(async move {
        let (expected, saved) = AsyncComputeTaskPool::get().spawn(async move { (bytes_hash(&saved), saved) }).await;
        if expected == baseline {
            // 场景已采用该次保存时保留其历史和视图，只确认回执仍对应磁盘。
            if !feathrise_editor_animation_model::data::file_matches_bytes(&path, &saved).map_err(|e| e.to_string())? {
                return Err("模型保存回执与主场景 GLB 的当前文件不符".into());
            }
            return Ok((None, None, None));
        }
        let mut file = read_main_scene_glb(path, relative).await?;
        if file.digest != expected || file.placements.scene_id != scene {
            return Err("模型保存回执与主场景 GLB 的当前文件不符".into());
        }
        file.prepare_adoption().await;
        Ok((Some(file.digest.clone()), Some(file), None))
    });
    Ok(Pending::new(world, inspection, Some(running), true, Vec::new()))
}
