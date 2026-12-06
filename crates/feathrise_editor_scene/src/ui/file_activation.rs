//! 固定文件栏与浮动文件窗共用同一套文件、目录的单击与双击开启规则。

use feathrise_editor_core::ProjectInputSettings;

pub(crate) struct FileActivationClick<T> {
    identity: T,
    seconds: f64,
}

/// 身份由各列表绑定当前条目与目录修订；双击后第三下重新计时。
pub(crate) fn opens_row<T: Eq>(
    previous: &mut Option<FileActivationClick<T>>,
    identity: T,
    seconds: Option<f64>,
    directory: bool,
    settings: Option<&ProjectInputSettings>,
    modified: bool,
) -> bool {
    if modified { *previous = None; return false; } // 多选手势结束已有的双击序列。
    let single = settings.is_some_and(|settings| {
        if directory { settings.file_activation.single_click_directories }
        else { settings.file_activation.single_click_files }
    });
    let double = seconds.is_some_and(|now| previous.as_ref().is_some_and(|first|
        first.identity == identity && (0.0..=0.4).contains(&(now - first.seconds))));
    let open = single || double;
    *previous = if open { None } else { seconds.map(|seconds| FileActivationClick { identity, seconds }) };
    open
}

#[cfg(test)]
#[test]
fn double_click_requires_matching_row_revision_and_resets_after_open() {
    let mut previous = None;
    assert!(!opens_row(&mut previous, ("folder", 1), Some(1.0), true, None, false));
    assert!(!opens_row(&mut previous, ("folder", 2), Some(1.1), true, None, false));
    assert!(!opens_row(&mut previous, ("folder", 2), Some(1.2), true, None, true));
    assert!(!opens_row(&mut previous, ("folder", 2), Some(1.3), true, None, false));
    assert!(opens_row(&mut previous, ("folder", 2), Some(1.4), true, None, false));
    assert!(!opens_row(&mut previous, ("folder", 2), Some(1.5), true, None, false));
    assert!(!opens_row(&mut previous, ("folder", 2), Some(2.0), true, None, false));
    let mut settings = ProjectInputSettings::default();
    settings.file_activation.single_click_directories = true;
    assert!(opens_row(&mut previous, ("other", 2), None, true, Some(&settings), false));
    assert!(!opens_row(&mut previous, ("other", 2), None, true, Some(&settings), true));
    assert!(!opens_row(&mut previous, ("file", 2), None, false, Some(&settings), false));
}
