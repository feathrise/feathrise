//! SDK 来源回归：配置边界、同源补丁、旧工程只读策略以及 Cargo 真实本地 Git 解析。

use super::*;
use std::fs;

const MINIMAL_TEMPLATE: &str = "[package]\nname='fixture_game'\nversion='0.1.0'\nedition='2024'\n[[bin]]\nname='fixture_game'\npath='src/main.rs'\n[dependencies]\nfeathrise_runtime={path='ignored',default-features=false}\n";

struct Fixture { root: PathBuf, editor: PathBuf, sdk: PathBuf }

impl Fixture {
    fn new() -> Self {
        let parent = std::env::temp_dir().canonicalize().unwrap();
        let root = parent.join(format!("feathrise-sdk-{}", super::super::new_uuid().unwrap()));
        fs::create_dir(&root).unwrap();
        let editor = root.join("编辑器 空格");
        let sdk = root.join("feathrise_runtime");
        fs::create_dir(&editor).unwrap();
        let fixture = Self { root, editor, sdk };
        fixture.write_sdk();
        fixture
    }

    fn write_sdk(&self) {
        fs::create_dir_all(self.sdk.join("src")).unwrap();
        let mut manifest = concat!(
            "[package]\nname='feathrise_runtime'\nversion='0.2.0'\nedition='2024'\n",
            "[workspace]\nresolver='3'\nmembers=['third_party/*','crates/*']\n",
            "[workspace.dependencies]\nfeathrise_terrain={path='crates/feathrise_terrain'}\n",
            "[dependencies]\nfeathrise_scene_content={path='crates/feathrise_scene_content'}\n",
        ).to_owned();
        for package in ["feathrise_scene_content", "feathrise_terrain"] {
            let root = self.sdk.join("crates").join(package);
            fs::create_dir_all(root.join("src")).unwrap();
            fs::write(root.join("src/lib.rs"), "// 场景 SDK 包身份夹具。\n").unwrap();
            fs::write(root.join("Cargo.toml"), format!("[package]\nname='{package}'\nversion='0.2.0'\nedition='2024'\n")).unwrap();
        }
        for (package, directory) in PATCHES {
            for parent in [self.sdk.join("third_party"), self.root.join("feathrise_patches")] {
                let root = parent.join(directory);
                fs::create_dir_all(root.join("src")).unwrap();
                fs::write(root.join("src/lib.rs"), "// 中性来源测试夹具。\n").unwrap();
                fs::write(root.join("Cargo.toml"), format!("[package]\nname='{package}'\nversion='0.1.0'\nedition='2024'\n")).unwrap();
            }
            // 全部使用仓内 path，fixture 没有 registry 依赖，也没有测试用 target/profile 改写。
            manifest.push_str(&format!("{package}={{path='third_party/{directory}'}}\n"));
        }
        fs::write(self.sdk.join("Cargo.toml"), manifest).unwrap();
        fs::write(self.sdk.join("src/lib.rs"), "// 中性 SDK 入口夹具。\n").unwrap();
    }

    fn config(&self, source: &str) {
        fs::write(self.editor.join(CONFIG_NAME), format!("format=1\n[source]\n{source}\n")).unwrap();
    }

    fn local_cargo(&self) -> PathBuf {
        fs::create_dir(self.editor.join(".cargo")).unwrap();
        fs::write(self.editor.join(".cargo/config.toml"), "include = [{path='local-dev.toml',optional=true}]\n").unwrap();
        let mut config = "[resolver]\nlockfile-path='.local/sdk/Cargo.lock'\n[patch.crates-io]\n\
            feathrise_runtime={path='../feathrise_runtime'}\n".to_owned();
        for (package, directory) in PATCHES {
            config.push_str(&format!("{package}={{path='../feathrise_patches/{directory}'}}\n"));
        }
        let path = self.editor.join(".cargo/local-dev.toml");
        fs::write(&path, config).unwrap();
        path
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // UUID 夹具不保存作者文件；递归清理前再次确认仍位于本次创建的临时根。
        let actual = self.root.canonicalize().unwrap();
        assert_eq!(actual, self.root);
        assert_eq!(actual.parent(), Some(std::env::temp_dir().canonicalize().unwrap().as_path()));
        assert!(actual.file_name().unwrap().to_string_lossy().starts_with("feathrise-sdk-"));
        fs::remove_dir_all(actual).unwrap();
    }
}

fn generated(source: &SdkSource) -> Value {
    toml::from_str(&source.apply_template(MINIMAL_TEMPLATE).unwrap()).unwrap()
}

