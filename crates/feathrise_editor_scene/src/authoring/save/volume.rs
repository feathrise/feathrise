//! 场景保存联合采用前冻结三维文件和执行器。CPU 验证明细与持锁后的文件预检共享同一批 Arc。
use super::{super::resources::EditorSceneDraft, transaction::PreparedWrite};
use crate::authoring::volume_sculpt::VolumeSaveFile;
use bevy::tasks::AsyncComputeTaskPool;
use feathrise_editor_scene_queries::volume_sculpt::{VerifiedVolume, VolumeSculptTools};
use std::path::Path;

pub(super) struct FrozenVolumes {
    pub files: Vec<VolumeSaveFile>,
    pub tools: Option<VolumeSculptTools>,
}

impl FrozenVolumes {
    pub async fn verify_async(&self) -> Result<Vec<VerifiedVolume>, String> {
        if self.files.is_empty() {
            return Ok(Vec::new());
        }
        let tools = self.tools.ok_or("三维雕刻保存缺少作者插件")?;
        let files = self.files.clone(); // 浅共享有界 Arc 集合，保存单飞槽一直保持到 CPU 与 IO 共同收口。
        AsyncComputeTaskPool::get()
            .spawn(async move { (tools.verify)(&files) })
            .await
    }

    pub fn prepare_verified<'a>(
        &self,
        root: &Path,
        draft: &EditorSceneDraft,
        proofs: &[VerifiedVolume],
    ) -> Result<Vec<PreparedWrite<'a>>, String> {
        if self.files.is_empty() && proofs.is_empty() {
            return Ok(Vec::new());
        }
        let tools = self.tools.ok_or("三维雕刻保存缺少作者插件")?;
        // 生命周期沿用场景联合事务，其余写项仍可借用草稿。自动 GLB 只复制 Arc。
        let mut generated = Vec::new();
        (tools.prepare_verified)(
            root,
            &draft.folder,
            &draft.manifest,
            &draft.placements,
            &self.files,
            proofs,
            &mut generated,
        )?;
        Ok(generated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authoring::save::{
        tests::SaveTransactionTestDirectory, transaction::commit_with_replace_hook,
    };
    use feathrise_editor_volume_sculpt::VOLUME_SCULPT_TOOLS;
    use feathrise_scene_content::TerrainId;
    use feathrise_terrain::volume::*;
    use sha2::{Digest, Sha256};
    use std::sync::Arc;

    fn verify(files: &[VolumeSaveFile]) -> Result<Vec<VerifiedVolume>, String> {
        (VOLUME_SCULPT_TOOLS.verify)(files)
    }

    fn prepare_verified<'a>(
        root: &Path,
        draft: &EditorSceneDraft,
        files: &[VolumeSaveFile],
        proofs: &[VerifiedVolume],
    ) -> Result<Vec<PreparedWrite<'a>>, String> {
        FrozenVolumes {
            files: files.to_vec(),
            tools: Some(VOLUME_SCULPT_TOOLS),
        }
        .prepare_verified(root, draft, proofs)
    }

    fn prepare<'a>(
        root: &Path,
        draft: &EditorSceneDraft,
        files: &[VolumeSaveFile],
    ) -> Result<Vec<PreparedWrite<'a>>, String> {
        prepare_verified(root, draft, files, &verify(files)?)
    }

    fn fixture() -> (EditorSceneDraft, VolumeSaveFile) {
        let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
        let source = volume_from_heights(16, 0.5, vec![4.; 17 * 17]).unwrap();
        let mesh = build_volume_mesh(&source).unwrap();
        let bytes = Arc::new(encode_volume_glb(&source, &mesh).unwrap());
        let hash: String = Sha256::digest(bytes.as_slice())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let path = format!("{}/volume_sculpt/v-{hash}.glb", draft.folder);
        let record = serde_json::from_value(serde_json::json!({"id":"volume-save","asset_path":path,"translation":[0,0,0],"yaw_degrees":0,"scale":[1,1,1],
            "terrain_patch":{"sculpted_volume":true,"cutout":{"min":[0,0],"max":[8,8]}}})).unwrap();
        draft.placements.placements.push(record);
        (
            draft,
            VolumeSaveFile {
                placement_id: "volume-save".into(),
                path,
                bytes,
            },
        )
    }

    /// 画布已切到第二块地形，保存必须沿摆放记录找到第一块地形和同代的对象根。
    fn switch_canvas(draft: &mut EditorSceneDraft) -> String {
        crate::authoring::volume_sculpt::test_terrain_canvas(draft, 1);
        let owner = &draft.manifest.terrains.as_ref().unwrap()[0];
        draft.placements.placements[0]
            .terrain_patch
            .as_mut()
            .unwrap()
            .terrain_id = Some(owner.id.clone());
        owner.private_folder(&draft.scene_id)
    }

    #[test]
    fn volume_save_uses_placement_terrain_after_switch_and_rejects_cross_bound_sources() {
        let temp = SaveTransactionTestDirectory::new();
        let (mut draft, mut file) = fixture();
        let owner = switch_canvas(&mut draft);
        let other = draft.terrain_folder().to_owned();
        let proof = verify(std::slice::from_ref(&file)).unwrap();
        let path = |folder: &str| format!("{folder}/volume_sculpt/v-{}.glb", proof[0].hash);
        for folder in [
            draft.folder.clone(),
            other.clone(),
            format!("{owner}/../volume-b"),
        ] {
            file.path = path(&folder);
            draft.placements.placements[0].asset_path = file.path.clone();
            assert!(
                prepare_verified(&temp.path, &draft, std::slice::from_ref(&file), &proof).is_err()
            );
        }
        assert_eq!(std::fs::read_dir(&temp.path).unwrap().count(), 0);
        file.path = path(&owner);
        draft.placements.placements[0].asset_path = file.path.clone();
        let mut writes =
            prepare_verified(&temp.path, &draft, std::slice::from_ref(&file), &proof).unwrap();
        let placement = temp.path.join(&draft.folder).join("placements.json");
        writes.push(PreparedWrite::json(placement.clone(), &draft.placements));
        commit_with_replace_hook(writes, |_, _| Ok(()))
            .unwrap_or_else(|error| panic!("{}", error.message()));
        let saved: feathrise_scene_content::ScenePlacementsAsset =
            serde_json::from_slice(&std::fs::read(placement).unwrap()).unwrap();
        assert_eq!(saved.placements[0].asset_path, file.path);
        assert_eq!(
            std::fs::read(temp.path.join(&file.path)).unwrap(),
            *file.bytes
        );
        assert!(!temp.path.join(&other).exists());
        draft.placements.placements[0]
            .terrain_patch
            .as_mut()
            .unwrap()
            .terrain_id = Some(TerrainId::parse("volume-b").unwrap());
        assert!(prepare_verified(&temp.path, &draft, std::slice::from_ref(&file), &proof).is_err());
        draft.manifest.terrains = None;
        assert!(prepare_verified(&temp.path, &draft, &[file], &proof).is_err());
    }

    #[test]
    fn volume_glb_and_placements_commit_together_and_source_can_be_decoded() {
        let temp = SaveTransactionTestDirectory::new();
        let (draft, file) = fixture();
        let mut writes = prepare(&temp.path, &draft, std::slice::from_ref(&file)).unwrap();
        let placement = temp.path.join(&draft.folder).join("placements.json");
        writes.push(PreparedWrite::json(placement.clone(), &draft.placements));
        commit_with_replace_hook(writes, |_, _| Ok(()))
            .unwrap_or_else(|e| panic!("体积联合事务失败：{}", e.message()));
        let bytes = std::fs::read(temp.path.join(&file.path)).unwrap();
        assert!(decode_volume_glb(&bytes).is_ok());
        let saved: feathrise_scene_content::ScenePlacementsAsset =
            serde_json::from_slice(&std::fs::read(placement).unwrap()).unwrap();
        assert_eq!(saved.placements[0].asset_path, file.path);
        assert!(prepare(&temp.path, &draft, &[file]).unwrap().is_empty()); // 不变的历史文件不重新触发热更。
    }
    #[test]
    fn volume_placement_failure_rolls_back_new_glb_without_leaving_ghost_reference() {
        let temp = SaveTransactionTestDirectory::new();
        let (draft, file) = fixture();
        let placement = temp.path.join(&draft.folder).join("placements.json");
        std::fs::create_dir_all(placement.parent().unwrap()).unwrap();
        std::fs::write(&placement, b"old-placements").unwrap();
        let mut writes = prepare(&temp.path, &draft, std::slice::from_ref(&file)).unwrap();
        writes.push(PreparedWrite::json(placement.clone(), &draft.placements));
        let error = commit_with_replace_hook(writes, |index, _| {
            if index == 2 {
                Err("模拟placement替换失败".into())
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        assert!(error.rollback_complete());
        assert!(!temp.path.join(&file.path).exists());
        assert_eq!(std::fs::read(placement).unwrap(), b"old-placements");
    }
    #[test]
    fn volume_foreign_or_corrupt_source_fails_preflight_before_any_file_write() {
        let temp = SaveTransactionTestDirectory::new();
        let (mut draft, mut file) = fixture();
        file.path = "scenes/other/volume_sculpt/v.glb".into();
        draft.placements.placements[0].asset_path = file.path.clone();
        assert!(prepare(&temp.path, &draft, &[file]).is_err());
        assert_eq!(std::fs::read_dir(&temp.path).unwrap().count(), 0);
        let (mut draft, mut file) = fixture();
        let proof = verify(std::slice::from_ref(&file)).unwrap();
        file.bytes = Arc::new((*file.bytes).clone());
        assert!(prepare_verified(&temp.path, &draft, std::slice::from_ref(&file), &proof).is_err());
        assert_eq!(std::fs::read_dir(&temp.path).unwrap().count(), 0); // 另一个字节身份不能借用前一CPU证明，哪怕路径相同。
        file.bytes = Arc::new(vec![0; 20]);
        let hash: String = Sha256::digest(file.bytes.as_slice())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        file.path = format!("{}/volume_sculpt/v-{hash}.glb", draft.folder);
        draft.placements.placements[0].asset_path = file.path.clone();
        assert!(prepare(&temp.path, &draft, &[file]).is_err());
        assert_eq!(std::fs::read_dir(&temp.path).unwrap().count(), 0);
    }

    #[test]
    fn volume_streamed_version_and_placements_save_rollback_reuse_objects_and_check_root_proof() {
        use feathrise_terrain::volume::sparse::{paged::*, *};
        let temp = SaveTransactionTestDirectory::new();
        let (mut draft, mut file) = fixture();
        draft.manifest.world_min = [-64.; 2];
        draft.manifest.world_max = [64.; 2];
        let source = apply_sparse_brush(
            &new_sparse_volume(0.25, Arc::default()).unwrap(),
            VolumeBrush {
                kind: VolumeBrushKind::Dig,
                from: [4., 0., 4.],
                to: [4., 0., 4.],
                radius: 2.,
                strength: 1.,
                ..Default::default()
            },
            bevy::math::Rect::from_corners(
                bevy::math::Vec2::splat(-64.),
                bevy::math::Vec2::splat(64.),
            ),
            |_| Ok(0.07),
        )
        .unwrap();
        let owner = switch_canvas(&mut draft);
        let objects = temp.path.join(&owner).join("volume_sculpt/objects");
        let paged = write_delta(
            &objects,
            &PagedVolume::new(0.25).unwrap(),
            prepare_delta(None, &source).unwrap(),
        )
        .unwrap();
        file.bytes = Arc::new(encode_paged_volume(&paged).unwrap());
        let hash: String = Sha256::digest(file.bytes.as_slice())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        file.path = format!("{owner}/volume_sculpt/v-{hash}.glb");
        let record = &mut draft.placements.placements[0];
        record.asset_path = file.path.clone();
        let patch = record.terrain_patch.as_mut().unwrap();
        patch.cutout = None;
        patch.cutouts = paged
            .footprint()
            .into_iter()
            .map(|h| feathrise_scene_content::SceneTerrainCutout {
                min: h[0],
                max: h[1],
            })
            .collect();
        patch.streamed_volume = true;
        patch.volume_cell_size = Some(0.25);
        let proof = verify(std::slice::from_ref(&file)).unwrap();
        let placement = temp.path.join(&draft.folder).join("placements.json");
        std::fs::create_dir_all(placement.parent().unwrap()).unwrap();
        std::fs::write(&placement, b"old").unwrap();
        let mut writes =
            prepare_verified(&temp.path, &draft, std::slice::from_ref(&file), &proof).unwrap();
        writes.push(PreparedWrite::json(placement.clone(), &draft.placements));
        assert!(
            commit_with_replace_hook(writes, |i, _| if i == 2 {
                Err("模拟v3引用提交失败".into())
            } else {
                Ok(())
            })
            .unwrap_err()
            .rollback_complete()
        );
        assert_eq!(std::fs::read(&placement).unwrap(), b"old");
        assert!(!temp.path.join(&file.path).exists());
        assert!(
            build_resident_volume(load_resident_volume(&objects, &paged, [4., 0., 4.], 4).unwrap())
                .unwrap()
                .mesh
                .is_some()
        );
        let mut writes =
            prepare_verified(&temp.path, &draft, std::slice::from_ref(&file), &proof).unwrap();
        writes.push(PreparedWrite::json(placement.clone(), &draft.placements));
        commit_with_replace_hook(writes, |_, _| Ok(()))
            .unwrap_or_else(|e| panic!("{}", e.message()));
        assert!(
            prepare(&temp.path, &draft, std::slice::from_ref(&file))
                .unwrap()
                .is_empty()
        );
        draft.placements.placements[0]
            .terrain_patch
            .as_mut()
            .unwrap()
            .volume_cell_size = Some(0.125);
        assert!(prepare_verified(&temp.path, &draft, std::slice::from_ref(&file), &proof).is_err());
        let blocked = temp.path.join("missing");
        assert!(validate_roots(&blocked, &paged).is_err());
    }
    #[test]
    fn volume_sparse_glb_multiple_cutouts_save_reopen_and_transaction_rollback_are_atomic() {
        use feathrise_terrain::volume::sparse::*;
        let mut source = new_sparse_volume(0.25, Arc::default()).unwrap();
        let bounds = bevy::math::Rect::from_corners(
            bevy::math::Vec2::splat(-128.),
            bevy::math::Vec2::splat(128.),
        );
        for point in [[0.; 3], [40., 0., 0.]] {
            source = apply_sparse_brush(
                &source,
                VolumeBrush {
                    kind: VolumeBrushKind::Dig,
                    from: point,
                    to: point,
                    radius: 2.,
                    strength: 1.,
                    ..Default::default()
                },
                bounds,
                |_| Ok(0.),
            )
            .unwrap();
        }
        let source = VolumeSource::Sparse(source);
        let mesh = build_author_volume_mesh(&source).unwrap();
        let bytes = Arc::new(encode_author_volume_glb(&source, &mesh).unwrap());
        let hash: String = Sha256::digest(bytes.as_slice())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let (mut draft, mut file) = fixture();
        draft.manifest.world_min = [-128.; 2];
        draft.manifest.world_max = [128.; 2];
        file.path = format!("{}/volume_sculpt/v-{hash}.glb", draft.folder);
        file.bytes = bytes;
        let record = &mut draft.placements.placements[0];
        record.asset_path = file.path.clone();
        let patch = record.terrain_patch.as_mut().unwrap();
        patch.cutout = None;
        patch.cutouts = source
            .footprint()
            .into_iter()
            .map(|r| feathrise_scene_content::SceneTerrainCutout {
                min: r[0],
                max: r[1],
            })
            .collect();
        let temp = SaveTransactionTestDirectory::new();
        let mut stale = draft.clone();
        stale.placements.placements[0]
            .terrain_patch
            .as_mut()
            .unwrap()
            .cutouts
            .pop();
        assert!(prepare(&temp.path, &stale, std::slice::from_ref(&file)).is_err());
        assert_eq!(std::fs::read_dir(&temp.path).unwrap().count(), 0);
        let placement = temp.path.join(&draft.folder).join("placements.json");
        std::fs::create_dir_all(placement.parent().unwrap()).unwrap();
        std::fs::write(&placement, b"previous").unwrap();
        let mut writes = prepare(&temp.path, &draft, std::slice::from_ref(&file)).unwrap();
        writes.push(PreparedWrite::json(placement.clone(), &draft.placements));
        let error = commit_with_replace_hook(writes, |index, _| {
            if index == 2 {
                Err("模拟分块记录替换失败".into())
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        assert!(error.rollback_complete());
        assert!(!temp.path.join(&file.path).exists());
        assert_eq!(std::fs::read(&placement).unwrap(), b"previous");
        let mut writes = prepare(&temp.path, &draft, std::slice::from_ref(&file)).unwrap();
        writes.push(PreparedWrite::json(placement.clone(), &draft.placements));
        commit_with_replace_hook(writes, |_, _| Ok(()))
            .unwrap_or_else(|e| panic!("{}", e.message()));
        let reopened = decode_author_volume_glb(
            &std::fs::read(temp.path.join(&file.path)).unwrap(),
            Arc::default(),
        )
        .unwrap();
        assert_eq!(source, reopened);
        let records: feathrise_scene_content::ScenePlacementsAsset =
            serde_json::from_slice(&std::fs::read(&placement).unwrap()).unwrap();
        assert_eq!(records.placements, draft.placements.placements);
        assert!(prepare(&temp.path, &draft, &[file]).unwrap().is_empty());
    }
}
