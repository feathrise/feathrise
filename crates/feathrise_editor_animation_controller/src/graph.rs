//! 混合规则弹框内的子图草稿。沿用当前不可变文档，只有改过的图需要写时复制。
use super::types::GroupDraft;
use feathrise_character::character_animation::{
    BlendBinding, BlendGraph, BlendLink, BlendNode, BlendOp, BlendPort, ControllerDefinition,
    GroupBlend, LayerKind,
};
use std::sync::Arc;

#[derive(Clone, PartialEq, Eq)]
pub(super) enum GraphAction {
    New, Show(String), Bind, Unbind, Delete,
    Member(LayerKind, String), Mix(GroupBlend), Subgraph(String),
    Select(String), Remove, Connect(BlendLink), Disconnect(BlendPort), Home,
}

#[derive(Clone)]
enum Entry { Original(usize), Edited(Arc<BlendGraph>) }

#[derive(Clone)]
pub(super) struct GraphDraft {
    source: Arc<ControllerDefinition>,
    entries: Vec<Entry>,
    pub current: Option<String>,
    pub selected: Option<String>,
    pub pan: [f32; 2],
    pub revision: u64,
}

impl GraphDraft {
    pub fn new(source: &Arc<ControllerDefinition>, rule: Option<&feathrise_character::character_animation::StateGroup>) -> Self {
        let current = rule.and_then(|r| source.blend_graph(r)).map(|g| g.id.clone());
        Self {
            source: source.clone(), entries: (0..source.blend_graphs.len()).map(Entry::Original).collect(),
            current, selected: None, pan: [0.; 2], revision: 0,
        }
    }

    pub fn graphs(&self) -> impl Iterator<Item = &BlendGraph> {
        self.entries.iter().map(|entry| match entry {
            Entry::Original(i) => &self.source.blend_graphs[*i],
            Entry::Edited(graph) => graph.as_ref(),
        })
    }

    pub fn active(&self) -> Option<&BlendGraph> {
        let id = self.current.as_ref()?;
        self.graphs().find(|g| &g.id == id)
    }

    pub fn selected_node(&self) -> Option<&BlendNode> {
        let id = self.selected.as_ref()?;
        self.active()?.nodes.iter().find(|node| &node.id == id)
    }

    fn at(&self, id: &str) -> Result<usize, String> {
        self.graphs().position(|g| g.id == id).ok_or_else(|| "混合图已不存在".into())
    }

    fn edit(&mut self, index: usize) -> &mut BlendGraph {
        let slot = &mut self.entries[index];
        if let Entry::Original(i) = slot {
            *slot = Entry::Edited(Arc::new(self.source.blend_graphs[*i].clone()));
        }
        let Entry::Edited(graph) = slot else { unreachable!() };
        Arc::make_mut(graph)
    }

    fn show(&mut self, id: Option<String>) {
        self.current = id;
        self.selected = None;
        self.pan = [0.; 2];
    }

    pub fn move_node(&mut self, id: &str, position: [f32; 2]) -> Result<(), String> {
        let index = self.at(self.current.as_deref().ok_or("未选择图")?)?;
        let node = self.edit(index).nodes.iter_mut().find(|n| n.id == id).ok_or("节点已不存在")?;
        node.position = position;
        self.selected = Some(id.into());
        self.revision = self.revision.wrapping_add(1);
        Ok(())
    }

    pub fn capture(&mut self, name: String, factor: Option<f32>) -> Result<(), String> {
        let Some(graph) = self.active() else { return Ok(()); };
        let changed = self.selected_node().is_some_and(|n|
            matches!(n.op, BlendOp::Mix { factor: old, .. } if Some(old) != factor));
        if graph.name == name && !changed { return Ok(()); }
        let index = self.at(&graph.id)?;
        let selected = self.selected.clone();
        let graph = self.edit(index);
        graph.name = name;
        if let Some(value) = factor && let Some(node) = graph.nodes.iter_mut().find(|n| Some(&n.id) == selected.as_ref())
            && let BlendOp::Mix { factor, .. } = &mut node.op { *factor = value; }
        Ok(())
    }

    pub fn changed(&self) -> bool {
        self.entries.len() != self.source.blend_graphs.len()
            || self.entries.iter().any(|e| matches!(e, Entry::Edited(_)))
    }

    pub fn apply(&self, doc: &mut ControllerDefinition) -> Result<(), String> {
        // 坏修订仍可保留上一次正常预览。原槽下标仅对这份定义有效，后台核对后才能取回原图。
        if self.source.as_ref() != doc { return Err("控制器已变更，请重新载入后再编辑混合图".into()); }
        if !self.changed() { return Ok(()); }
        let mut original: Vec<_> = std::mem::take(&mut doc.blend_graphs).into_iter().map(Some).collect();
        doc.blend_graphs = self.entries.iter().map(|entry| match entry {
            Entry::Original(i) => original[*i].take().expect("每张原图只有一个草稿槽"),
            Entry::Edited(graph) => graph.as_ref().clone(),
        }).collect();
        Ok(())
    }
}