#[test]
fn template_uses_scene_sdk_and_rejects_legacy_source() {
    let fixture = Fixture::new();
    let template = include_str!("../templates/empty/Cargo.toml");
    fixture.config("kind='registry'\nversion='0.2.0'\ngit='https://example.invalid/patches.git'\nrev='3c251d3530980b66e49b4748769db36ae9c6bd5a'");
    assert!(SdkSource::load(&fixture.editor, None).is_err());

    fixture.config("kind='path'\npath='../feathrise_runtime'\npatch_path='../feathrise_runtime/third_party'");
    let candidate = SdkSource::load(&fixture.editor, None).unwrap().unwrap();
    let current: Value = toml::from_str(&candidate.apply_template(template).unwrap()).unwrap();
    assert_eq!(current["dependencies"]["bevy"]["version"].as_str(), Some("=0.20.1"));
    assert!(current["patch"]["crates-io"].get("parley").is_none());
    assert!(current["patch"]["crates-io"].get("bevy_extract").is_some());

    // 同版本的旧 SDK 即使目录里残留场景 crate，新工程仍按其实际依赖合同校验。
    let sdk_manifest = fixture.sdk.join("Cargo.toml");
    let legacy = fs::read_to_string(&sdk_manifest).unwrap()
        .replace("feathrise_scene_content={", "feathrise_map_content={");
    fs::write(&sdk_manifest, legacy).unwrap();
    let error = SdkSource::load(&fixture.editor, None).err().expect("旧地图版源码必须拒绝");
    assert!(error.contains("缺少 feathrise_scene_content 本地依赖"));
}

#[test]
fn explicit_sibling_configuration_uses_matching_source() {
    let fixture = Fixture::new();
    let template = include_str!("../templates/empty/Cargo.toml");
    let configuration = fixture.editor.join(CONFIG_NAME);
    fixture.config("kind='path'\npath='../feathrise_runtime'\npatch_path='../feathrise_patches'");
    {
        let source = SdkSource::load(&fixture.editor, None).unwrap().unwrap();
        let value: Value = toml::from_str(&source.apply_template(template).unwrap()).unwrap();
        let sdk = &value["dependencies"]["feathrise_runtime"];
        let expected_sdk = super::super::toml_path(&fixture.sdk).unwrap();
        assert_eq!(sdk["path"].as_str(), Some(expected_sdk.as_str()));
        assert_eq!(value["dependencies"]["bevy"]["version"].as_str(), Some("=0.20.1"));
        assert_eq!(sdk["default-features"].as_bool(), Some(false));
        assert!(sdk.get("version").is_none());
        assert!(sdk.get("git").is_none());
        for (package, directory) in PATCHES {
            let expected = super::super::toml_path(&fixture.root.join("feathrise_patches").join(directory)).unwrap();
            assert_eq!(value["patch"]["crates-io"][package]["path"].as_str(), Some(expected.as_str()));
        }
        let mut command = Command::new("cargo");
        source.apply_network_policy(&mut command);
        assert!(command.get_args().any(|arg| arg == "--offline"));
        assert!(configuration.exists());
    }
    // 显式本地配置缺少配套源码时继续报错，不偷偷替作者切到公开来源。
    assert!(fixture.sdk.starts_with(&fixture.root));
    let unused = fixture.root.join("unused-sdk");
    assert!(unused.starts_with(&fixture.root));
    fs::rename(&fixture.sdk, unused).unwrap();
    let error = SdkSource::load(&fixture.editor, None).err().expect("缺少配套源码应提示配置路径");
    assert!(error.contains(CONFIG_NAME));
    assert!(error.contains("SDK 本地目录不存在"));
}

#[test]
fn missing_configuration_does_not_probe_sibling_sdk() {
    let fixture = Fixture::new();
    let relocated = fixture.root.join("接收方安装目录/编辑器");
    fs::create_dir_all(&relocated).unwrap();
    assert!(fixture.editor.parent().unwrap().join("feathrise_runtime").is_dir());
    assert!(!relocated.parent().unwrap().join("feathrise_runtime").exists());
    for directory in [&fixture.editor, &relocated] {
        assert!(SdkSource::load(directory, None).unwrap().is_none());
        assert!(!directory.join(CONFIG_NAME).exists());
    }
}

#[test]
fn development_inherits_cargo_override_and_packaged_template_keeps_its_selected_source() {
    let fixture = Fixture::new();
    let local = fixture.local_cargo();
    let before = fs::read(&local).unwrap();
    // 未被 include 的旧配置不能抢占当前 Cargo 配方，也不再要求另一份 sdk-source.toml。
    fs::write(fixture.editor.join(".cargo/local-sdk.toml"), "已失效的旧配置").unwrap();
    let source = SdkSource::load(&fixture.editor, Some(&fixture.editor)).unwrap().unwrap();
    let value = generated(&source);
    assert_eq!(value["dependencies"]["feathrise_runtime"]["path"].as_str(),
        Some(super::super::toml_path(&fixture.sdk).unwrap().as_str()));
    for (package, directory) in PATCHES {
        let expected = super::super::toml_path(&fixture.root.join("feathrise_patches").join(directory)).unwrap();
        assert_eq!(value["patch"]["crates-io"][package]["path"].as_str(), Some(expected.as_str()));
    }
    assert!(!fixture.editor.join(CONFIG_NAME).exists());
    assert_eq!(fs::read(&local).unwrap(), before);
    // 内嵌发行模板不给出源码编辑器根，即使目录里存在本地配置也保持打包选定的配方。
    assert!(SdkSource::load(&fixture.editor, None).unwrap().is_none());
    fixture.config(&format!("kind='git'\ngit='https://example.invalid/sdk.git'\nrev='{}'", "a".repeat(40)));
    for editor in [None, Some(fixture.editor.as_path())] {
        let selected = generated(&SdkSource::load(&fixture.editor, editor).unwrap().unwrap());
        assert_eq!(selected["dependencies"]["feathrise_runtime"]["rev"].as_str(), Some("a".repeat(40).as_str()));
        assert!(selected["dependencies"]["feathrise_runtime"].get("path").is_none());
    }
}

