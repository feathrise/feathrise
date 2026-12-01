//! 工程启动与导出共用工程声明的 Cargo 默认组和显式特性校验。

use super::ProjectBuildFeatures;
use std::{collections::BTreeSet, process::Command};

fn declared(manifest: &toml::Value) -> impl Iterator<Item = &str> {
    manifest.get("features").and_then(toml::Value::as_table).into_iter().flatten()
        .filter_map(|(name, value)| value.is_array().then_some(name.as_str()))
}

pub(crate) struct ProjectFeature {
    pub(crate) name: String,
    pub(crate) in_default: bool,
}

pub(crate) fn catalog(path: &std::path::Path) -> Result<Vec<ProjectFeature>, String> {
    let manifest = crate::project_template::read_cargo_manifest(path)?;
    let defaults = feature_closure(&manifest, vec!["default"]);
    let mut options: Vec<_> = declared(&manifest).map(|name| ProjectFeature {
        name: name.to_owned(),
        in_default: name != "default" && defaults.contains(name),
    }).collect();
    options.sort_unstable_by(|a, b| (a.name != "default", &a.name).cmp(&(b.name != "default", &b.name)));
    Ok(options)
}

pub(super) fn validate(manifest: &toml::Value, selected: &ProjectBuildFeatures) -> Result<(), String> {
    for name in selected.names() {
        if !manifest.get("features").and_then(|table| table.get(name)).is_some_and(toml::Value::is_array) {
            return Err(format!("工程 Cargo.toml 未声明特性“{name}”，请在「特性」菜单中重新选择"));
        }
    }
    Ok(())
}

/// 工程别名也可能间接打开厂商桥；保留这些组合原有的 Cargo 完整构建路径。
pub(super) fn requires_native(manifest: &toml::Value, selected: &ProjectBuildFeatures) -> bool {
    let mut pending: Vec<_> = selected.names().iter().map(String::as_str).collect();
    if selected.default_enabled() { pending.push("default"); }
    feature_closure(manifest, pending).iter().any(|name| {
        matches!(name.rsplit('/').next(), Some("rtx_rendering" | "dlss_frame_generation" | "fsr3_frame_generation"))
    })
}

/// 只沿工程清单声明的同名项继续展开，依赖特性引用和循环引用均在此止步。
fn feature_closure<'a>(manifest: &'a toml::Value, mut pending: Vec<&'a str>) -> BTreeSet<&'a str> {
    let mut seen = BTreeSet::new();
    let table = manifest.get("features").and_then(toml::Value::as_table);
    while let Some(name) = pending.pop() {
        if seen.insert(name)
            && let Some(values) = table.and_then(|table| table.get(name)).and_then(toml::Value::as_array)
        {
            pending.extend(values.iter().filter_map(toml::Value::as_str));
        }
    }
    seen
}

pub(super) fn apply(command: &mut Command, selected: &ProjectBuildFeatures) {
    // 勾选 default 时由 Cargo 展开工程默认组，命令与普通 cargo run 保持一致。
    if !selected.default_enabled() { command.arg("--no-default-features"); }
    if !selected.names().is_empty() {
        command.args(["--features", &selected.names().join(",")]);
    }
}

