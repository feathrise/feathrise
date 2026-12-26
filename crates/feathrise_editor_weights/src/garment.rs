//! 静置修权页的服装绑定与局部操作。新增节点交给原结构历史，已有图元走原调权单槽。

use super::{animation::AnimationEditorState, panel::Action, resources::*, systems::{Target, queue, retire}};
use feathrise_editor_glb_model::weights::{ExternalTransfer, Operation};
use feathrise_editor_animation_model::data::{AnimationDocument, GARMENT_KEY, Garment};
use feathrise_editor_weights_model::components::GarmentField;
use bevy::{prelude::{Component, Query, ResMut}, text::EditableText};
use std::sync::{Arc, Weak, atomic::{AtomicBool, Ordering}};

/// 字段跟随真实节点和文档版本。同节点切换图元保留正在输入的文本，不能把旧内容提交到别的节点。
#[derive(Component, Default, Clone)]
pub(super) struct Source {
    document: Weak<AnimationDocument>,
    node: usize,
}

impl Source {
    fn current(&self, session: &Session) -> bool {
        self.node == session.doc.surface(session.surface).node && self.document.as_ptr() == Arc::as_ptr(&session.source)
    }
}

pub(super) type Inputs<'w, 's> = Query<'w, 's, (&'static GarmentField, &'static Source, &'static EditableText)>;

pub(super) fn marked(session: &Session) -> bool {
    session.source.node_extra(session.doc.surface(session.surface).node, GARMENT_KEY).is_some()
}

pub(super) fn sync(mut state: ResMut<WeightEditor>, mut inputs: Query<(&GarmentField, &mut Source, &mut EditableText)>) {
    let Some(session) = state.session.as_ref() else {
        for (_, mut source, _) in &mut inputs {
            if source.document.strong_count() != 0 { *source = Source::default(); }
        }
        return;
    };
    if inputs.iter().all(|(_, source, _)| source.current(session)) { return; }
    let node = session.doc.surface(session.surface).node;
    let result = session.source.source_structure().garment(node);
    let garment = result.as_ref().ok().and_then(Option::as_ref);
    for (field, mut source, mut input) in &mut inputs {
        let text = garment.map_or_else(String::new, |g| match field {
            GarmentField::Hide => g.hide.join("\n"),
            GarmentField::Tint => g.tint.map_or_else(String::new, |rgba| rgba.map(|v| v.to_string()).join(",")),
        });
        input.clear();
        input.editor.set_text(&text);
        *source = Source { document: Arc::downgrade(&session.source), node };
    }
    if let Err(error) = result { state.notice = error; state.bump(); }
}

fn parse(hide: &str, tint: &str) -> Result<Garment, String> {
    let tint = if tint.trim().is_empty() { None } else {
        let invalid = "染色请填写四个逗号分隔的 0 到 1 数值，或留空";
        let mut parts = tint.split([',', '，']);
        let mut rgba = [0.; 4];
        for value in &mut rgba { *value = parts.next().ok_or(invalid)?.trim().parse().map_err(|_| invalid)?; }
        if parts.next().is_some() { return Err(invalid.into()); }
        Some(rgba)
    };
    Ok(Garment { hide: hide.lines().map(str::to_owned).collect(), tint })
}

fn values(inputs: &Inputs, session: &Session) -> Result<[String; 2], String> {
    let read = |field| {
        let (_, _, input) = inputs.iter().find(|(f, source, _)| **f == field && source.current(session))
            .ok_or("服装部件节点已变化，请重新核对设置")?;
        if input.is_composing() { return Err("请先完成文字输入"); }
        Ok(input.value().to_string())
    };
    Ok([read(GarmentField::Hide)?, read(GarmentField::Tint)?])
}

pub(super) fn apply(state: &mut WeightEditor, target: &Target, animation: Option<&mut AnimationEditorState>,
    action: Action, inputs: &Inputs, retirement: Option<&mut feathrise_editor_core::retirement::AuthoringRetirement>) -> Result<(), String>
{
    let session = state.session.as_mut().ok_or("请先进入修权")?;
    let surface = session.surface;
    if action == Action::TransferSource {
        session.transfer_source = Some(surface);
        let source = BodySnapshot { key: session.key.clone(), source: session.source.clone(), doc: session.doc.clone(), surface,
            weights: session.drafts[surface].weights.clone() };
        if let Some(previous) = state.copied_body.replace(source) { retire(previous, retirement); }
        state.notice = "已设为来源，可切到另一个图元或 GLB 传递权重".into();
        return Ok(());
    }
    if matches!(action, Action::BindGarment | Action::MarkGarment | Action::UnmarkGarment) {
        let animation = animation.ok_or("角色文档尚未打开")?;
        let key = session.key.clone();
        let path = key.root.join(&key.path);
        if session.dirty() { return Err("请等待身体权重写入模型文档".into()); }
        let cursor = animation.sessions.get(&path).ok_or("角色文档已关闭")?.cursor;
        let source = session.source.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        let node = session.doc.surface(surface).node;
        let binding = action == Action::BindGarment;
        if binding {
            let baseline = source.clone();
            let copy = target.garment().cloned().ok_or("请先从 GLB 网格对象复制为服装")?;
            if copy.document.source_path() == path && copy.node == node {
                return Err("请选择身体图元，不能把身体本身再绑定为服装".into());
            }
            let document = session.doc.clone();
            animation.queue_model_structure_edit_from(&path, &source, session.owner, move |structure| {
                feathrise_editor_animation_model::data::verify_scene_document_mesh_edit_base(&baseline)?;
                copy.document.inspect_structure(|garment| {
                    document.bind_garment(surface, structure, garment, copy.node, &copy.root, &token)
                })
            })?;
            state.notice = "正在绑定已复制服装并传递身体权重…".into();
        } else {
            let text = values(inputs, session)?;
            animation.queue_model_structure_edit_if_changed(&path, &source, session.owner, move |structure| {
                let marker = (action == Action::MarkGarment).then(|| parse(&text[0], &text[1])).transpose()?;
                let changed = structure.set_garment(node, marker)?;
                if token.load(Ordering::Acquire) { return Err("操作已取消".into()); }
                Ok(changed)
            })?;
            state.notice = "正在更新服装部件标记…".into();
        }
        state.commit = Some(Commit::Garment { key, source, cursor, cancel, binding });
        return Ok(());
    }
    let selection_only = session.mask;
    if selection_only && session.drafts[surface].selection.is_empty() { return Err("请先选择顶点或关闭「仅选区」".into()); }
    let locks = session.current_locks().clone();
    let inspect = action == Action::Inspect;
    let operation = if action == Action::Transfer {
        let strength = session.transfer_strength;
        let (source, weights, external) = if let Some(index) = session.transfer_source.filter(|&index| index != surface) {
            (index, session.drafts[index].weights.clone(), None)
        } else {
            let session = state.session.as_ref().ok_or("目标已失效")?;
            let body = state.external_body(session).ok_or("请切换到要接收权重的服装图元")?;
            let transfer = ExternalTransfer { body: body.doc.clone(), source: body.source.clone(), target: session.source.clone() };
            (body.surface, body.weights.clone(), Some(transfer))
        };
        Operation::Transfer { source, external, weights, locks, selection_only, strength }
    } else {
        Operation::Clean { threshold: session.clean_threshold, locks, selection_only, inspect }
    };
    queue(state, operation, if inspect { Reason::Inspect } else { Reason::Edit });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn garment_fields_preserve_node_names_and_optional_srgb_channels() {
        assert_eq!(parse("", "").unwrap(), Garment::default());
        let parsed = parse("Body,Left\r\n身体 右", "1， 0.5,0.25,1").unwrap();
        assert_eq!(parsed.hide, ["Body,Left", "身体 右"]);
        assert_eq!(parsed.tint, Some([1., 0.5, 0.25, 1.]));
        for bad in ["1,0,0", "1,0,0,1,0", "1,,0,1", "1,2,0,1", "0,0,NaN,1"] {
            assert!(parse("", bad).and_then(|garment| garment.validate()).is_err(), "{bad}");
        }
        assert!(parse("Body\nBody", "").unwrap().validate().is_err());
    }
}