#[test]
fn development_inherits_only_enabled_render_patches_from_the_same_checkout() {
    let fixture = Fixture::new();
    let local = fixture.local_cargo();
    let base = fs::read_to_string(&local).unwrap();
    let write_patch = |repo: &str, name: &str| {
        let directory = fixture.root.join(repo).join(name);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("Cargo.toml"), format!("[package]\nname='{name}'\nversion='0.20.1'\n")).unwrap();
    };
    write_patch("feathrise_patches", "bevy_mesh");
    write_patch("feathrise_patches", "bevy_pbr");
    let load = || SdkSource::load(&fixture.editor, Some(&fixture.editor));
    for enabled in [&[][..], &["bevy_pbr"], &["bevy_mesh"], &["bevy_mesh", "bevy_pbr"]] {
        let mut config = base.clone();
        for name in enabled {
            config.push_str(&format!("{name}={{path='../feathrise_patches/{name}'}}\n"));
        }
        fs::write(&local, &config).unwrap();
        let value = generated(&load().unwrap().unwrap());
        let patches = value["patch"]["crates-io"].as_table().unwrap();
        assert_eq!(patches.len(), PATCHES.len() + enabled.len());
        for &name in enabled {
            let expected = super::super::toml_path(&fixture.root.join("feathrise_patches").join(name)).unwrap();
            assert_eq!(patches[name]["path"].as_str(), Some(expected.as_str()));
        }
        assert_eq!(fs::read_to_string(&local).unwrap(), config);
    }

    // 显式包含旧配置文件时同样继承两项；显式 sdk-source.toml 则独立选择来源。
    let legacy = fixture.editor.join(".cargo/local-sdk.toml");
    fs::rename(local, &legacy).unwrap();
    fs::write(fixture.editor.join(".cargo/config.toml"), "include=['local-sdk.toml']\n").unwrap();
    assert_eq!(generated(&load().unwrap().unwrap())["patch"]["crates-io"].as_table().unwrap().len(), 10);
    write_patch("other", "bevy_pbr");
    fs::write(&legacy, format!("{base}bevy_pbr={{path='../other/bevy_pbr'}}\n")).unwrap();
    let error = load().err().unwrap();
    assert!(error.contains("bevy_pbr 不属于同一补丁仓"), "{error}");
    fixture.config("kind='path'\npath='../feathrise_runtime'");
    assert_eq!(generated(&load().unwrap().unwrap())["patch"]["crates-io"].as_table().unwrap().len(), PATCHES.len());
}

#[test]
fn incomplete_or_missing_development_source_never_falls_back_to_the_public_sdk() {
    let fixture = Fixture::new();
    let local = fixture.local_cargo();
    let original = fs::read_to_string(&local).unwrap();
    fs::write(&local, original.replace("bevy_extract={path='../feathrise_patches/bevy_extract'}\n", "")).unwrap();
    let error = SdkSource::load(&fixture.editor, Some(&fixture.editor)).err().unwrap();
    assert!(error.contains("缺少 bevy_extract"), "{error}");
    fs::write(&local, original.replace("../feathrise_runtime", "../missing-sdk")).unwrap();
    let error = SdkSource::load(&fixture.editor, Some(&fixture.editor)).err().unwrap();
    assert!(error.contains("feathrise_runtime 目录不可读"), "{error}");
}

