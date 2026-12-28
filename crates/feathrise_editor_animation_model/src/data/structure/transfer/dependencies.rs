//! 一次文档检查生成按原始编号排列的反向引用。选择只决定带入范围，不屏蔽选区外的真实使用者。

use super::*;
use references::TABLES;
use selection::Selection;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GlbResourceId {
    pub kind: &'static str,
    pub index: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct GlbResourceUse {
    pub owner: GlbResourceId,
    pub field: String,
}

#[derive(Debug)]
pub struct GlbDependency {
    pub id: GlbResourceId,
    pub name: String,
    pub selected: bool,
    pub included: bool,
    pub users: Vec<GlbResourceUse>,
}

#[derive(Debug)]
pub struct GlbDependencyIssue {
    pub owner: GlbResourceId,
    /// 越界引用保留原目标。追加资源时可检查旧引用是否会意外生效，无需解析诊断文案。
    pub missing: Option<GlbResourceId>,
    pub reason: String,
}

#[derive(Debug, Default)]
pub struct GlbDependencies {
    pub resources: Vec<GlbDependency>,
    pub issues: Vec<GlbDependencyIssue>,
}

impl GlbDependencies {
    pub fn get(&self, kind: &str, index: usize) -> Option<&GlbDependency> {
        let position = self.resources.binary_search_by(|row| (row.id.kind, row.id.index).cmp(&(kind, index))).ok()?;
        self.resources.get(position)
    }
}

impl AnimationDocument {
    pub fn selection_dependencies(&self, selection: &[ContentItem], cancel: &AtomicBool)
        -> Result<GlbDependencies, String> {
        self.selection_dependencies_in(selection, None, cancel)
    }

    pub fn selection_dependencies_in(&self, selection: &[ContentItem], root: Option<&Path>, cancel: &AtomicBool)
        -> Result<GlbDependencies, String> {
        active(cancel)?;
        // 缺失外链图片时读取器会保留只读文档，检查应能报告具体 URI。
        let snapshot = if self.read_only { self.source.structure.clone() } else { self.structure_snapshot_checked(Some(cancel))? };
        let plan = Selection::read(self, &snapshot, selection, cancel)?;
        snapshot.dependencies(Some(&plan), root, cancel)
    }
}

impl GlbStructure {
    pub fn resource_dependencies(&self, cancel: &AtomicBool) -> Result<GlbDependencies, String> {
        self.resource_dependencies_in(None, cancel)
    }

    pub fn resource_dependencies_in(&self, root: Option<&Path>, cancel: &AtomicBool) -> Result<GlbDependencies, String> {
        let mut report = self.dependencies(None, root, cancel)?;
        // 这些字段在资源表之外。读取器已验证首块是 JSON，定位到真实块号，不虚构场景或目录行。
        if !self.chunks.is_empty() && self.json.get("scene").is_some() {
            let issue = match index_field(&self.json, "scene") {
                Ok(i) if report.get("scenes", i).is_none() =>
                    Some((Some(GlbResourceId { kind: "scenes", index: i }), format!("→ scenes[{i}] 不存在"))),
                Err(error) => Some((None, error)),
                _ => None,
            };
            if let Some((missing, reason)) = issue {
                report.issues.push(GlbDependencyIssue {
                    owner: GlbResourceId { kind: "chunks", index: 0 }, missing, reason: format!("chunks[0] /scene {reason}"),
                });
            }
        }
        // 根扩展可能不在声明表中。与清理预览共用这次检查，不能把未知的私有引用当成无使用者。
        if let Some(extensions) = self.json.get("extensions") {
            let mut problem = |field: String| report.issues.push(GlbDependencyIssue {
                owner: GlbResourceId { kind: "chunks", index: 0 }, missing: None,
                reason: format!("chunks[0] 无法核对 /extensions{field} 的资源引用"),
            });
            if let Some(fields) = extensions.as_object() {
                for (key, value) in fields {
                    active(cancel)?;
                    let Some(variants) = value["variants"].as_array().filter(|_| key == "KHR_materials_variants"
                        && value.as_object().is_some_and(|v| v.len() == 1)) else {
                        problem(format!("/{key}"));
                        continue;
                    };
                    for (index, variant) in variants.iter().enumerate() {
                        active(cancel)?;
                        if !variant["name"].is_string() || variant.as_object().is_none_or(|v| v.len() != 1) {
                            problem(format!("/{key}/variants/{index}"));
                        }
                    }
                }
            } else { problem(String::new()); }
        }
        for (index, name) in list(&self.json, "extensionsRequired")?.iter().enumerate() {
            active(cancel)?;
            if name.as_str().is_some_and(super::super::extensions::known_extension) { continue; }
            report.issues.push(GlbDependencyIssue {
                owner: GlbResourceId { kind: "extensionsRequired", index }, missing: None,
                reason: format!("extensionsRequired[{index}] 无法检查必需扩展 {}", name.as_str().unwrap_or("（名称无效）")),
            });
        }
        for (index, chunk) in self.private_chunks() {
            active(cancel)?;
            report.issues.push(GlbDependencyIssue {
                owner: GlbResourceId { kind: "chunks", index }, missing: None,
                reason: format!("chunks[{index}] 无法检查私有数据块 0x{:08X} 的引用", chunk.kind),
            });
        }
        active(cancel)?;
        Ok(report)
    }

    fn dependencies(&self, selection: Option<&Selection>, root: Option<&Path>, cancel: &AtomicBool)
        -> Result<GlbDependencies, String> {
        active(cancel)?;
        let mut result = GlbDependencies::default();
        if let Err(reason) = references::asset(&self.json) {
            result.issues.push(GlbDependencyIssue { owner: GlbResourceId { kind: "asset", index: 0 }, missing: None, reason });
        }
        let mut starts = HashMap::new();
        for kind in TABLES {
            starts.insert(kind, result.resources.len());
            for (index, value) in list(&self.json, kind)?.iter().enumerate() {
                active(cancel)?;
                let id = GlbResourceId { kind, index };
                let selected = selection.is_some_and(|s| s.selected.contains(&id));
                let included = selected || selection.is_some_and(|s| match kind {
                    "nodes" => s.nodes.contains(&index),
                    "skins" => s.skins.contains(&index),
                    _ => false,
                });
                let name = value["name"].as_str().unwrap_or_default().to_owned();
                result.resources.push(GlbDependency { id, name, selected, included, users: Vec::new() });
            }
        }
        // 节点层级与骨架已由选区规则确定；其余表按引用方向各过一遍，无需按每个选中对象重走共享网格。
        for kind in ["scenes", "nodes", "skins", "animations", "meshes", "materials", "textures", "images",
            "samplers", "cameras", "accessors", "bufferViews", "buffers"] {
            for (index, value) in list(&self.json, kind)?.iter().enumerate() {
                active(cancel)?;
                let owner = GlbResourceId { kind, index };
                let row = &result.resources[starts[kind] + index];
                let relevant = selection.is_none() || row.included;
                let carry = row.included && (kind != "nodes" || selection.is_some_and(|s| s.full_nodes.contains(&index)));
                let describe = || format!("{kind}[{index}] {}", value["name"].as_str().unwrap_or_default());
                let mut issue = |missing, message: String| result.issues.push(GlbDependencyIssue {
                    owner, missing, reason: format!("{} {message}", describe()),
                });
                let refs = References::read(kind, value, Some(&self.json), cancel)?;
                // 未选网格也可能使用所选材质。未知字段不能证明“没有使用者”，仍保留所有可识别的边。
                for error in refs.issues {
                    issue(None, format!("引用检查不完整，{error}"));
                }
                for (slot, (field, id)) in refs.fields.into_iter().enumerate() {
                    let target = starts[id.kind].checked_add(id.index).and_then(|i| result.resources.get_mut(i))
                        .filter(|target| target.id == id);
                    let Some(target) = target else {
                        if relevant { issue(Some(id), format!("{field} → {}[{}] 不存在", id.kind, id.index)); }
                        continue;
                    };
                    if carry && !refs.source_only.contains(&slot) && !matches!(id.kind, "nodes" | "skins") {
                        target.included = true;
                    }
                    target.users.push(GlbResourceUse { owner, field });
                }
                if !relevant { continue; }
                if matches!(kind, "images" | "buffers") && let Some(uri) = value["uri"].as_str().filter(|s| !s.starts_with("data:"))
                    && let Err(error) = self.checked_external(uri, root) {
                    issue(None, format!("/uri {uri} {error}"));
                }
                if kind == "accessors" && let Err(error) = self.validate_transfer_accessor(index, cancel) {
                    issue(None, error);
                }
                if kind == "bufferViews" && let Ok(buffer) = index_field(value, "buffer")
                    && object_at(&self.json, "buffers", buffer).is_ok()
                    && let Err(error) = self.view_bytes(value) {
                    issue(None, error);
                }
            }
        }
        active(cancel)?;
        Ok(result)
    }
}
