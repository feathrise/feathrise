//! 当前工程主资产根内的规则入口；空白和示例都是可直接保存的版本 1 文档。

use crate::session::types::SourceContents;
use std::sync::Arc;

pub const PATH: &str = "project_rules.json";
pub const EMPTY: &str = "{\n  \"version\": 1,\n  \"variables\": {},\n  \"rules\": []\n}\n";
pub const EXAMPLE: &str = include_str!("example.json");

mod edit;
mod form;
mod schema;
mod source;
pub use edit::{RuleEdit, apply, apply_scoped};
pub use form::{
    ActionForm, ConditionForm, LocationForm, RuleForm, RulesForm, SceneForm, TriggerForm,
    ValueKind, VariableForm,
};
pub use schema::validate;

/// 规则表单与演出绑定在后台共用同一份原始页做局部修改，保留未编辑字段的拼写和混合换行。
/// 原生文本框使用 LF 坐标，实际写盘和撤销使用保留原换行的不可变字节。
pub fn apply_pages(
    pages: &[Arc<str>], scene: Option<&str>, edit: RuleEdit,
) -> Result<Option<SourceContents>, String> {
    let joined;
    let raw = if let [only] = pages {
        only.as_ref()
    } else {
        joined = pages.iter().map(AsRef::as_ref).collect::<String>();
        &joined
    };
    let disk: Arc<str> = apply_scoped(raw, scene, edit)?.into();
    if disk.as_ref() == raw {
        return Ok(None);
    }
    let text = if disk.contains("\r\n") { disk.replace("\r\n", "\n").into() } else { disk.clone() };
    Ok(Some(SourceContents { text, pages: vec![disk] }))
}

#[cfg(test)]
mod tests;
