//! 每次导出独占一个带工程版本与递增构建号的子目录，旧构建仅作为可选 PAK 基线。

use super::{delivery::PakBaseline, manifest, paths};
use crate::{build_process::{self, BuildControl, OutputLease}, project::Project, project_export::types::AssetMode};
use std::{fs, io::ErrorKind, path::{Path, PathBuf}, process::Command};

pub(crate) struct OutputDirectory {
    pub directory: PathBuf,
    previous: Option<PathBuf>,
    published: bool,
    pub(super) lease: Option<OutputLease>,
}

impl OutputDirectory {
    /// 仅在后台分配。create_dir 原子占号，多个编辑器同时导出也不能覆盖同名构建。
    pub(crate) fn prepare(project: &Project, selected: &Path, target: &Path, control: &BuildControl) -> Result<Self, String> {
        control.check()?;
        let version = project_version(project, control)?;
        let name = paths::project_name(&project.name);
        let prefix = format!("{name}-{version}-build-");
        paths::relative(Path::new(&format!("{prefix}1")))?;
        let parent = paths::directory(project, selected)?;
        let create_parent = match fs::symlink_metadata(&parent) {
            Ok(_) => false,
            Err(error) if error.kind() == ErrorKind::NotFound => true,
            Err(error) => return Err(format!("无法检查输出位置：{error}")),
        };
        // 父位置可以是工程根或其上级；安全边界落在本次子目录，非法位置不能先留下空父目录。
        if create_parent { paths::destination_scope(project, &parent.join(format!("{prefix}1")), target)?; }
        // 在任何创建前登记同一租约；仅授权已确认缺席的父位置自身，不排除作者在其下的其他内容。
        let lease = if paths::contains(&project.root.join("output"), &parent) { None }
            else { control.register_output_target(&parent, create_parent)? };
        match fs::create_dir(&parent) {
            Ok(()) => (),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => (),
            Err(error) => return Err(format!("无法创建输出位置：{error}")),
        }
        let parent = paths::checked(&parent, true)?;
        let mut maximum = 0_u64;
        let mut previous = None;
        for entry in fs::read_dir(&parent).map_err(|error| error.to_string())? {
            control.check()?;
            let entry = entry.map_err(|error| error.to_string())?;
            let number = entry.file_name().to_str().and_then(|name| name.strip_prefix(&prefix))
                .and_then(|value| value.parse::<u64>().ok());
            if let Some(number) = number && number > maximum {
                maximum = number;
                previous = entry.file_type().map_err(|error| error.to_string())?.is_dir().then(|| entry.path());
            }
        }
        loop {
            control.check()?;
            maximum = maximum.checked_add(1).ok_or("导出构建号已达到整数上限")?;
            let directory = parent.join(format!("{prefix}{maximum}"));
            paths::relative(Path::new(directory.file_name().ok_or("构建目录名称无效")?))?;
            paths::destination_scope(project, &directory, target)?;
            let create = || fs::create_dir(&directory);
            let created = match &lease { Some(lease) => lease.activate(&directory, create), None => create() };
            match created {
                Ok(()) => return Ok(Self { directory, previous, published: false, lease }),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(format!("无法创建本次构建目录：{error}")),
            }
        }
    }

    pub(super) fn previous_pak(&self, project: &Project, mode: AssetMode, control: &BuildControl) -> Result<Option<PakBaseline>, String> {
        if mode != AssetMode::Pak { return Ok(None); }
        let Some(previous) = self.previous.as_deref() else { return Ok(None); };
        // 历史目录只作为只读基线。被改动或不属于本工程时，本次自动生成完整 PAK。
        let baseline = manifest::verify(previous, project, control, false).ok()
            .filter(|verified| verified.marker.asset_mode == AssetMode::Pak)
            .and_then(|verified| verified.marker.asset_manifest_sha256.map(|manifest_sha256|
                PakBaseline { directory: previous.to_owned(), manifest_sha256 }));
        control.check()?;
        Ok(baseline)
    }

    pub(super) fn published(&mut self) { self.published = true; }
}

impl Drop for OutputDirectory {
    fn drop(&mut self) {
        // 失败只回收本次占用的空目录。外部已写入内容时 remove_dir 拒绝删除，保留现场。
        if !self.published && paths::checked(&self.directory, true).ok().as_ref() == Some(&self.directory) {
            let _ = fs::remove_dir(&self.directory);
        }
        // Rust 在 Drop 返回后释放字段，因此失败先清本次空目录，再归还仍覆盖清理事件的租约。
    }
}