impl GroupDraft {
    pub fn graph_action(&mut self, action: &GraphAction) -> Result<(), String> {
        use GraphAction as A;
        let draft = &mut self.graph;
        let key = BlendBinding { layer: self.kind, rule: self.id.clone() };
        let bound = draft.graphs().position(|g| g.bindings.contains(&key));
        let fresh = crate::view::new_id;
        match action {
            A::New => {
                let id = fresh("graph");
                let graph = BlendGraph {
                    id: id.clone(), name: format!("混合图 {}", draft.entries.len() + 1),
                    bindings: if bound.is_none() { vec![key] } else { Vec::new() },
                    nodes: vec![BlendNode { id: fresh("node"), position: [284., 120.], op: BlendOp::Output }],
                    links: Vec::new(),
                };
                draft.entries.push(Entry::Edited(Arc::new(graph)));
                draft.show(Some(id));
            }
            A::Show(id) => { draft.at(id)?; draft.show(Some(id.clone())); }
            A::Home => draft.pan = [0.; 2],
            A::Unbind => {
                let index = bound.ok_or("规则尚未绑定图")?;
                draft.edit(index).bindings.retain(|b| b != &key);
            }
            _ => {
                let id = draft.current.clone().ok_or("请先选择混合图")?;
                let index = draft.at(&id)?;
                let selected = draft.selected.clone();
                match action {
                    A::Bind => {
                        if let Some(old) = bound {
                            if old == index { return Ok(()); }
                            draft.edit(old).bindings.retain(|b| b != &key);
                        }
                        draft.edit(index).bindings.push(key);
                    }
                    A::Delete => {
                        // 检查全库的直接入边，覆盖未打开的子图和任意层间接调用，不能静默级联删除。
                        if let Some(caller) = draft.graphs().find(|g| g.id != id && g.refers_to(&id)) {
                            return Err(format!("子图仍被「{}」引用，请先移除引用节点", caller.name));
                        }
                        if !draft.active().unwrap().bindings.is_empty() { return Err("请先解除该图与所有规则的绑定".into()); }
                        draft.entries.remove(index);
                        let next = draft.graphs().find(|g| g.bindings.contains(&key)).map(|g| g.id.clone());
                        draft.show(next);
                    }
                    A::Select(node) => {
                        if !draft.active().unwrap().nodes.iter().any(|n| n.id == *node) { return Err("节点已不存在".into()); }
                        draft.selected = Some(node.clone());
                    }
                    A::Remove => {
                        let node = draft.selected_node().ok_or("请先选中节点")?;
                        if node.op == BlendOp::Output { return Err("请保留唯一输出节点".into()); }
                        let node = node.id.clone();
                        let graph = draft.edit(index);
                        graph.nodes.retain(|n| n.id != node);
                        graph.links.retain(|e| e.from != node && e.to != node);
                        draft.selected = None;
                    }
                    A::Connect(link) => {
                        let graph = draft.active().unwrap();
                        if !graph.nodes.iter().any(|n| n.id == link.from && n.op != BlendOp::Output)
                            || !graph.nodes.iter().any(|n| n.id == link.to && n.op.inputs().contains(&link.port)) {
                            return Err("连线端口已失效".into());
                        }
                        // 改接只替换目标端口。出口可以扇出，环和未接端口在后台连同子图一次校验。
                        let links = &mut draft.edit(index).links;
                        links.retain(|e| e.to != link.to || e.port != link.port);
                        links.push(link.clone());
                        draft.selected = Some(link.to.clone());
                    }
                    A::Disconnect(port) => {
                        let to = selected.ok_or("请先选择输入节点")?;
                        draft.edit(index).links.retain(|e| e.to != to || e.port != *port);
                    }
                    A::Member(..) | A::Mix(_) | A::Subgraph(_) => {
                        let op = match action {
                            A::Member(layer, state) => {
                                if !self.members.iter().any(|m| m.member.layer == *layer && m.member.state == *state) {
                                    return Err("该状态已不属于当前规则".into());
                                }
                                BlendOp::Member { layer: *layer, state: state.clone() }
                            }
                            A::Mix(blend) => BlendOp::Mix { blend: *blend, factor: if *blend == GroupBlend::Add { 1. } else { 0.5 } },
                            A::Subgraph(graph) => { draft.at(graph)?; BlendOp::Subgraph { graph: graph.clone() } }
                            _ => unreachable!(),
                        };
                        let node = fresh("node");
                        // 在同列找空位。新增节点超过可见区时只平移视图，不重排作者已布好的节点。
                        let x = if matches!(op, BlendOp::Mix { .. }) { 150. } else { 16. } - draft.pan[0];
                        let mut rows: Vec<_> = draft.active().unwrap().nodes.iter()
                            .filter(|n| (n.position[0] - x).abs() < 120.).map(|n| n.position[1]).collect();
                        rows.sort_unstable_by(f32::total_cmp);
                        let mut y = 20. - draft.pan[1];
                        for row in rows {
                            if row - y >= 66. { break; }
                            y = y.max(row + 66.);
                        }
                        draft.pan[1] = draft.pan[1].min(218. - y);
                        let position = [x, y];
                        draft.edit(index).nodes.push(BlendNode { id: node.clone(), position, op });
                        draft.selected = Some(node);
                    }
                    _ => unreachable!(),
                }
            }
        }
        draft.revision = draft.revision.wrapping_add(1);
        Ok(())
    }
}
