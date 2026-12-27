//! GLB 内容改名只改变明确选中的显示名。预检和确认共用整组终态，按原始身份保留所有引用。

use super::{AnimationDocument, GlbStructure, joint_set, list, object_at};
use crate::data::{BONE_LOCKED, Clip, ContentItem, ContentKind};
use feathrise_scene_content::sockets;
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    sync::{Arc, atomic::{AtomicBool, Ordering}},
};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentRename {
    pub item: ContentItem,
    pub old_name: String,
    pub new_name: String,
    pub conflict: Option<String>,
}

fn active(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) { Err("批量重命名已取消".into()) } else { Ok(()) }
}

/// 骨骼与普通节点共用 nodes 名称空间。动作等资源沿用原片段改名的精确匹配。
fn name_key(kind: ContentKind, name: &str) -> Cow<'_, str> {
    if kind == ContentKind::Node {
        Cow::Owned(name.trim().to_lowercase())
    } else {
        Cow::Borrowed(name)
    }
}

impl GlbStructure {
    /// 仅索引将要占用的新名。按类别各扫一次，未选中或保持原名的条目仍占用名称。
    /// 不按行依次试改，因而 A 与 B 直接交换、挂点换位和三项循环都没有中间冲突。
    pub(super) fn name_conflicts(
        &self, rows: &[ContentRename], clips: &[Clip], cancel: &AtomicBool,
    ) -> Result<Vec<Option<String>>, String> {
        let mut errors = vec![None; rows.len()];
        let mut changed = BTreeMap::new();
        let mut targets = BTreeMap::<_, HashMap<_, usize>>::new();
        for (i, row) in rows.iter().enumerate() {
            active(cancel)?;
            let kind = row.item.kind;
            let name = row.new_name.as_str();
            if changed.insert(row.item, name != row.old_name).is_some() {
                return Err("批量重命名中存在重复的内容身份".into());
            }
            if name.is_empty() || name != name.trim() || name.chars().any(char::is_control) {
                errors[i] = Some("名称不能为空或包含控制字符".into());
            } else if kind == ContentKind::Node && name.starts_with(sockets::PREFIX) && !sockets::valid(name) {
                errors[i] = Some("请输入有效的 Socket_ 挂点名称".into());
            } else if name != row.old_name
                && let Some(previous) = targets.entry(kind).or_default().insert(name_key(kind, name), i)
            {
                errors[previous] = Some("所选内容的新名称重复".into());
                errors[i] = Some("所选内容的新名称重复".into());
            }
        }
        for (kind, names) in targets {
            let mut check = |id, name: &str| -> Result<(), String> {
                active(cancel)?;
                if changed.get(&ContentItem { kind, id }) != Some(&true)
                    && let Some(&i) = names.get::<str>(name_key(kind, name).as_ref())
                {
                    errors[i] = Some(if kind == ContentKind::Animation {
                        "已有同名动画，请使用不同的名称".into()
                    } else {
                        format!("与 {}[{}] 重名", kind.key(), id)
                    });
                }
                Ok(())
            };
            if kind == ContentKind::Animation {
                for clip in clips { check(clip.source_index, &clip.name)?; }
            } else {
                for (id, entry) in list(&self.json, kind.key())?.iter().enumerate() {
                    check(id, entry["name"].as_str().unwrap_or_default())?;
                }
            }
        }
        active(cancel)?;
        Ok(errors)
    }

    /// 只在已通过整组预检的私有草稿上写入。节点按原索引原位修改，不拷贝网格或展开依赖。
    pub(super) fn write_content_names(
        &mut self, rows: &[ContentRename], cancel: &AtomicBool,
    ) -> Result<(), String> {
        for row in rows {
            active(cancel)?;
            let ContentItem { kind, id } = row.item;
            if kind == ContentKind::Animation || row.old_name == row.new_name { continue; }
            self.write_display_name(kind.key(), id, &row.new_name)?;
        }
        Ok(())
    }
}

impl AnimationDocument {
    fn content_name(&self, item: ContentItem) -> Result<&str, String> {
        if item.kind == ContentKind::Animation {
            let position = self.clip_position(item.id).ok_or("动画片段已改变")?;
            if self.original_clip(item.id).is_some_and(|(_, source)| !source.is_object()) {
                return Err("动画片段格式无效，无法改名".into());
            }
            return Ok(&self.clips[position].name);
        }
        // 树上为无名项显示的序号仅供辨认，不能把占位文本当成文件原名。
        let entry = object_at(&self.source.json, item.kind.key(), item.id)?;
        entry.get("name").map_or(Ok(""), |name| name.as_str().ok_or_else(||
            format!("名称无效 · {}[{}]", item.kind.key(), item.id)))
    }

