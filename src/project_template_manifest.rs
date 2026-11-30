//! 空工程 Cargo 清单和 Git 引用规则，由编辑器与打包工具共用。

use serde::Deserialize;
use toml::{Value, map::Map};

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum GitPin {
    Rev { git: String, rev: String },
    Tag { git: String, tag: String },
}

impl GitPin {
    pub(crate) fn from_parts(git: String, rev: Option<String>, tag: Option<String>) -> Result<Self, String> {
        let mut pin = match (rev, tag) {
            (Some(rev), None) => Self::Rev { git, rev },
            (None, Some(tag)) => Self::Tag { git, tag },
            _ => return Err("Git 来源必须且只能指定 rev 或 tag 中的一个".into()),
        };
        pin.validate()?;
        Ok(pin)
    }

    pub(crate) fn validate(&mut self) -> Result<(), String> {
        match self {
            Self::Rev { rev, .. } => validate_git_revision(rev),
            Self::Tag { tag, .. } => {
                if tag.is_empty() || tag.chars().any(|c| c.is_control() || c.is_whitespace()) {
                    return Err("Git tag 必须非空且不包含空白或控制字符".into());
                }
                Ok(())
            }
        }
    }

    pub(crate) fn git(&self) -> &str { self.parts().0 }

    fn parts(&self) -> (&str, &str, &str) {
        match self {
            Self::Rev { git, rev } => (git, "rev", rev),
            Self::Tag { git, tag } => (git, "tag", tag),
        }
    }

    pub(crate) fn dependency(&self) -> Map<String, Value> {
        let (git, key, reference) = self.parts();
        git_dependency(git, key, reference)
    }

    pub(crate) fn matches_source(&self, source: &str) -> bool {
        let (git, key, reference) = self.parts();
        // 标签保留在清单里，实际提交由 Cargo.lock 固定；两者都必须出现在解析身份中。
        source.strip_prefix(&git_source_prefix(git, key, reference)).is_some_and(|commit|
            commit.len() == 40 && commit.bytes().all(|byte| byte.is_ascii_hexdigit())
                && (key == "tag" || commit == reference))
    }
}

pub(crate) fn validate_git_revision(rev: &mut String) -> Result<(), String> {
    if rev.len() != 40 || !rev.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("Git rev 必须为完整 40 位十六进制提交 ID，不接受分支、标签或短 rev".into());
    }
    rev.make_ascii_lowercase();
    Ok(())
}

pub(crate) fn git_dependency(git: &str, key: &str, reference: &str) -> Map<String, Value> {
    Map::from_iter([("git".into(), Value::String(git.into())), (key.into(), Value::String(reference.into()))])
}

fn git_source_prefix(git: &str, key: &str, reference: &str) -> String {
    // Cargo 来源直接保留标签文本，包括语义版本中的 +build 等后缀。
    format!("git+{git}?{key}={reference}#")
}

pub(crate) fn git_source(git: &str, rev: &str) -> String { format!("{}{rev}", git_source_prefix(git, "rev", rev)) }

pub(crate) const BEVY_PIN: &str = "=0.20.1";
pub(crate) const PATCHES: [(&str, &str); 8] = [
    ("avian3d", "avian3d"),
    ("bevy_anti_alias", "bevy_anti_alias"),
    ("bevy_render", "bevy_render"),
    ("bevy_core_pipeline", "bevy_core_pipeline"),
    ("bevy_extract", "bevy_extract"),
    ("wgpu-hal", "wgpu-hal"),
    ("dlss_wgpu", "dlss_wgpu"),
    ("wgpu-ffx", "wgpu-ffx"),
];

pub(crate) fn scene_registry_sdk_version(value: &str) -> Result<semver::Version, String> {
    let version = semver::Version::parse(value)
        .map_err(|error| format!("registry SDK 须指定完整版本（{error}）"))?;
    if (version.major, version.minor) != (0, 3) {
        return Err(format!("场景工程的 registry 来源需要 SDK 0.3.x，实际配置为 {version}"));
    }
    Ok(version)
}

pub(crate) fn apply_template(
    source: &str,
    runtime: Map<String, Value>,
    patches: Map<String, Value>,
) -> Result<String, String> {
    let mut manifest: Value = toml::from_str(source)
        .map_err(|error| format!("空工程 Cargo 模板无效：{error}"))?;
    let dependencies = manifest.get_mut("dependencies").and_then(Value::as_table_mut)
        .ok_or("空工程模板缺少依赖表")?;
    let dependency = dependencies.get_mut("feathrise_runtime")
        .and_then(Value::as_table_mut)
        .ok_or("空工程模板缺少显式 feathrise_runtime 依赖表")?;
    // 只替换来源，模板声明的 features 和 default-features 继续决定工程能力。
    for key in ["path", "git", "rev", "branch", "tag", "registry", "version", "workspace"] {
        dependency.remove(key);
    }
    dependency.extend(runtime);
    if let Some(dependency) = dependencies.get_mut("bevy") {
        // 自由相机组件须与所选 SDK 的 App 来自同一套 Bevy。
        let table = dependency.as_table_mut().ok_or("空工程模板的 Bevy 依赖必须声明能力表")?;
        table.insert("version".into(), Value::String(BEVY_PIN.into()));
    }
    let root = manifest.as_table_mut().ok_or("空工程 Cargo 模板必须是表")?;
    root.entry("workspace").or_insert_with(|| Value::Table(Map::from_iter([
        ("resolver".into(), Value::String("3".into())),
    ])));
    let patch = root.entry("patch").or_insert_with(|| Value::Table(Map::new()))
        .as_table_mut().ok_or("空工程模板的 patch 必须是表")?;
    let crates_io = patch.entry("crates-io").or_insert_with(|| Value::Table(Map::new()))
        .as_table_mut().ok_or("空工程模板的 patch.crates-io 必须是表")?;
    crates_io.extend(patches);
    toml::to_string_pretty(&manifest).map_err(|error| error.to_string())
}