#[test]
fn public_template_creates_and_reopens_while_cargo_is_unusable() {
    let fixture = Fixture::new();
    let installation = fixture.root.join("接收方 安装目录").join("编辑器");
    let control = crate::build_process::BuildControl::default();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("templates/empty");
    let expected: Value = toml::from_str(&fs::read_to_string(source.join("Cargo.toml")).unwrap()).unwrap();
    let runtime = &expected["dependencies"]["feathrise_runtime"];
    let patch = &expected["patch"]["crates-io"]["bevy_render"];
    let lock = fs::read(source.join("Cargo.lock")).unwrap();
    fs::create_dir_all(&installation).unwrap();
    let embedded = bevy_embedded_assets::EmbeddedAssetReader::preloaded()
        .load_path_sync(&Path::new(super::super::resources::DIRECTORY).join("Cargo.toml"))
        .is_ok();
    println!("FEATHRISE_PUBLIC_TEMPLATE_EMBEDDED={embedded}");
    if !embedded {
        // 用正式模板配方构造接收方布局；作者对模板单独运行 Cargo 产生的 target 不属于交付内容。
        let editor = Path::new(env!("CARGO_MANIFEST_DIR"));
        let template = installation.join("templates/empty");
        let (manifest, lock, _) = super::super::empty::copy_template(editor, editor, &template, &control).unwrap();
        fs::write(template.join("Cargo.toml"), manifest).unwrap();
        fs::write(template.join("Cargo.lock"), lock).unwrap();
    }
    fs::write(installation.join("Cargo.lock"), "version = 4\n").unwrap();

    // Cargo 会读取工程祖先中的配置；故意让夹具中的 Cargo 启动失败，防止热缓存掩盖联网回归。
    let cargo_config = fixture.root.join(".cargo");
    fs::create_dir(&cargo_config).unwrap();
    fs::write(cargo_config.join("config.toml"), "[不可解析").unwrap();

    for (name, view, explicit) in [
        ("默认 工程", feathrise_runtime::GameView::ThirdPerson, false),
        ("显式 工程", feathrise_runtime::GameView::FixedTopDown, true),
    ] {
        // 等价配置应和默认来源共用模板锁，即使目标机器暂时无法启动 Cargo。
        if explicit {
            let [sdk_key, patch_key] = [runtime, patch].map(|source| {
                if source.get("tag").is_some() { "tag" } else { "rev" }
            });
            let text = format!(
                "format = 1\n[source]\nkind = 'git'\ngit = {}\n{sdk_key} = {}\npatch_git = {}\npatch_{patch_key} = {}\n",
                runtime["git"], runtime[sdk_key], patch["git"], patch[patch_key],
            );
            fs::write(installation.join(CONFIG_NAME), text).unwrap();
        }
        let destination = fixture.root.join(name);
        let project = super::super::create_empty_with_control(
            &destination, name, &installation, &control, view,
        ).unwrap();
        assert_eq!(project, destination);
        assert_eq!(fs::read(project.join("Cargo.lock")).unwrap(), lock);
        for file in ["build.rs", "README.md", "src/main.rs", "src/controller.rs"] {
            assert_eq!(fs::read(project.join(file)).unwrap(), fs::read(source.join(file)).unwrap(), "{file}");
        }
        let actual: Value = toml::from_str(&fs::read_to_string(project.join("Cargo.toml")).unwrap()).unwrap();
        assert_eq!(actual["dependencies"], expected["dependencies"]);
        assert_eq!(actual["features"], expected["features"], "新建工程必须保留开发/导出共用的特性声明");
        assert_eq!(actual["patch"], expected["patch"]);
        let reopened = crate::project::open(&project).unwrap();
        assert_eq!(reopened.name, name);
        let assets = project.join("assets");
        assert!(feathrise_project::ProjectScenes::load(&assets).unwrap().entries.is_empty());
        let context = feathrise_runtime::ProjectContext::load(&project, "feathrise_game_template").unwrap();
        assert_eq!(feathrise_runtime::GameView::load(&context).unwrap(), view);
    }
    assert!(fs::read_dir(&fixture.root).unwrap().all(|entry| {
        !entry.unwrap().file_name().to_string_lossy().starts_with(".editor-create-")
    }));
}

#[test]
fn version_tag_patches_work_with_git_and_registry_sdk_sources() {
    let fixture = Fixture::new();
    let git = "kind='git'\ngit='https://example.invalid/sdk.git'\ntag='0.3.0'\npatch_git='https://example.invalid/patches.git'";
    let registry = "kind='registry'\nversion='0.3.0'\ngit='https://example.invalid/patches.git'";
    for (base, key) in [(git, "patch_"), (registry, "")] {
        fixture.config(&format!("{base}\n{key}tag='0.3.0'"));
        let source = SdkSource::load(&fixture.editor, None).unwrap().unwrap();
        let manifest = generated(&source);
        if key == "patch_" {
            let sdk = &manifest["dependencies"]["feathrise_runtime"];
            assert_eq!(sdk["tag"].as_str(), Some("0.3.0"));
            assert!(sdk.get("rev").is_none());
        }
        for (name, _) in PATCHES {
            let patch = &manifest["patch"]["crates-io"][name];
            assert_eq!(patch["tag"].as_str(), Some("0.3.0"));
            assert!(patch.get("rev").is_none());
        }
        for reference in [format!("{key}tag=''"), format!("{key}tag='0.3.0'\n{key}rev='{}'", "b".repeat(40))] {
            fixture.config(&format!("{base}\n{reference}"));
            assert!(SdkSource::load(&fixture.editor, None).is_err());
        }
    }
}

