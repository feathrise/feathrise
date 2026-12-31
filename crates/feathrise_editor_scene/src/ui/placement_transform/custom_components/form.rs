//! 使用现有属性按钮与单行编辑器，根据工程字段说明生成当前摆放的控件。

use super::{super::property_button, Action, Address, Button, Input};
use crate::ui::{scene::FONT_PATH, text_input::EditorTextInput, theme};
use bevy::{
    prelude::*,
    text::{FontSourceTemplate, LineBreak},
};
use feathrise_editor_ui::{InteractionButton, single_line_input};
use feathrise_scene_content::editor_components::{ComponentCatalog, ComponentValues, Field, Kind};
use serde_json::Value;

pub(super) fn show(
    commands: &mut Commands,
    panel: Entity,
    placement_id: &str,
    values: &ComponentValues,
    catalog: Option<&ComponentCatalog>,
) {
    commands
        .spawn_scene(crate::ui::context_help::section_header(
            "自定义组件",
            "由当前工程注册。输入后点“应用字段”，再保存场景。资源使用工程相对路径，对象使用场景摆放 ID。",
        ))
        .insert(ChildOf(panel));
    let mut form = Form { commands, panel };
    if let Some(catalog) = catalog {
        if catalog.0.is_empty() {
            form.label("当前工程没有注册自定义组件。");
        } else {
            form.label(&format!("摆放 ID · {placement_id}"));
        }
        for id in catalog.0.keys().filter(|id| !values.contains_key(*id)) {
            form.button(&format!("＋ 添加 {}", short_name(id)), Action::Add(id.clone()));
        }
    } else if values.is_empty() {
        // 只绑定编辑器提示，工程定义的组件 ID 与字段名始终按原文显示。
        let hint = form.label("连接工程 3D 后，显示工程注册的组件。");
        form.commands.entity(hint).insert(feathrise_editor_ui::localization::LocalizedText::new("placement.components.offline"));
    }
    for (id, data) in values {
        form.label(id);
        if let Some(field) = catalog.and_then(|c| c.0.get(id)) {
            let mut value = data.clone();
            match field.complete(&mut value) {
                Ok(()) => form.field(
                    field,
                    &value,
                    Address {
                        id: id.clone(),
                        pointer: String::new(),
                    },
                ),
                Err(reason) => { form.label(&format!("字段定义已变化，保留原值 · {reason}")); }
            }
        } else {
            form.label("当前工程未提供字段说明，原值随场景保留。");
        }
        form.button(&format!("移除 {}", short_name(id)), Action::Remove(id.clone()));
    }
    if catalog.is_some_and(|c| values.keys().any(|id| c.0.contains_key(id))) {
        form.button("应用字段", Action::Apply);
    }
}

fn short_name(id: &str) -> &str {
    id.rsplit("::").next().unwrap_or(id)
}

struct Form<'a, 'w, 's> {
    commands: &'a mut Commands<'w, 's>,
    panel: Entity,
}

impl Form<'_, '_, '_> {
    fn label(&mut self, label: &str) -> Entity {
        self.commands.spawn_scene(bsn! {
            Text(label) TextLayout { linebreak: LineBreak::WordOrCharacter }
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(11) }
            TextColor(theme::TEXT_PRIMARY)
            Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }
        }).insert(ChildOf(self.panel)).id()
    }

    fn button(&mut self, label: &str, action: Action) {
        let row = self
            .commands
            .spawn((
                Node {
                    width: percent(100),
                    flex_shrink: 0.0,
                    ..default()
                },
                ChildOf(self.panel),
            ))
            .id();
        self.commands
            .spawn_scene(property_button(label, Button(action), 0.0))
            .insert(ChildOf(row));
    }

    fn input(&mut self, address: Address, kind: &Kind, value: &Value) {
        let initial = value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| value.to_string());
        let row = self
            .commands
            .spawn((
                InteractionButton,
                ChildOf(self.panel),
                BackgroundColor(theme::INPUT_BG),
                Node {
                    width: percent(100),
                    height: px(25),
                    flex_shrink: 0.0,
                    padding: UiRect::horizontal(px(5)),
                    align_items: AlignItems::Center,
                    overflow: Overflow::clip_x(),
                    ..default()
                },
            ))
            .id();
        let input = self.commands.spawn_scene(bsn! {
            EditorTextInput TextLayout::no_wrap()
            Node { width: percent(100), min_width: px(0), overflow: Overflow::clip_x() }
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(11) }
            TextColor(theme::TEXT_PRIMARY)
        }).insert((ChildOf(row), single_line_input(&initial, usize::MAX),
            Input { address: address.clone(), kind: kind.clone(), initial })).id();
        self.commands.entity(row).insert(Button(Action::Focus(input)));
        if matches!(kind, Kind::AssetPath) {
            self.button("使用选中的文件", Action::UseAsset(address));
        }
    }

    fn field(&mut self, field: &Field, value: &Value, address: Address) {
        let name = address.pointer.trim_start_matches('/').replace('/', ".");
        match &field.kind {
            Kind::Group(fields) => {
                for (key, child) in fields {
                    self.field(
                        child,
                        &value[key],
                        Address {
                            id: address.id.clone(),
                            pointer: format!("{}/{key}", address.pointer),
                        },
                    );
                }
            }
            Kind::List(item) => {
                for (i, value) in value.as_array().unwrap().iter().enumerate() {
                    self.field(
                        item,
                        value,
                        Address {
                            id: address.id.clone(),
                            pointer: format!("{}/{i}", address.pointer),
                        },
                    );
                    self.button(
                        &format!("移除 {name}[{i}]"),
                        Action::DeleteItem(address.clone(), i),
                    );
                }
                self.button(
                    &format!("＋ {name} 添加一项"),
                    Action::Append(address, item.default.clone()),
                );
            }
            Kind::Bool => {
                let on = value.as_bool().unwrap();
                self.button(
                    &format!("{name} · {}", if on { "开启" } else { "关闭" }),
                    Action::Set(address, Value::Bool(!on)),
                );
            }
            Kind::Choice(choices) => {
                let selected = value.as_str().unwrap();
                if let Some(i) = choices.iter().position(|c| c == selected) {
                    let next = &choices[(i + 1) % choices.len()];
                    self.button(
                        &format!("{name} · {selected}  ›"),
                        Action::Set(address, Value::String(next.clone())),
                    );
                }
            }
            kind => {
                let hint = match kind {
                    Kind::PlacementId => " · 摆放 ID",
                    Kind::AssetPath => " · 资源路径",
                    _ => "",
                };
                self.label(&format!("{name}{hint}"));
                self.input(address, kind, value);
            }
        }
    }
}
