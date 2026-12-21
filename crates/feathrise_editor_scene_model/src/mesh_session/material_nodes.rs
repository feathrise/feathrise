//! 当前材质节点图及编辑焦点。
use super::MeshEditState;
use feathrise_editor_mesh_model::surface::material::Graph;
use std::sync::Arc;

#[derive(Clone)]
pub struct NodePanel {
    pub open: bool,
    pub graph: Arc<Graph>,
    pub focus: usize,
}

impl Default for NodePanel {
    fn default() -> Self {
        let graph = Arc::<Graph>::default();
        Self {
            open: false,
            focus: graph.base(),
            graph,
        }
    }
}

impl MeshEditState {
    pub fn nodes_open(&self) -> bool {
        self.surface.nodes.open && self.surface_open()
    }

}
