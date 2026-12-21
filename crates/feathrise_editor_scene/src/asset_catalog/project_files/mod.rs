//! 目录状态在文件模型中，宿主只把文件选择交给实际文档。
pub(crate) use feathrise_editor_file_manager_model::project_files::{
    EditorProjectFileCatalog, ProjectFileIdentity, ProjectFileNavigation,
};

#[cfg(test)]
pub(crate) use feathrise_editor_file_manager::fixed::scan::{poll_project_file_scan, start_project_file_scan};
#[cfg(test)]
mod tests;
