//! 新建工程的 SDK 来源；源码开发还继承当前编辑器启用的本机渲染补丁。

use super::manifest::{self, GitPin, PATCHES, scene_registry_sdk_version};
use serde::Deserialize;
use std::{
    fs::File,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    process::Command,
};
use toml::{Value, map::Map};

const CONFIG_LIMIT: usize = 16 * 1024;
const MANIFEST_LIMIT: usize = 64 * 1024;
const CONFIG_NAME: &str = "sdk-source.toml";

fn validate_bevy(requirement: Option<&str>) -> Result<(), String> {
    match requirement.map(|version| version.trim_start_matches('=')) {
        None | Some("0.20.1") => Ok(()),
        Some(version) => Err(format!("场景工程模板需要 Bevy 0.20.1，SDK 指定了 {version}")),
    }
}

pub(super) fn requires_editor_data(manifest: &Value) -> bool {
    // 旧公开修订要求显式作者目录。以最终模板清单为准，源码模板和发行模板使用同一判断。
    manifest.get("dependencies")
        .and_then(|dependencies| dependencies.get("feathrise_runtime"))
        .and_then(|runtime| runtime.get("rev"))
        .and_then(Value::as_str)
        == Some("92805cf32f07652eb435206601f3f5237770a018")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Configuration {
    format: u32,
    source: SourceConfiguration,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum SourceConfiguration {
    Path { path: String, patch_path: Option<String> },
    Git { git: String, rev: Option<String>, tag: Option<String>, patch_git: Option<String>, patch_rev: Option<String>, patch_tag: Option<String>, bevy_version: Option<String> },
    Registry { version: String, git: String, rev: Option<String>, tag: Option<String>, bevy_version: Option<String> },
}

#[derive(PartialEq, Eq)]
pub(super) enum SdkSource {
    Path { root: PathBuf, patches: PathBuf, packages: Vec<(&'static str, &'static str)> },
    Git { sdk: GitPin, patches: GitPin },
    Registry { version: String, patches: GitPin },
}

impl SdkSource {
    pub(super) fn load(configuration_root: &Path, editor: Option<&Path>) -> Result<Option<Self>, String> {
        Self::load_checked(configuration_root, editor).map_err(|error| {
            crate::environment_diagnostics::sdk_configuration_failure(&configuration_root.join(CONFIG_NAME), error)
        })
    }

    fn load_checked(configuration_root: &Path, editor: Option<&Path>) -> Result<Option<Self>, String> {
        // 这是 sdk-source.toml 的实际父目录，不一定是解出的模板/字体等静态资源根。
        let file = configuration_root.join(CONFIG_NAME);
        let text = match File::open(&file) {
            Ok(stream) => read_bounded(stream, CONFIG_LIMIT, &file)?,
            // 源码开发的新工程继承编辑器本地覆盖；发行模板不查找开发机的 Cargo 配置。
            Err(error) if error.kind() == ErrorKind::NotFound => return editor.map(Self::from_editor).transpose().map(Option::flatten),
            Err(error) => return Err(format!("SDK 来源配置不可读（{}）：{error}", file.display())),
        };
        Self::parse_configuration(&text, &file).map(Some)
    }

    fn parse_configuration(text: &str, file: &Path) -> Result<Self, String> {
        let configuration: Configuration = toml::from_str(text)
            .map_err(|error| format!("SDK 来源配置无效（{}）：{error}", file.display()))?;
        if configuration.format != 1 {
            return Err(format!("SDK 来源配置版本不支持：{}", configuration.format));
        }
        Self::from_source(configuration.source, file, None)
    }

    fn from_editor(editor: &Path) -> Result<Option<Self>, String> {
        let Some(file) = manifest::local_cargo_config(editor)? else { return Ok(None); };
        let cargo = read_manifest(&file)?;
        let patches = cargo.get("patch").and_then(|patch| patch.get("crates-io"))
            .ok_or_else(|| format!("本地联调配置缺少 patch.crates-io：{}", file.display()))?;
        let local_path = |package: &str| -> Result<PathBuf, String> {
            let dependency = patches.get(package).ok_or_else(|| format!("本地联调配置缺少 {package}：{}", file.display()))?;
            let path = dependency.get("path").and_then(Value::as_str)
                .filter(|_| dependency.get("git").is_none())
                .ok_or_else(|| format!("本地联调的 {package} 必须使用 path：{}", file.display()))?;
            // Cargo include 中的相对 path 仍以编辑器根解析，不以 .cargo/ 为基准。
            editor.join(path).canonicalize().map_err(|error| format!("本地联调的 {package} 目录不可读：{error}"))
        };
        let root = local_path("feathrise_runtime")?;
        let first_patch = local_path(PATCHES[0].0)?;
        let patch_root = first_patch.parent().ok_or("本地补丁缺少所在目录")?;
        let source = Self::from_source(SourceConfiguration::Path {
            path: super::toml_path(&root)?, patch_path: Some(super::toml_path(patch_root)?),
        }, &file, Some(patches))?;
        // 不允许工程只覆盖部分补丁，或新建时悄悄换成编辑器未采用的同名仓库。
        for &(package, directory) in source.patch_entries() {
            if local_path(package)? != patch_root.join(directory).canonicalize().map_err(|error| error.to_string())? {
                return Err(format!("本地联调的 {package} 不属于同一补丁仓：{}", file.display()));
            }
        }
        Ok(Some(source))
    }

    fn from_source(source: SourceConfiguration, file: &Path, editor_patches: Option<&Value>) -> Result<Self, String> {
        match source {
            SourceConfiguration::Path { path, patch_path } => {
                let configuration_root = file.parent().ok_or("SDK 配置缺少所在目录")?;
                validate_text(&path, "SDK 本地路径", 4096)?;
                let root = configuration_root.join(path).canonicalize().map_err(|error| {
                    format!("SDK 本地目录不存在；请配置 {}：{error}", file.display())
                })?;
                let manifest = validate_package(&root, "feathrise_runtime")?;
                let dependencies = manifest.get("dependencies");
                let workspace_dependencies = manifest.get("workspace").and_then(|workspace| workspace.get("dependencies"));
                let bevy_requirement = dependencies.and_then(|deps| deps.get("bevy"))
                    .and_then(|dependency| dependency.as_str().or_else(|| dependency.get("version").and_then(Value::as_str)))
                    .or_else(|| workspace_dependencies.and_then(|deps| deps.get("bevy"))
                        .and_then(|dependency| dependency.as_str()
                            .or_else(|| dependency.get("version").and_then(Value::as_str))));
                // 开发源码与旧地图包可使用相同版本号，按实际依赖和包身份确认场景合同。
                let content = dependencies.and_then(|deps| deps.get("feathrise_scene_content"));
                let content = match content {
                    Some(dependency) if dependency.get("workspace").and_then(Value::as_bool) == Some(true) =>
                        workspace_dependencies.and_then(|deps| deps.get("feathrise_scene_content")),
                    _ => content,
                };
                let terrain = workspace_dependencies.and_then(|deps| deps.get("feathrise_terrain"));
                for (package, dependency) in [("feathrise_scene_content", content), ("feathrise_terrain", terrain)] {
                    let relative = dependency.and_then(|dep| dep.get("path")).and_then(Value::as_str)
                        .ok_or_else(|| format!("场景 SDK 缺少 {package} 本地依赖"))?;
                    let package_root = root.join(relative).canonicalize()
                        .map_err(|error| format!("场景 SDK 包 {package} 的目录不可读（{error}）"))?;
                    if !package_root.starts_with(&root) {
                        return Err(format!("场景 SDK 包 {package} 必须位于配置的 SDK 目录内"));
                    }
                    validate_package(&package_root, package)?;
                }
                validate_bevy(bevy_requirement)?;
                let patches = match patch_path {
                    Some(path) => {
                        validate_text(&path, "补丁仓本地路径", 4096)?;
                        configuration_root.join(path)
                    }
                    None => root.with_file_name("feathrise_patches"),
                }.canonicalize().map_err(|error| format!("补丁仓本地目录不可读：{error}"))?;
                // 仅跟随编辑器实际启用的补丁。目录存在不代表启用，显式配方与发行模板沿用原八项。
                let mut packages = PATCHES.to_vec();
                for name in ["bevy_mesh", "bevy_pbr"] {
                    if editor_patches.is_some_and(|table| table.get(name).is_some()) {
                        packages.push((name, name));
                    }
                }
                for &(package, directory) in &packages {
                    let patch = patches.join(directory);
                    let actual = patch.canonicalize().map_err(|error| {
                        format!("SDK 补丁 {package} 目录不可读：{error}")
                    })?;
                    if !actual.starts_with(&patches) {
                        return Err(format!("SDK 补丁 {package} 必须位于配置的补丁仓目录内"));
                    }
                    validate_package(&actual, package)?;
                }
                Ok(Self::Path { root, patches, packages })
            }
            SourceConfiguration::Git { git, rev, tag, patch_git, patch_rev, patch_tag, bevy_version } => {
                validate_bevy(bevy_version.as_deref())?;
                let sdk = checked_git_source(git, rev, tag)?;
                let patches = match (patch_git, patch_rev, patch_tag) {
                    (Some(git), rev, tag) => checked_patch_source(git, rev, tag)?,
                    // 旧配方不指定独立补丁仓时，仍让 SDK 与补丁共用同一个固定引用。
                    (None, None, None) => sdk.clone(),
                    _ => return Err("独立补丁仓必须同时提供 patch_git 和 patch_rev 或 patch_tag".into()),
                };
                Ok(Self::Git { sdk, patches })
            }
            SourceConfiguration::Registry { version, git, rev, tag, bevy_version } => {
                validate_bevy(bevy_version.as_deref())?;
                validate_text(&version, "SDK crates.io 版本", 128)?;
                let version = scene_registry_sdk_version(&version)?;
                let patches = checked_patch_source(git, rev, tag)?;
                // registry 提供实际 SDK；补丁不随 crate 传递，仍显式绑定与此版本配套的公开 Git 修订。
                Ok(Self::Registry { version: version.to_string(), patches })
            }
        }
    }

    fn patch_entries(&self) -> &[(&'static str, &'static str)] {
        match self {
            Self::Path { packages, .. } => packages,
            _ => &PATCHES,
        }
    }

    pub(super) fn apply_template(&self, source: &str) -> Result<String, String> {
        let mut patches = Map::new();
        for &(package, directory) in self.patch_entries() {
            patches.insert(package.into(), Value::Table(self.dependency(Some(directory))?));
        }
        manifest::apply_template(source, self.dependency(None)?, patches)
    }

    fn dependency(&self, patch: Option<&str>) -> Result<Map<String, Value>, String> {
        Ok(match self {
            Self::Path { root, patches, .. } => {
                let path = patch.map_or_else(|| root.clone(), |name| patches.join(name));
                Map::from_iter([("path".into(), Value::String(super::toml_path(&path)?))])
            }
            Self::Git { sdk, patches } => if patch.is_some() { patches.dependency() }
                else { sdk.dependency() },
            Self::Registry { version, patches } => match patch {
                Some(_) => patches.dependency(),
                // 与原 Git 固定提交策略一致，新工程不能悄悄升级至另一份 SDK／补丁组合。
                None => Map::from_iter([("version".into(), Value::String(format!("={version}")))]),
            },
        })
    }

    pub(super) fn apply_network_policy(&self, command: &mut Command) {
        if matches!(self, Self::Path { .. }) {
            command.arg("--offline");
        }
    }

}

fn checked_git_source(git: String, rev: Option<String>, tag: Option<String>) -> Result<GitPin, String> {
    checked_git_url(&git)?;
    GitPin::from_parts(git, rev, tag).map_err(|error| format!("SDK {error}"))
}

fn checked_patch_source(git: String, rev: Option<String>, tag: Option<String>) -> Result<GitPin, String> {
    checked_git_url(&git)?;
    GitPin::from_parts(git, rev, tag)
        .map_err(|_| "补丁来源必须且只能指定 rev 或 tag（patch_rev 或 patch_tag）中的一个".into())
}

fn checked_git_url(git: &str) -> Result<(), String> {
    validate_text(git, "SDK Git 地址", 4096)?;
    if !["https://", "http://", "ssh://", "git://", "file://"]
        .iter().any(|prefix| git.starts_with(prefix))
    {
        return Err("SDK Git 地址需使用 https://、http://、ssh://、git:// 或显式 file:// URL".into());
    }
    if git.chars().any(char::is_whitespace) || git.contains(['#', '?']) {
        return Err("SDK Git 地址不能包含空白、查询或片段；引用由 rev 或 tag 字段指定".into());
    }
    Ok(())
}

fn validate_text(value: &str, label: &str, limit: usize) -> Result<(), String> {
    if value.trim().is_empty() || value.trim() != value || value.len() > limit || value.chars().any(char::is_control) {
        return Err(format!("{label} 必须非空、不含控制字符或首尾空白且不超过 {limit} 字节"));
    }
    Ok(())
}

fn validate_package(root: &Path, package: &str) -> Result<Value, String> {
    let manifest = read_manifest(&root.join("Cargo.toml"))?;
    if manifest.get("package").and_then(|value| value.get("name")).and_then(Value::as_str) != Some(package) {
        return Err(format!("SDK 包身份错误：{} 应声明 package.name={package}", root.display()));
    }
    Ok(manifest)
}

fn read_bounded(file: File, limit: usize, path: &Path) -> Result<String, String> {
    let mut text = String::new();
    file.take((limit + 1) as u64).read_to_string(&mut text)
        .map_err(|error| format!("文件不可读（{}）：{error}", path.display()))?;
    if text.len() > limit {
        return Err(format!("文件超过 {} KiB 读取预算：{}", limit / 1024, path.display()));
    }
    Ok(text)
}

pub(crate) fn read_manifest(path: &Path) -> Result<Value, String> {
    let file = File::open(path).map_err(|error| format!("Cargo 清单不可读（{}）：{error}", path.display()))?;
    toml::from_str(&read_bounded(file, MANIFEST_LIMIT, path)?)
        .map_err(|error| format!("Cargo 清单无效（{}）：{error}", path.display()))
}

/// 工程预览按当前工程清单中的依赖决定取源策略，避免套用新建工程的配置。
/// 未知/继承的工作区或自定义依赖交给 Cargo；已知纯本地 SDK 保持原离线行为。
pub(crate) fn apply_project_network_policy(value: &Value, command: &mut Command) {
    let known_local = value.get("dependencies").and_then(Value::as_table).is_some_and(|table| {
        table.iter().any(|(alias, dependency)| {
            let package = dependency.get("package").and_then(Value::as_str).unwrap_or(alias);
            matches!(package, "feathrise_runtime" | "bevy_feathrise" | "feathrise_project_runtime" | "bevy_feathrise_project" | "new_editor_game_runtime")
                && dependency.get("path").and_then(Value::as_str).is_some()
        })
    });
    if known_local && !needs_cargo_source_resolution(value) {
        command.arg("--offline");
    }
}

fn needs_cargo_source_resolution(value: &Value) -> bool {
    match value {
        Value::Table(table) => table.get("git").and_then(Value::as_str).is_some()
            || table.get("workspace").and_then(Value::as_bool) == Some(true)
            || table.values().any(needs_cargo_source_resolution),
        Value::Array(values) => values.iter().any(needs_cargo_source_resolution),
        _ => false,
    }
}

#[cfg(test)]
#[path = "project_template_sdk_tests.rs"]
mod tests;