/// 静态交付只移除独立开发链接开关；混合别名不能通过删除整组来悄悄丢失玩法特性。
pub(super) fn for_export(manifest: &toml::Value, selected: &ProjectBuildFeatures) -> Result<ProjectBuildFeatures, String> {
    validate(manifest, selected)?;
    let table = manifest.get("features").and_then(toml::Value::as_table);
    let dynamic = |name: &str| name.contains('/') && name.rsplit('/').next() == Some("dynamic_linking");
    let has_dynamic = |name| feature_closure(manifest, vec![name]).into_iter().any(dynamic);
    let expand_default = selected.default_enabled() && has_dynamic("default");
    let mut requested: Vec<_> = selected.names().iter().map(String::as_str).collect();
    if expand_default {
        requested.extend(table.and_then(|table| table.get("default")).and_then(toml::Value::as_array)
            .into_iter().flatten().filter_map(toml::Value::as_str));
    }
    let mut names = Vec::new();
    let mut removed_optional = BTreeSet::new();
    let mut direct_dependencies = BTreeSet::new();
    for name in requested {
        let closure = feature_closure(manifest, vec![name]);
        if closure.iter().copied().any(dynamic) {
            if closure.iter().any(|name| table.and_then(|table| table.get(*name)).and_then(toml::Value::as_array)
                .is_none_or(Vec::is_empty) && !dynamic(name)) {
                return Err(format!("静态导出不能关闭混合特性“{name}”中的其他功能。请把 dynamic_linking 拆成独立工程特性"));
            }
            // 强依赖特性边同时启用可选依赖；移除链接开关不能连带移除整个渲染/玩法依赖。
            for dependency in closure.iter().filter_map(|feature| feature.strip_suffix("/dynamic_linking"))
                .filter(|dependency| !dependency.ends_with('?')) {
                let mut tables = manifest.get("dependencies").and_then(toml::Value::as_table).into_iter()
                    .chain(manifest.get("target").and_then(toml::Value::as_table).into_iter().flat_map(|targets| targets.values())
                        .filter_map(|target| target.get("dependencies").and_then(toml::Value::as_table)));
                if tables.any(|table| table.get(dependency).and_then(|value| value.get("optional"))
                    .and_then(toml::Value::as_bool) == Some(true)) {
                    removed_optional.insert(dependency);
                }
            }
            continue;
        }
        if let Some(dependency) = name.strip_prefix("dep:") {
            direct_dependencies.insert(dependency);
            continue;
        }
        names.push(name.to_owned());
    }
    let keep_default = selected.default_enabled() && !expand_default;
    let mut enabled: Vec<_> = names.iter().map(String::as_str).collect();
    if keep_default { enabled.push("default"); }
    let enabled = feature_closure(manifest, enabled);
    let dependency_active = |name: &str| enabled.iter().any(|feature| {
        feature.strip_prefix("dep:") == Some(name)
            || feature.strip_prefix(name).is_some_and(|rest| rest.starts_with('/'))
            || *feature == name && table.is_none_or(|table| !table.contains_key(name))
    });
    // dep: 不能照搬到 Cargo --features；由剩余命名特性保留的重复启用项无需拒绝。
    for dependency in direct_dependencies {
        if !dependency_active(dependency) {
            return Err(format!("静态导出展开默认组时遇到“dep:{dependency}”，Cargo 不能在命令行单独启用该项。请将它放入独立命名特性再加入 default"));
        }
    }
    let mut restore = Vec::new();
    for dependency in removed_optional {
        if dependency_active(dependency) { continue; }
        let hidden = table.into_iter().flat_map(|table| table.values()).filter_map(toml::Value::as_array).flatten()
            .any(|feature| feature.as_str().and_then(|feature| feature.strip_prefix("dep:")) == Some(dependency));
        if hidden || table.is_some_and(|table| table.contains_key(dependency)) {
            return Err(format!("静态导出需要保留可选依赖“{dependency}”，但 Cargo 的同名隐式特性已由 dep: 或自定义特性替代，不能单独恢复。请同时选择已启用该依赖的静态功能特性；工程文件未修改"));
        }
        restore.push(dependency);
    }
    // 已生成的旧模板把开发链接写死在普通依赖中；Cargo 特性是加法，不能靠命令行撤销。
    for (name, dependency) in manifest.get("dependencies").and_then(toml::Value::as_table).into_iter().flatten() {
        let active = dependency.get("optional").and_then(toml::Value::as_bool) != Some(true)
            || dependency_active(name) || restore.contains(&name.as_str());
        if active && dependency.get("features").and_then(toml::Value::as_array)
            .is_some_and(|features| features.iter().any(|feature| feature.as_str() == Some("dynamic_linking"))) {
            return Err(format!("静态导出要求关闭依赖“{name}”中写死的 dynamic_linking。请将它移到独立工程特性 dynamic_linking = [\"{name}/dynamic_linking\"]，开发时仍可在 default 中启用；工程文件未修改"));
        }
    }
    names.extend(restore.into_iter().map(str::to_owned));
    Ok(ProjectBuildFeatures::new(keep_default, names))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_export_removes_only_development_linking_and_preserves_other_defaults() {
        let manifest = toml::from_str("[features]\ndefault=['raytracing','development']\ndevelopment=['dynamic_linking']\ndynamic_linking=['bevy/dynamic_linking']\nraytracing=[]\ncustom=[]").unwrap();
        let selected = ProjectBuildFeatures::new(true, vec!["custom".into(), "dynamic_linking".into()]);
        let exported = for_export(&manifest, &selected).unwrap();
        assert!(!exported.default_enabled());
        assert_eq!(exported.names(), ["custom", "raytracing"]);
        assert!(selected.default_enabled(), "导出不能改写作者开发选择");
        let ordinary = toml::from_str("[features]\ndefault=['dep:optional']").unwrap();
        assert_eq!(for_export(&ordinary, &ProjectBuildFeatures::default()).unwrap(), ProjectBuildFeatures::default());
    }

    #[test]
    fn static_export_preserves_optional_dependencies_from_strong_edges_only() {
        for section in ["dependencies", "target.'cfg(windows)'.dependencies"] {
            for (edge, expected) in [("renderer/dynamic_linking", vec!["gameplay", "renderer"]), ("renderer?/dynamic_linking", vec!["gameplay"])] {
                let manifest = toml::from_str(&format!("[{section}]\nrenderer={{version='1',optional=true}}\n[features]\ndefault=['dynamic_linking','gameplay']\ndynamic_linking=['{edge}']\ngameplay=[]")).unwrap();
                for selected in [ProjectBuildFeatures::default(), ProjectBuildFeatures::new(false, vec!["dynamic_linking".into(), "gameplay".into()])] {
                    let exported = for_export(&manifest, &selected).unwrap();
                    assert!(!exported.default_enabled());
                    assert_eq!(exported.names(), expected, "{section}: {edge}");
                }
            }
        }
    }

    #[test]
    fn static_export_reuses_remaining_dependency_activation_and_rejects_unsafe_restore() {
        for activation in ["dep:renderer", "renderer/scene"] {
            let manifest = toml::from_str(&format!("[dependencies]\nrenderer={{version='1',optional=true}}\n[features]\ndefault=['dynamic_linking','gameplay']\ndynamic_linking=['renderer/dynamic_linking']\ngameplay=['{activation}']")).unwrap();
            let exported = for_export(&manifest, &ProjectBuildFeatures::default()).unwrap();
            assert_eq!(exported.names(), ["gameplay"], "已有功能保持依赖启用时不恢复隐式特性");
        }
        let redundant = toml::from_str("[dependencies]\ndialogue={version='1',optional=true}\n[features]\ndefault=['dynamic_linking','dep:dialogue','story']\ndynamic_linking=['bevy/dynamic_linking']\nstory=['dep:dialogue']").unwrap();
        assert_eq!(for_export(&redundant, &ProjectBuildFeatures::default()).unwrap().names(), ["story"]);
        let isolated = toml::from_str("[dependencies]\ndialogue={version='1',optional=true}\n[features]\ndefault=['dynamic_linking','dep:dialogue']\ndynamic_linking=['bevy/dynamic_linking']").unwrap();
        assert!(for_export(&isolated, &ProjectBuildFeatures::default()).unwrap_err().contains("Cargo 不能在命令行单独启用"));
        for extra in ["hidden=['dep:renderer']", "renderer=[]", "renderer=['dep:renderer','unrelated']\nunrelated=[]"] {
            let manifest = toml::from_str(&format!("[dependencies]\nrenderer={{version='1',optional=true}}\n[features]\ndefault=['dynamic_linking','gameplay']\ndynamic_linking=['renderer/dynamic_linking']\ngameplay=['renderer?/scene']\n{extra}")).unwrap();
            let error = for_export(&manifest, &ProjectBuildFeatures::default()).unwrap_err();
            assert!(error.contains("需要保留可选依赖“renderer”"), "{extra}: {error}");
        }
        let inactive = toml::from_str("[dependencies]\nrenderer={version='1',optional=true,features=['dynamic_linking']}\n[features]\ndefault=['renderer']\nrenderer=[]\nactivate=['dep:renderer']").unwrap();
        assert!(for_export(&inactive, &ProjectBuildFeatures::default()).is_ok(), "同名自定义空特性不代表可选依赖已激活");
        assert!(for_export(&inactive, &ProjectBuildFeatures::new(false, vec!["activate".into()])).is_err());
    }

    #[test]
    fn static_export_rejects_mixed_alias_and_hard_dependency_without_disabling_gameplay() {
        let mixed = toml::from_str("[features]\ndefault=['mixed']\nmixed=['bevy/dynamic_linking','bevy/free_camera']").unwrap();
        assert!(for_export(&mixed, &ProjectBuildFeatures::default()).unwrap_err().contains("混合特性"));
        let gameplay = toml::from_str("[features]\ndefault=['mixed']\nmixed=['bevy/dynamic_linking','gameplay']\ngameplay=[]").unwrap();
        assert!(for_export(&gameplay, &ProjectBuildFeatures::default()).unwrap_err().contains("混合特性"));
        let hard = toml::from_str("[dependencies]\nbevy={version='1',features=['dynamic_linking']}").unwrap();
        assert!(for_export(&hard, &ProjectBuildFeatures::default()).unwrap_err().contains("写死"));
        let optional = toml::from_str("[dependencies]\nbevy={version='1',optional=true,features=['dynamic_linking']}\n[features]\ndefault=[]\nuse_bevy=['dep:bevy']").unwrap();
        assert!(for_export(&optional, &ProjectBuildFeatures::default()).is_ok());
        assert!(for_export(&optional, &ProjectBuildFeatures::new(false, vec!["use_bevy".into()])).is_err());
    }

    #[test]
    fn static_export_template_keeps_development_defaults_and_exports_without_bevy_dylib() {
        let manifest = toml::from_str(include_str!("../templates/empty/Cargo.toml")).unwrap();
        assert!(feature_closure(&manifest, vec!["default"]).contains("bevy/dynamic_linking"));
        let exported = for_export(&manifest, &ProjectBuildFeatures::default()).unwrap();
        assert_eq!(exported.names(), ["raytracing"]);
        assert!(!exported.default_enabled());
    }

    #[test]
    fn project_features_follow_the_cargo_default_switch() {
        let manifest = toml::from_str("[features]\ndefault = ['raytracing']\nraytracing = []\ncustom = []").unwrap();
        for (selected, expected) in [
            (ProjectBuildFeatures::default(), &[][..]),
            (ProjectBuildFeatures::new(false, vec![]), &["--no-default-features"][..]),
            (ProjectBuildFeatures::new(true, vec!["custom".into()]), &["--features", "custom"][..]),
            (ProjectBuildFeatures::new(false, vec!["custom".into()]), &["--no-default-features", "--features", "custom"][..]),
            (ProjectBuildFeatures::new(false, vec!["raytracing".into()]), &["--no-default-features", "--features", "raytracing"][..]),
        ] {
            validate(&manifest, &selected).unwrap();
            let mut command = Command::new("cargo");
            apply(&mut command, &selected);
            assert_eq!(command.get_args().collect::<Vec<_>>(), expected);
        }
        validate(&toml::Value::Table(Default::default()), &ProjectBuildFeatures::default()).unwrap();
    }

    #[test]
    fn project_features_follow_default_aliases_for_native_builds_and_reject_removed_entries() {
        let manifest = toml::from_str("[features]\ndefault = ['alias']\nalias = ['vendor']\nvendor = ['feathrise_runtime/fsr3_frame_generation']").unwrap();
        assert!(declared(&manifest).any(|name| name == "default"));
        assert!(requires_native(&manifest, &ProjectBuildFeatures::default()));
        assert!(!requires_native(&manifest, &ProjectBuildFeatures::new(false, vec![])));
        assert!(requires_native(&manifest, &ProjectBuildFeatures::new(false, vec!["alias".into()])));
        assert!(validate(&manifest, &ProjectBuildFeatures::new(true, vec!["missing".into()])).is_err());
    }

    #[test]
    fn complete_game_capability_contract_is_declared_by_the_project_template() {
        // 模板的可选能力由工程自身声明，不再从宿主编译选项拼出导出特性。
        let manifest = include_str!("../templates/empty/Cargo.toml");
        let mut command = Command::new("cargo");
        let all = ProjectBuildFeatures::new(false, ["raytracing", "rtx_rendering", "dlss_frame_generation", "fsr3_upscaling", "fsr3_frame_generation", "physics_debug", "initial_items"].into_iter().map(str::to_owned).collect());
        apply(&mut command, &all);
        let args = command
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(args.len(), 3);
        assert_eq!(&args[..2], ["--no-default-features", "--features"]);
        for feature in args[2].split(',') {
            assert!(
                manifest
                    .lines()
                    .any(|line| line.starts_with(&format!("{feature} = ["))),
                "工程模板未声明{feature}"
            );
        }
        for alias in ["dlss", "fsr"] {
            assert!(
                manifest
                    .lines()
                    .any(|line| line.starts_with(&format!("{alias} = [")))
            );
        }
    }
}