#[test]
fn explicit_local_paths_keep_explicit_patch_layout_and_are_not_cwd_relative() {
    let fixture = Fixture::new();
    fixture.config("kind='path'\npath='../feathrise_runtime'\npatch_path='../feathrise_runtime/third_party'");
    let source = SdkSource::load(&fixture.editor, None).unwrap().unwrap();
    {
        let value = generated(&source);
        assert_eq!(value["dependencies"]["feathrise_runtime"]["path"].as_str(), Some(super::super::toml_path(&fixture.sdk).unwrap().as_str()));
        assert_eq!(value["bin"][0]["path"].as_str(), Some("src/main.rs"));
        assert_eq!(value["dependencies"]["feathrise_runtime"]["default-features"].as_bool(), Some(false));
        for (package, directory) in PATCHES {
            let expected = super::super::toml_path(&fixture.sdk.join("third_party").join(directory)).unwrap();
            assert_eq!(value["patch"]["crates-io"][package]["path"].as_str(), Some(expected.as_str()));
        }
    }
    let mut command = Command::new("cargo");
    source.apply_network_policy(&mut command);
    assert!(command.get_args().any(|arg| arg == "--offline"));
    let renamed = fixture.root.join("本地 SDK 带空格");
    fs::rename(&fixture.sdk, &renamed).unwrap();
    fixture.config("kind='path'\npath='../本地 SDK 带空格'\npatch_path='../本地 SDK 带空格/third_party'");
    assert!(SdkSource::load(&fixture.editor, None).is_ok());
    // 原路径仍存在与否不控制显式配置，绝对 Unicode 路径也按 TOML 正确编码。
    let path = super::super::toml_path(&renamed).unwrap();
    fixture.config(&format!("kind='path'\npath={}\npatch_path='../本地 SDK 带空格/third_party'", Value::String(path)));
    assert!(SdkSource::load(&fixture.editor, None).is_ok());
}