    fn check_rename_input(&self, len: usize, cancel: &AtomicBool) -> Result<(), String> {
        active(cancel)?;
        if self.read_only { return Err("文件不是可写 GLB 或外部资源未完整冻结，仅可查看".into()); }
        if len == 0 { return Err("请先选择要改名的内容".into()); }
        Ok(())
    }

    fn rename_conflicts(
        &self, rows: &[ContentRename], cancel: &AtomicBool,
    ) -> Result<Vec<Option<String>>, String> {
        let mut errors = self.source.name_conflicts(rows, &self.clips, cancel)?;
        if rows.iter().any(|r| matches!(r.item.kind, ContentKind::Node | ContentKind::Skin)) {
            let (mut blocked, skins) = self.source.partition_name_locks(cancel)?;
            // 手动骨架同样禁止局部改写分片关节。无关的普通对象仍可在原位置改名。
            if !skins.is_empty() { blocked.extend(joint_set(&self.source.json)?); }
            for (row, error) in rows.iter().zip(&mut errors) {
                active(cancel)?;
                let ContentItem { kind, id } = row.item;
                if kind == ContentKind::Node && self.bone_locked(id) {
                    *error = Some(BONE_LOCKED.into());
                } else if (kind == ContentKind::Node && blocked.contains(&id))
                    || (kind == ContentKind::Skin && skins.contains(&id))
                {
                    *error = Some("分片蒙皮的关联项不支持单独改名".into());
                }
            }
        }
        Ok(errors)
    }

    /// 后台按明确选区的顺序生成预览。只读原始名称和必要的命名空间，不为预检编码 GLB。
    pub fn preview_content_renames(
        &self, items: &[ContentItem], mut name: impl FnMut(ContentItem, &str) -> String,
        cancel: &AtomicBool,
    ) -> Result<Vec<ContentRename>, String> {
        self.check_rename_input(items.len(), cancel)?;
        let mut rows = Vec::with_capacity(items.len());
        for &item in items {
            active(cancel)?;
            let old = self.content_name(item)?;
            rows.push(ContentRename {
                item, old_name: old.into(), new_name: name(item, old).trim().into(), conflict: None,
            });
        }
        let errors = self.rename_conflicts(&rows, cancel)?;
        for (row, conflict) in rows.iter_mut().zip(errors) {
            active(cancel)?;
            row.conflict = conflict;
        }
        Ok(rows)
    }

    /// 预览不是写入许可。确认时重新检查原名、冲突与锁，仅返回可由一次文档历史采用的完整结果。
    pub fn rename_content(
        &self, rows: &[ContentRename], cancel: &AtomicBool,
    ) -> Result<Self, String> {
        self.check_rename_input(rows.len(), cancel)?;
        let errors = self.rename_conflicts(rows, cancel)?;
        let mut structural = false;
        let mut animated = false;
        for (row, error) in rows.iter().zip(errors) {
            active(cancel)?;
            if let Some(error) = error.or_else(|| row.conflict.clone()) { return Err(error); }
            if self.content_name(row.item)? != row.old_name {
                return Err("内容原名已改变，请重新预览".into());
            }
            if row.new_name != row.old_name {
                if row.item.kind == ContentKind::Animation { animated = true; } else { structural = true; }
            }
        }
        let mut next = if structural {
            let edit = |draft: &mut GlbStructure| draft.write_content_names(rows, cancel);
            if self.source.has_scene_marker()? {
                // 场景配方的几何摘要覆盖材质和贴图描述，继续由原结构事务做字节级核验。
                self.edit_structure(edit)?
            } else {
                // 普通 GLB 沿用内存结构事务，未改动的 BIN、几何块与外链继续跟历史共享。
                let mut draft = Arc::unwrap_or_clone(self.structure_snapshot()?);
                edit(&mut draft)?;
                active(cancel)?;
                self.adopt_document(self.from_draft_structure(draft)?)?
                    .ok_or("所选内容的名称没有变化")?
            }
        } else if animated {
            self.clone()
        } else {
            return Err("所选内容的名称没有变化".into());
        };
        // 结构重建会恢复会话的动作与通道身份。完成重建后再按稳定片段 ID 改名，由原保存器落盘。
        if animated {
            for row in rows {
                active(cancel)?;
                if row.item.kind == ContentKind::Animation {
                    let position = next.clip_position(row.item.id).ok_or("动画片段已改变")?;
                    next.clips[position].name.clone_from(&row.new_name);
                }
            }
        }
        active(cancel)?;
        Ok(next)
    }
}
