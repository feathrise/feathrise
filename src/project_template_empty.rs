//! 空工程生成：只复制薄入口与原生自由相机视图，公共 SDK 与补丁固定到同一来源。
use super::*;
use std::process::Command;
use feathrise_runtime::GameView;

pub(super) fn write(
    root: &Path,
    name: &str,
    id: &str,
    repository: &Path,
    control: &BuildControl,
    view: GameView,
) -> Result<(), String> {
    let nested = repository.join("feathrise");
    let editor = if nested.join(resources::DIRECTORY).is_dir() { nested } else { repository.to_owned() };
    // 发行模板来自程序资源，外置 SDK 仍按配置文件所在目录解析。
    let configuration = crate::resource_paths::sdk_configuration_root(&editor);
    write_with_sdk_configuration(root, name, id, &editor, &configuration, control, view)
}

/// 将不可变模板来源与可配置的 SDK 来源显式分离；调用方和测试都不需要改变 cwd 或环境。
pub(super) fn write_with_sdk_configuration(
    root: &Path,
    name: &str,
    id: &str,
    editor: &Path,
    configuration: &Path,
    control: &BuildControl,
    view: GameView,
) -> Result<(), String> {
    let (source, lock, embedded) = copy_template(editor, configuration, root, control)?;
    // 发行配方由打包器冻结；普通源码入口默认继承同一份 Cargo 本地覆盖。
    let sdk = sdk::SdkSource::load(configuration, (!embedded).then_some(editor))?;
    let (selected, selected_manifest, resolve) = if let Some(sdk) = sdk {
        let selected = sdk.apply_template(&source)?;
        let original: toml::Value = toml::from_str(&source).map_err(|e| e.to_string())?;
        let updated: toml::Value = toml::from_str(&selected).map_err(|e| e.to_string())?;
        // 等价的外置配置沿用模板锁，首次构建时再取得缺少的依赖。
        let resolve = (original != updated).then_some(sdk);
        (selected, updated, resolve)
    } else {
        let manifest = toml::from_str(&source).map_err(|e| e.to_string())?;
        (source, manifest, None)
    };
    for folder in ["assets", crate::project::DEFAULT_EDITOR_DATA, ".cargo"] {
        fs::create_dir_all(root.join(folder)).map_err(|e| e.to_string())?;
    }
    feathrise_project::seed::create_empty(&root.join("assets"))?;
    let manifest = personalize_targets(&selected, id)?;
    fs::write(root.join("Cargo.toml"), manifest).map_err(|e| e.to_string())?;
    let mut descriptor = json!({
        "format": 2,
        "id": id,
        "name": name,
        "cargo_manifest": "Cargo.toml",
        "package": "feathrise_game_template",
        "game_entry": {"kind": "saved-world", "version": 1},
        "game_view": view,
        "asset_roots": ["assets"],
    });
    if sdk::requires_editor_data(&selected_manifest) {
        descriptor["editor_data"] = json!(crate::project::DEFAULT_EDITOR_DATA);
    }
    let mut descriptor = toml::to_string_pretty(&descriptor).map_err(|e| e.to_string())?;
    descriptor.push('\n');
    fs::write(root.join(crate::project::TOML_DESCRIPTOR), descriptor).map_err(|e| e.to_string())?;
    fs::write(root.join(".cargo/config.toml"), "# 不记录开发机SDK或缓存绝对路径。\n[target.x86_64-pc-windows-msvc]\nlinker = \"rust-lld\"\n").map_err(|e| e.to_string())?;
    // 源码模板和单文件资源共用生成入口。项目默认配置可提交，个人偏好及构建目录忽略。
    fs::write(root.join(".gitignore"), "/target/\n/.feathrise/.local/\n/plugins/.management/\n")
        .map_err(|e| format!("无法写入工程忽略规则：{e}"))?;
    fs::write(root.join("Cargo.lock"), lock).map_err(|e| format!("无法写入模板锁文件：{e}"))?;
    let Some(sdk) = resolve else { return Ok(()); };
    // 显式自定义来源用 fetch 补齐来源变化的锁条目，保留仍兼容的种子锁版本。
    // generate-lockfile 会忽略种子重求版本，使后来被 yanked 的已锁依赖也无法新建。
    // 本地联调保留离线缓存；Git／registry 首次获取受同一个可取消 Job 和发布守卫约束。
    let mut command = Command::new(crate::native_play::cargo_program());
    command
        .args(["fetch", "--manifest-path"])
        .arg(root.join("Cargo.toml"))
        .env("CARGO_RESOLVER_LOCKFILE_PATH", root.join("Cargo.lock"))
        .current_dir(root);
    sdk.apply_network_policy(&mut command);
    // Rustup 等工具也可能把失败原因写到 stdout；两路都持续排空并只保留固定长度尾部。
    let result = crate::build_process::run_cargo(
        &command, control, None, crate::build_process::read_diagnostics,
    )?;
    if result.exit_code != 0 {
        return Err(crate::environment_diagnostics::cargo_exit_failure(
            crate::environment_diagnostics::CargoStage::NewProject,
            &command, result.exit_code, &result.stdout, &result.stderr,
        ));
    }
    Ok(())
}

pub(super) fn copy_template(
    editor: &Path,
    configuration: &Path,
    root: &Path,
    control: &BuildControl,
) -> Result<(String, Vec<u8>, bool), String> {
    if let Some(template) = resources::copy(root, control)? {
        return Ok((template.0, template.1, true));
    }

    let relative = resources::DIRECTORY;
    let mut template = editor.join(relative);
    // 目录包把模板放在 EXE 旁，图标等内嵌资源仍从各自的缓存读取。
    if editor != configuration && !template.try_exists().map_err(|error| error.to_string())? {
        template = configuration.join(relative);
    }
    let read_error = |error| format!("无法读取空模板 {}：{error}", template.display());
    let manifest = fs::read_to_string(template.join("Cargo.toml")).map_err(read_error)?;
    let lock = fs::read(template.join("Cargo.lock")).map_err(read_error)?;
    let mut budget = CopyBudget::default();
    copy_tree(&template.join("src"), &root.join("src"), &mut budget, control)?;
    for file in ["build.rs", "README.md"] {
        files::copy_file(&template, root, file, &mut budget, control)?;
    }
    Ok((manifest, lock, false))
}