#[test]
fn cached_templates_keep_relative_sdk_paths_bound_to_external_configuration() {
    let fixture = Fixture::new();
    fixture.config("kind='path'\npath='../feathrise_runtime'\npatch_path='../feathrise_runtime/third_party'");
    let cached = fixture.root.join("缓存/资源身份");
    let template = cached.join("templates/empty");
    fs::create_dir_all(template.join("src")).unwrap();
    // 缓存夹具沿用正式模板的唯一project入口，再由工程UUID派生实际目标名。
    let source = "[package]\nname = \"feathrise_game_template\"\nversion = \"0.1.0\"\nedition = \"2024\"\ndefault-run = \"project\"\n[[bin]]\nname = \"project\"\npath = \"src/main.rs\"\n[dependencies]\nfeathrise_runtime = { path = \"ignored\", default-features = false }\n\n[profile.dev]\nopt-level = 0\n\n[profile.dev.package.\"*\"]\nopt-level = 3\n\n[profile.render-dev]\ninherits = \"dev\"\n";
    fs::write(template.join("Cargo.toml"), source).unwrap();
    fs::write(template.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(template.join("build.rs"), "fn main() {}\n").unwrap();
    fs::write(template.join("README.md"), "缓存中的中性模板\n").unwrap();
    fs::write(template.join("Cargo.lock"), "version = 4\n").unwrap();
    // 缓存中的同名配置不是来源入口；安装目录则只有 SDK 配置，没有模板和种子锁。
    fs::write(cached.join(CONFIG_NAME), "不是有效的 SDK 配置").unwrap();
    assert!(!fixture.editor.join("templates").exists());
    assert!(!fixture.editor.join("Cargo.lock").exists());
    let configuration_before = fs::read(fixture.editor.join(CONFIG_NAME)).unwrap();
    let project = fixture.root.join("生成缓存工程");
    let project_id = super::super::new_uuid().unwrap();
    super::super::empty::write_with_sdk_configuration(
        &project,
        "缓存模板工程",
        &project_id,
        &cached,
        &fixture.editor,
        &crate::build_process::BuildControl::default(),
        feathrise_runtime::GameView::ThirdPerson,
    ).unwrap();

    let manifest: Value = toml::from_str(&fs::read_to_string(project.join("Cargo.toml")).unwrap()).unwrap();
    let target = format!("project-{project_id}");
    assert_eq!(manifest["bin"].as_array().unwrap().len(), 1);
    assert_eq!(manifest["bin"][0]["name"].as_str(), Some(target.as_str()));
    assert_eq!(manifest["package"]["default-run"].as_str(), Some(target.as_str()));
    let expected = super::super::toml_path(&fixture.sdk).unwrap();
    assert_eq!(manifest["dependencies"]["feathrise_runtime"]["path"].as_str(), Some(expected.as_str()));
    for (package, directory) in PATCHES {
        let expected = super::super::toml_path(&fixture.sdk.join("third_party").join(directory)).unwrap();
        assert_eq!(manifest["patch"]["crates-io"][package]["path"].as_str(), Some(expected.as_str()));
    }
    assert_eq!(manifest["profile"]["dev"]["opt-level"].as_integer(), Some(0));
    assert_eq!(manifest["profile"]["dev"]["package"]["*"]["opt-level"].as_integer(), Some(3));
    assert_eq!(manifest["profile"]["dev"]["package"].as_table().unwrap().len(), 1);
    assert_eq!(manifest["profile"]["render-dev"]["inherits"].as_str(), Some("dev"));
    assert_eq!(manifest["profile"]["render-dev"].as_table().unwrap().len(), 1);
    assert_eq!(fs::read_to_string(project.join("README.md")).unwrap(), "缓存中的中性模板\n");
    assert!(project.join("Cargo.lock").is_file());
    assert_eq!(fs::read(fixture.editor.join(CONFIG_NAME)).unwrap(), configuration_before);
    assert_eq!(fs::read_to_string(template.join("Cargo.lock")).unwrap(), "version = 4\n");
    assert_eq!(fs::read_to_string(template.join("Cargo.toml")).unwrap(), source);
}

#[test]
fn malformed_or_incomplete_source_never_silently_falls_back() {
    let fixture = Fixture::new();
    for source in [
        "kind='path'\npath='missing'",
        "kind='path'\npath=''",
        "kind='path'\npath='../feathrise_runtime'\nrev='ignored'",
        "kind='git'\ngit='https://example.invalid/sdk.git'",
        "kind='git'\ngit='https://example.invalid/sdk.git'\ntag=''",
        "kind='git'\ngit='https://example.invalid/sdk.git'\ntag='0.3.0'\nrev='0000000000000000000000000000000000000000'",
        "kind='git'\ngit='https://example.invalid/sdk.git'\nrev='main'",
        "kind='git'\ngit='https://example.invalid/sdk.git'\nrev='abc123'",
        "kind='git'\ngit='https://example.invalid/sdk.git'\nrev='000000000000000000000000000000000000000g'",
        "kind='git'\ngit='https://example.invalid/sdk.git'\nrev='0000000000000000000000000000000000000000'\nbranch='main'",
        "kind='git'\ngit='local/path'\nrev='0000000000000000000000000000000000000000'",
        "kind='git'\ngit='https://example.invalid/sdk.git#main'\nrev='0000000000000000000000000000000000000000'",
    ] {
        fixture.config(source);
        let before = fs::read(fixture.editor.join(CONFIG_NAME)).unwrap();
        let error = SdkSource::load(&fixture.editor, None).err().expect("错误配置必须拒绝");
        assert!(error.contains("SDK 配置位置："), "{error}");
        assert!(error.contains("不会改写已创建工程的 Cargo 文件"));
        assert_eq!(fs::read(fixture.editor.join(CONFIG_NAME)).unwrap(), before);
    }
    fs::write(fixture.editor.join(CONFIG_NAME), "format=2\n[source]\nkind='path'\npath='../feathrise_runtime'").unwrap();
    assert!(SdkSource::load(&fixture.editor, None).err().unwrap().contains("版本"));
    fs::write(fixture.editor.join(CONFIG_NAME), " ".repeat(CONFIG_LIMIT + 1)).unwrap();
    assert!(SdkSource::load(&fixture.editor, None).err().unwrap().contains("16 KiB"));
    fixture.config("kind='path'\npath='../feathrise_runtime'\npatch_path='../feathrise_runtime/third_party'");
    fs::write(fixture.sdk.join("third_party/bevy_extract/Cargo.toml"), "[package]\nname='other-package'\n").unwrap();
    assert!(SdkSource::load(&fixture.editor, None).err().unwrap().contains("包身份"));
}

#[test]
fn git_source_has_one_revision_for_sdk_and_all_patches_without_sibling_requirement() {
    let fixture = Fixture::new();
    let revision = "ABCDEF0123".repeat(4);
    fixture.config(&format!("kind='git'\ngit='https://example.invalid/sdk.git'\nrev='{revision}'"));
    fs::rename(&fixture.sdk, fixture.root.join("unused-sdk")).unwrap();
    let source = SdkSource::load(&fixture.editor, None).unwrap().unwrap();
    let value = generated(&source);
    let sdk = &value["dependencies"]["feathrise_runtime"];
    assert_eq!(sdk["rev"].as_str(), Some(revision.to_ascii_lowercase().as_str()));
    assert!(sdk.get("path").is_none());
    for (package, _) in PATCHES {
        let patch = &value["patch"]["crates-io"][package];
        assert_eq!(patch["git"], sdk["git"]);
        assert_eq!(patch["rev"], sdk["rev"]);
        assert!(patch.get("path").is_none());
    }
    let mut command = Command::new("cargo");
    source.apply_network_policy(&mut command);
    assert!(!command.get_args().any(|arg| arg == "--offline"));
}

#[test]
fn separate_patch_checkout_is_used_for_path_and_git_sources() {
    let fixture = Fixture::new();
    let patches = fixture.root.join("单独补丁仓");
    fs::rename(fixture.sdk.join("third_party"), &patches).unwrap();
    fixture.config("kind='path'\npath='../feathrise_runtime'\npatch_path='../单独补丁仓'");
    let manifest = generated(&SdkSource::load(&fixture.editor, None).unwrap().unwrap());
    for (package, directory) in PATCHES {
        let path = super::super::toml_path(&patches.join(directory)).unwrap();
        assert_eq!(manifest["patch"]["crates-io"][package]["path"].as_str(), Some(path.as_str()));
    }

    let sdk_rev = "a".repeat(40);
    let patch_rev = "b".repeat(40);
    let git = format!("kind='git'\ngit='https://example.invalid/sdk.git'\nrev='{sdk_rev}'\npatch_git='https://example.invalid/patches.git'");
    fixture.config(&git);
    assert!(SdkSource::load(&fixture.editor, None).is_err());
    fixture.config(&format!("{git}\npatch_rev='{patch_rev}'"));
    let manifest = generated(&SdkSource::load(&fixture.editor, None).unwrap().unwrap());
    assert_eq!(manifest["dependencies"]["feathrise_runtime"]["rev"].as_str(), Some(sdk_rev.as_str()));
    for (package, _) in PATCHES {
        let patch = &manifest["patch"]["crates-io"][package];
        assert_eq!(patch["git"].as_str(), Some("https://example.invalid/patches.git"));
        assert_eq!(patch["rev"].as_str(), Some(patch_rev.as_str()));
    }
}

#[test]
fn registry_source_pins_sdk_version_and_git_patches_without_a_sibling_checkout() {
    let fixture = Fixture::new();
    let revision = "ABCDEF0123".repeat(4);
    fixture.config(&format!("kind='registry'\nversion='0.3.0-beta.1'\ngit='https://example.invalid/sdk.git'\nrev='{revision}'"));
    fs::rename(&fixture.sdk, fixture.root.join("unused-sdk")).unwrap();
    let source = SdkSource::load(&fixture.editor, None).unwrap().unwrap();
    let value = generated(&source);
    let sdk = &value["dependencies"]["feathrise_runtime"];
    assert_eq!(sdk["version"].as_str(), Some("=0.3.0-beta.1"));
    assert_eq!(sdk["default-features"].as_bool(), Some(false));
    for key in ["path", "git", "rev", "registry"] {
        assert!(sdk.get(key).is_none(), "crates.io SDK 不携带本机路径或 Git 来源");
    }
    assert_eq!(value["patch"]["crates-io"].as_table().unwrap().len(), PATCHES.len());
    for (package, _) in PATCHES {
        let patch = &value["patch"]["crates-io"][package];
        assert_eq!(patch["git"].as_str(), Some("https://example.invalid/sdk.git"));
        assert_eq!(patch["rev"].as_str(), Some(revision.to_ascii_lowercase().as_str()));
        assert!(patch.get("path").is_none());
        assert!(patch.get("version").is_none());
    }
    let mut command = Command::new("cargo");
    source.apply_network_policy(&mut command);
    assert!(!command.get_args().any(|arg| arg == "--offline"));
}

#[test]
fn registry_configuration_rejects_version_ranges_and_unpinned_patch_sources() {
    let fixture = Fixture::new();
    let revision = "a".repeat(40);
    for version in ["", "main", "*", "^0.1.0", "0.1", " 0.1.0"] {
        fixture.config(&format!("kind='registry'\nversion='{version}'\ngit='https://example.invalid/sdk.git'\nrev='{revision}'"));
        let before = fs::read(fixture.editor.join(CONFIG_NAME)).unwrap();
        assert!(SdkSource::load(&fixture.editor, None).is_err(), "{version}");
        assert_eq!(fs::read(fixture.editor.join(CONFIG_NAME)).unwrap(), before);
    }
    for extra in ["rev='main'", "rev='abc123'", "rev='000000000000000000000000000000000000000g'", "rev='aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'\npath='../feathrise_runtime'"] {
        fixture.config(&format!("kind='registry'\nversion='0.1.0'\ngit='https://example.invalid/sdk.git'\n{extra}"));
        assert!(SdkSource::load(&fixture.editor, None).is_err(), "{extra}");
    }
}

#[test]
fn existing_project_network_policy_is_read_only_and_does_not_assume_new_source_config() {
    let fixture = Fixture::new();
    // 即使当前新建配置已经坏掉或改变，F12 仍只解释旧工程自己的 manifest。
    fs::write(fixture.editor.join(CONFIG_NAME), "broken new configuration").unwrap();
    let manifest = fixture.root.join("Cargo.toml");
    for (source, offline) in [
        ("[dependencies]\nfeathrise_runtime={path='current-sdk'}", true),
        ("[dependencies]\nmy_alias={package='feathrise_runtime',path='current-sdk'}", true),
        ("[dependencies]\nbevy_feathrise={path='old-sdk'}", true),
        ("[dependencies]\nnew_editor_game_runtime={path='old-sdk'}", true),
        ("[dependencies]\nmy_alias={package='bevy_feathrise',path='old-sdk'}", true),
        ("[dependencies]\nbevy_feathrise={git='https://example.invalid/old.git',rev='old-author-rev'}", false),
        ("[dependencies]\nbevy_feathrise={workspace=true}", false),
        ("[dependencies]\nbevy_feathrise={version='=0.1.0'}", false),
        ("[dependencies]\nbevy_feathrise={version='=0.1.0'}\n[patch.crates-io]\nbevy_render={git='https://example.invalid/sdk.git',rev='old-author-rev'}", false),
        ("[dependencies]\nbevy_feathrise={path='old-sdk'}\ncustom={git='https://example.invalid/custom.git'}", false),
        ("[dependencies]\nbevy_feathrise={path='old-sdk'}\ncustom={workspace=true}", false),
        ("[dependencies]\ncustom_engine={path='old-sdk'}", false),
    ] {
        fs::write(&manifest, source).unwrap();
        let mut command = Command::new("cargo");
        apply_project_network_policy(&read_manifest(&manifest).unwrap(), &mut command);
        assert_eq!(command.get_args().any(|arg| arg == "--offline"), offline, "{source}");
        assert_eq!(fs::read_to_string(&manifest).unwrap(), source);
    }
    fs::write(&manifest, " ".repeat(MANIFEST_LIMIT + 1)).unwrap();
    assert!(read_manifest(&manifest).unwrap_err().contains("64 KiB"));
}

#[test]
fn sdk_override_preserves_workspace_settings_and_unrelated_patches() {
    let fixture = Fixture::new();
    fixture.config("kind='path'\npath='../feathrise_runtime'\npatch_path='../feathrise_patches'");
    let source = SdkSource::load(&fixture.editor, None).unwrap().unwrap();
    let custom = MINIMAL_TEMPLATE.replace("src/main.rs", "../shared/main.rs");
    let custom = format!("{custom}\n[workspace]\nresolver='3'\n[patch.crates-io]\nother={{path='other'}}\n");
    let generated: Value = toml::from_str(&source.apply_template(&custom).unwrap()).unwrap();
    assert_eq!(generated["bin"][0]["path"].as_str(), Some("../shared/main.rs"));
    assert_eq!(generated["workspace"]["resolver"].as_str(), Some("3"));
    assert_eq!(generated["patch"]["crates-io"]["other"]["path"].as_str(), Some("other"));
    assert!(generated["patch"]["crates-io"]["bevy_render"].get("path").is_some());
}

fn checked_output(command: &mut Command) -> std::process::Output {
    let result = command.output().unwrap();
    assert!(result.status.success(), "{:?}\n{}\n{}", command, String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    result
}

fn file_url(path: &Path) -> String {
    let normalized = super::super::toml_path(path).unwrap();
    let mut encoded = String::from("file:///");
    for byte in normalized.bytes() {
        if byte.is_ascii_alphanumeric() || b"/:.-_~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

#[test]
fn local_git_cargo_metadata_resolves_sdk_and_eight_patches_from_the_exact_commit() {
    let fixture = Fixture::new();
    checked_output(Command::new("git").args(["init", "--quiet"]).arg(&fixture.sdk));
    checked_output(Command::new("git").arg("-C").arg(&fixture.sdk).args(["add", "."]));
    checked_output(Command::new("git").arg("-C").arg(&fixture.sdk).args([
        "-c", "user.name=Feathrise fixture", "-c", "user.email=fixture@example.invalid",
        "-c", "commit.gpgsign=false", "commit", "--quiet", "-m", "中性 SDK 来源夹具",
    ]));
    let revision = checked_output(Command::new("git").arg("-C").arg(&fixture.sdk).args(["rev-parse", "HEAD"]));
    let revision = String::from_utf8(revision.stdout).unwrap().trim().to_owned();
    fixture.config(&format!("kind='git'\ngit='{}'\nrev='{revision}'", file_url(&fixture.sdk)));
    let source = SdkSource::load(&fixture.editor, None).unwrap().unwrap();
    let project = fixture.root.join("生成 工程");
    fs::create_dir_all(project.join("src")).unwrap();
    fs::write(project.join("src/main.rs"), "fn main() {}\n").unwrap();
    let manifest = source.apply_template(MINIMAL_TEMPLATE).unwrap();
    fs::write(project.join("Cargo.toml"), &manifest).unwrap();
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    // 零 registry 依赖的真实 file:// checkout；没有编译、target 切换或网络 registry 获取。
    let output = checked_output(Command::new(cargo).args(["metadata", "--format-version=1", "--manifest-path"]).arg(project.join("Cargo.toml")).current_dir(&project));
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let packages = metadata["packages"].as_array().unwrap();
    assert_eq!(packages.len(), 11); // 游戏、SDK、场景内容和八项补丁共用此提交。
    let sdk = packages.iter().find(|package| package["name"] == "feathrise_runtime").unwrap();
    assert_eq!(sdk["version"], "0.2.0");
    let source = sdk["source"].as_str().unwrap();
    assert!(source.ends_with(&format!("#{revision}")));
    for (name, _) in PATCHES {
        let package = packages.iter().find(|package| package["name"] == name).unwrap();
        assert_eq!(package["source"].as_str(), Some(source));
    }
    assert_eq!(fs::read_to_string(project.join("Cargo.toml")).unwrap(), manifest);
}