fn project_version(project: &Project, control: &BuildControl) -> Result<String, String> {
    let manifest = crate::project_template::read_cargo_manifest(&project.manifest)?;
    let mut version = manifest.get("package").and_then(|package| package.get("version")).cloned();
    if version.as_ref().and_then(|version| version.get("workspace")).and_then(toml::Value::as_bool) == Some(true) {
        let mut cargo = Command::new(crate::native_play::cargo_program());
        cargo.current_dir(&project.root);
        let root = build_process::cargo_workspace_root(cargo, &project.manifest, control)?;
        let workspace = crate::project_template::read_cargo_manifest(&root.join("Cargo.toml"))?;
        version = workspace.get("workspace").and_then(|workspace| workspace.get("package"))
            .and_then(|package| package.get("version")).cloned();
        if version.is_none() { return Err("Cargo 工作区没有声明继承的工程版本".into()); }
    }
    // Cargo 允许省略 package.version，默认版本为 0.0.0；目录使用同一默认值。
    let text = match &version {
        Some(version) => version.as_str().ok_or("Cargo 工程版本必须为版本字符串或工作区继承")?,
        None => "0.0.0",
    };
    semver::Version::parse(text).map(|version| version.to_string()).map_err(|error| format!("Cargo 工程版本无效：{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{export_selected_bundle, tests::Fixture};
    use std::sync::mpsc;

    fn export(fixture: &Fixture, mode: AssetMode) -> crate::project_export::types::ExportReceipt {
        let control = BuildControl::default();
        let mut output = OutputDirectory::prepare(&fixture.project, &fixture.output(), &fixture.target, &control).unwrap();
        let baseline = output.previous_pak(&fixture.project, mode, &control).unwrap();
        let (sender, _) = mpsc::sync_channel(32);
        let receipt = export_selected_bundle(&fixture.project, &fixture.bundle, &output.directory, &fixture.target,
            &control, &sender, mode, None, baseline.as_ref(), Some(&mut output.lease)).unwrap();
        output.published();
        receipt
    }

    #[test]
    fn numbered_exports_keep_old_content_and_reuse_pak_in_the_new_directory() {
        let fixture = Fixture::new();
        let first = export(&fixture, AssetMode::Pak);
        assert_eq!(first.directory, fixture.output().join("中文 工程-0.1.0-build-1"));
        let marker = fs::read(first.directory.join(manifest::MARKER)).unwrap();
        let base = fs::read(first.directory.join("assets-base.pak")).unwrap();
        fs::write(fixture.project.root.join("assets/config.json"), b"new version").unwrap();
        // 输出位置可以有作者自己的文件；每轮只写新建且独占的构建子目录。
        fs::write(fixture.output().join("readme.txt"), b"kept by author").unwrap();
        let second = export(&fixture, AssetMode::Pak);
        assert_eq!(second.directory, fixture.output().join("中文 工程-0.1.0-build-2"));
        assert_eq!(fs::read(first.directory.join(manifest::MARKER)).unwrap(), marker);
        assert_eq!(fs::read(second.directory.join("assets-base.pak")).unwrap(), base);
        assert_eq!(super::super::tests::pak_file(&first.directory, "assets/config.json").unwrap(), b"{\"value\":1}");
        assert_eq!(super::super::tests::pak_file(&second.directory, "assets/config.json").unwrap(), b"new version");
        assert_eq!(fs::read(fixture.output().join("readme.txt")).unwrap(), b"kept by author");
        manifest::verify(&second.directory, &fixture.project, &BuildControl::default(), false).unwrap();
    }

    #[test]
    fn corrupted_pak_marker_falls_back_to_a_complete_archive_without_changing_history() {
        let fixture = Fixture::new();
        let first = export(&fixture, AssetMode::Pak);
        let base = fs::read(first.directory.join("assets-base.pak")).unwrap();
        let index = fs::read(first.directory.join(super::super::delivery::INDEX)).unwrap();
        let marker_path = first.directory.join(manifest::MARKER);
        let mut marker: serde_json::Value = serde_json::from_slice(&fs::read(&marker_path).unwrap()).unwrap();
        // 仅损坏标记中的合法长度摘要，索引和 PAK 保持原样；不能因此阻塞下一轮导出。
        marker["asset_manifest_sha256"] = "0".repeat(64).into();
        let marker = serde_json::to_vec_pretty(&marker).unwrap();
        fs::write(&marker_path, &marker).unwrap();
        let error = manifest::verify(&first.directory, &fixture.project, &BuildControl::default(), false).unwrap_err();
        assert!(error.contains("PAK 标记与资产索引摘要不一致"), "{error}");
        fs::write(fixture.project.root.join("assets/config.json"), b"new complete version").unwrap();
        let second = export(&fixture, AssetMode::Pak);
        assert_eq!(second.directory, fixture.output().join("中文 工程-0.1.0-build-2"));
        assert!(second.directory.join("assets-base.pak").is_file());
        assert_ne!(fs::read(second.directory.join("assets-base.pak")).unwrap(), base);
        assert_eq!(super::super::tests::pak_file(&second.directory, "assets/config.json").unwrap(), b"new complete version");
        manifest::verify(&second.directory, &fixture.project, &BuildControl::default(), false).unwrap();
        assert_eq!(fs::read(marker_path).unwrap(), marker);
        assert_eq!(fs::read(first.directory.join(super::super::delivery::INDEX)).unwrap(), index);
        assert_eq!(fs::read(first.directory.join("assets-base.pak")).unwrap(), base);
    }

    #[test]
    fn pak_baseline_rejects_index_changed_after_verification_before_copy() {
        let fixture = Fixture::new();
        let first = export(&fixture, AssetMode::Pak);
        let control = BuildControl::default();
        let mut output = OutputDirectory::prepare(&fixture.project, &fixture.output(), &fixture.target, &control).unwrap();
        let baseline = output.previous_pak(&fixture.project, AssetMode::Pak, &control).unwrap();
        assert!(baseline.is_some());
        let index = first.directory.join("asset-delivery.json");
        let mut changed: serde_json::Value = serde_json::from_slice(&fs::read(&index).unwrap()).unwrap();
        // 保留 record 与 PAK 字节，只改索引偏移；若采用二次读取的新索引，坏包会绕过文件复制哈希。
        changed["files"][0]["offset"] = 0.into();
        let changed = serde_json::to_vec_pretty(&changed).unwrap();
        fs::write(&index, &changed).unwrap();
        let (sender, _) = mpsc::sync_channel(32);
        let error = export_selected_bundle(&fixture.project, &fixture.bundle, &output.directory, &fixture.target,
            &control, &sender, AssetMode::Pak, None, baseline.as_ref(), Some(&mut output.lease)).unwrap_err();
        assert!(error.contains("旧 PAK 索引在校验后变化"), "{error}");
        assert!(!output.directory.join(manifest::MARKER).exists());
        assert_eq!(fs::read(index).unwrap(), changed, "失败不能改写历史目录");
    }

    #[test]
    fn reservations_skip_occupied_numbers_and_release_only_their_own_empty_directory() {
        let fixture = Fixture::new();
        let control = BuildControl::default();
        let first = OutputDirectory::prepare(&fixture.project, &fixture.output(), &fixture.target, &control).unwrap();
        let second = OutputDirectory::prepare(&fixture.project, &fixture.output(), &fixture.target, &control).unwrap();
        assert_ne!(first.directory, second.directory);
        assert!(second.directory.ends_with("中文 工程-0.1.0-build-2"));
        let empty = first.directory.clone();
        let occupied = second.directory.clone();
        fs::write(occupied.join("external.txt"), b"external bytes").unwrap();
        drop(first);
        drop(second);
        assert!(!empty.exists());
        assert_eq!(fs::read(occupied.join("external.txt")).unwrap(), b"external bytes");
        let cancelled = BuildControl::default();
        cancelled.cancel();
        assert!(OutputDirectory::prepare(&fixture.project, &fixture.output(), &fixture.target, &cancelled).is_err());
        assert_eq!(fs::read_dir(fixture.output()).unwrap().count(), 1);
    }

    #[test]
    fn preparing_output_handles_parent_and_candidate_races_and_cleans_before_releasing_lease() {
        use std::sync::{Arc, Mutex};
        let fixture = Fixture::new();
        let selected = fixture.project.root.join("custom output");
        let active = Arc::new(Mutex::new(None::<PathBuf>));
        let finished = Arc::new(Mutex::new(false));
        let observed = active.clone();
        let released = finished.clone();
        let control = BuildControl::with_export_guards(None, None, Some(build_process::OutputRegistrar(Arc::new(move |parent, create_parent| {
            assert!(create_parent && !parent.exists(), "必须在创建父位置前登记缺席状态");
            // 模拟另一导出者在检查后抢先创建父位置和第七号目录；本轮必须重新验证并从最大号扫描。
            fs::create_dir(parent).unwrap();
            fs::create_dir(parent.join("中文 工程-0.1.0-build-7")).unwrap();
            let activated = observed.clone();
            let completed = observed.clone();
            let released = released.clone();
            Ok(OutputLease::new(move |path, create| {
                if path.ends_with("中文 工程-0.1.0-build-8") {
                    fs::create_dir(path).unwrap();
                    fs::write(path.join("external.txt"), b"other exporter").unwrap();
                }
                create()?;
                *activated.lock().unwrap() = Some(path.to_owned());
                Ok(())
            }, move |published| {
                assert!(published.is_none());
                assert!(!completed.lock().unwrap().as_ref().unwrap().exists(), "失败应先清空占号目录再释放租约");
                *released.lock().unwrap() = true;
            }))
        }))));
        let output = OutputDirectory::prepare(&fixture.project, &selected, &fixture.target, &control).unwrap();
        assert!(output.directory.ends_with("中文 工程-0.1.0-build-9"));
        assert_eq!(active.lock().unwrap().as_ref(), Some(&output.directory));
        drop(output);
        assert!(*finished.lock().unwrap());
        assert_eq!(fs::read(selected.join("中文 工程-0.1.0-build-8/external.txt")).unwrap(), b"other exporter");
    }

    #[test]
    fn preparing_output_reuses_the_same_lease_through_successful_package_publication() {
        use std::sync::{Arc, Mutex};
        let fixture = Fixture::new();
        let state = Arc::new(Mutex::new((0, 0, None::<String>)));
        let observed = state.clone();
        let control = BuildControl::with_export_guards(None, None, Some(build_process::OutputRegistrar(Arc::new(move |parent, create_parent| {
            assert!(create_parent && !parent.exists());
            observed.lock().unwrap().0 += 1;
            let activated = observed.clone();
            let published = observed.clone();
            Ok(OutputLease::new(move |_, create| {
                create()?;
                activated.lock().unwrap().1 += 1;
                Ok(())
            }, move |export_id| { published.lock().unwrap().2 = export_id; }))
        }))));
        let mut output = OutputDirectory::prepare(&fixture.project, &fixture.project.root.join("custom output"), &fixture.target, &control).unwrap();
        let (sender, _) = mpsc::sync_channel(32);
        let receipt = export_selected_bundle(&fixture.project, &fixture.bundle, &output.directory, &fixture.target,
            &control, &sender, AssetMode::External, None, None, Some(&mut output.lease)).unwrap();
        output.published();
        drop(output);
        let verified = manifest::verify(&receipt.directory, &fixture.project, &control, false).unwrap();
        assert_eq!(*state.lock().unwrap(), (1, 1, Some(verified.marker.export_id)));
    }

    #[test]
    fn folder_version_follows_cargo_workspace_and_name_is_a_single_windows_component() {
        let fixture = Fixture::new();
        let mut project = fixture.project.clone();
        project.name = "工程/名称:*?".into();
        fs::write(&project.manifest, "[package]\nname='fixture_game'\nversion.workspace=true\n[workspace]\n[workspace.package]\nversion='2.3.4-beta.1'\n").unwrap();
        let output = OutputDirectory::prepare(&project, &fixture.output(), &fixture.target, &BuildControl::default()).unwrap();
        assert!(output.directory.ends_with("工程_名称___-2.3.4-beta.1-build-1"));
        assert_eq!(output.directory.parent(), Some(fixture.output().as_path()));
    }

    #[test]
    fn preparing_output_allows_project_and_ancestor_parents_but_protects_asset_roots() {
        let fixture = Fixture::new();
        let control = BuildControl::default();
        for parent in [&fixture.project.root, fixture.project.root.parent().unwrap()] {
            let output = OutputDirectory::prepare(&fixture.project, parent, &fixture.target, &control).unwrap();
            assert_eq!(output.directory, parent.join("中文 工程-0.1.0-build-1"));
            let directory = output.directory.clone();
            drop(output);
            assert!(!directory.exists());
        }
        // 盘符根复用同一解析规则；这里只读核对，不向系统根目录写测试产物。
        let volume_root = fixture.project.root.ancestors().last().unwrap();
        assert_eq!(paths::directory(&fixture.project, volume_root).unwrap(), volume_root.canonicalize().unwrap());
        for parent in [fixture.project.root.join("assets"), fixture.project.root.join("assets/missing-output")] {
            assert!(OutputDirectory::prepare(&fixture.project, &parent, &fixture.target, &control).is_err());
            assert!(!parent.join("中文 工程-0.1.0-build-1").exists());
        }
        assert!(!fixture.project.root.join("assets/missing-output").exists(), "非法父位置不能先遗留空目录");
        assert!(OutputDirectory::prepare(&fixture.project, &fixture.project.root.join("missing/nested"), &fixture.target, &control).is_err());
        assert!(!fixture.project.root.join("missing").exists(), "不扩大为递归创建父目录");
        assert_eq!(fs::read(fixture.project.root.join("assets/config.json")).unwrap(), b"{\"value\":1}");
    }
}
