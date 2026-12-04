//! 宣传片任务面板展示真实阶段、工具输出和发布回执。展开日志时挂载编辑器的公共终端。

use super::*;
use crate::project_log::{LogViews, ProjectLogState, RecentLine};

#[derive(Component, Clone, Copy)]
pub(in crate::cinematic_movie) enum Readout {
    Elapsed,
    File,
    Specification,
    Headline,
    Detail,
    Count,
    Encode,
    LogAge,
    Latest,
    Output,
    Footer,
}

#[derive(Component)]
pub(in crate::cinematic_movie) struct Stage(u8);

#[derive(Component)]
pub(in crate::cinematic_movie) struct MeterFill;

pub(super) fn elapsed(header: &mut ChildSpawnerCommands, font: &Handle<Font>) {
    header.spawn((Readout::Elapsed, Name::new("CinematicExportElapsed"), text(font, 12., c::TEXT_MUTED), Node {
        display: Display::None, ..default()
    }));
}

pub(super) fn footer_note(footer: &mut ChildSpawnerCommands, font: &Handle<Font>) {
    footer.spawn((Readout::Footer, Name::new("CinematicExportFooter"), text(font, 12., c::TEXT_MUTED), Node {
        display: Display::None, flex_grow: 1., min_width: px(0), ..default()
    }));
}

pub(super) fn mount(body: &mut ChildSpawnerCommands, font: &Handle<Font>) {
    body.spawn((Section::Task, column(Display::None, 12.))).with_children(|task| {
        task.spawn((
            Node { padding: UiRect::axes(px(10), px(8)), ..column(Display::Flex, 3.) },
            BackgroundColor(c::PANEL_BG_SECTION),
        )).with_children(|asset| {
            asset.spawn((Readout::File, text(font, 14., c::TEXT_PRIMARY)));
            asset.spawn((Readout::Specification, text(font, 12., c::TEXT_MUTED)));
        });
        task.spawn(Node { column_gap: px(6), flex_shrink: 0., ..default() }).with_children(|steps| {
            for (index, title) in ["检查设置", "准备工程", "逐帧摄影", "编码视频", "写入文件"].into_iter().enumerate() {
                steps.spawn(Node {
                    flex_basis: px(0), flex_grow: 1., min_width: px(0),
                    flex_direction: FlexDirection::Column, row_gap: px(4), ..default()
                }).with_children(|step| {
                    step.spawn((Stage(index as u8), Node { height: px(3), ..default() }, BackgroundColor(c::DIALOG_BORDER)));
                    step.spawn((label(font, title), TextLayout::linebreak(bevy::text::LineBreak::AnyCharacter)));
                });
            }
        });
        task.spawn(column(Display::Flex, 4.)).with_children(|activity| {
            activity.spawn(Node {
                align_items: AlignItems::Center, justify_content: JustifyContent::SpaceBetween,
                flex_wrap: FlexWrap::Wrap, row_gap: px(4), column_gap: px(8), ..default()
            }).with_children(|status| {
                status.spawn((Readout::Headline, Name::new("CinematicExportPhase"), text(font, 20., c::TEXT_PRIMARY)));
                status.spawn((Readout::Count, Name::new("CinematicExportCount"), text(font, 14., c::TEXT_PRIMARY)));
            });
            activity.spawn((Readout::Detail, Name::new("CinematicExportTaskDetail"), text(font, 12., c::TEXT_MUTED)));
        });
        task.spawn((Section::Meter, column(Display::None, 4.))).with_children(|meter| {
            meter.spawn((Node { height: px(5), ..default() }, BackgroundColor(c::DIALOG_BORDER)))
                .with_child((MeterFill, Node { width: percent(0), height: percent(100), ..default() }, BackgroundColor(c::TEXT_ACCENT)));
            meter.spawn((Readout::Encode, Name::new("CinematicExportEncodeProgress"), text(font, 12., c::TEXT_MUTED)));
        });
        task.spawn((Section::Choices, ChoiceRow::default(), Node {
            display: Display::None,
            flex_wrap: FlexWrap::Wrap, column_gap: px(6), row_gap: px(4), flex_shrink: 0., ..default()
        }));
        task.spawn((
            Node { padding: UiRect::all(px(6)), ..column(Display::Flex, 4.) },
            BackgroundColor(c::PANEL_BG_SECTION),
        )).with_children(|log| {
            log.spawn(Node {
                align_items: AlignItems::Center, justify_content: JustifyContent::SpaceBetween,
                flex_wrap: FlexWrap::Wrap, column_gap: px(8), ..default()
            }).with_children(|title| {
                button(title, font, Action::Logs, "CinematicExportLogs", "展开任务日志");
                title.spawn((Readout::LogAge, text(font, 12., c::TEXT_MUTED)));
            });
            log.spawn((Section::Latest, Node {
                overflow: Overflow::clip(), min_width: px(0), height: px(18), ..default()
            })).with_child((
                Name::new("CinematicExportLatestLog"), Readout::Latest, text(font, 12., c::TEXT_PRIMARY),
            ));
            log.spawn((
                Section::Log, MovieLogHost, RelativeCursorPosition::default(),
                Node { height: px(172), min_height: px(0), overflow: Overflow::clip(), ..column(Display::None, 0.) },
            ));
        });
        task.spawn((Section::Output, column(Display::None, 3.))).with_children(|output| {
            output.spawn(label(font, "输出位置"));
            output.spawn((Name::new("CinematicExportOutput"), Readout::Output, text(font, 13., c::TEXT_PRIMARY)));
        });
    });
}

fn text(font: &Handle<Font>, size: f32, color: Color) -> impl Bundle {
    (
        Text::default(),
        TextFont { font: font.clone().into(), font_size: size.into(), ..default() },
        TextColor(color),
        TextLayout::linebreak(bevy::text::LineBreak::WordOrCharacter),
        Pickable::IGNORE,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::cinematic_movie) struct Clock {
    elapsed: u64,
    output: Option<(u64, u64)>,
}

pub(in crate::cinematic_movie) fn refresh_task(
    state: Res<MoviePanel>,
    logs: (Option<Res<LogViews>>, Option<Res<ProjectLogState>>),
    mut clock: Local<Option<Clock>>,
    mut readings: Query<(&Readout, &mut Text, &mut TextColor, &mut Node), Without<MeterFill>>,
    mut stages: Query<(&Stage, &mut BackgroundColor)>,
    mut meter: Query<&mut Node, With<MeterFill>>,
) {
    if state.document.is_none() { return; }
    let Some(task) = &state.task else {
        if state.is_changed() {
            for (readout, _, _, mut node) in &mut readings {
                if matches!(readout, Readout::Elapsed | Readout::Footer) { display(&mut node, false); }
            }
        }
        *clock = None;
        return;
    };
    let latest = task.log.as_ref().and_then(|sink| {
        logs.0.as_ref()?.movie_latest(logs.1.as_ref()?, sink)
    });
    let outcome = task.outcome();
    let current = Clock {
        elapsed: task.finished.as_ref().map_or_else(|| task.started.elapsed(), |(duration, _)| *duration).as_secs(),
        output: latest.map(|line| (line.sequence, if outcome.is_none() { line.at.elapsed().as_secs() } else { 0 })),
    };
    if !state.is_changed() && *clock == Some(current) { return; }
    *clock = Some(current);

    let cancelling = state.running.as_ref().is_some_and(|job| job.cancel_requested);
    let waiting = matches!(task.phase, Phase::Build) && latest.is_some_and(cargo_lock);
    let compiling = matches!(task.phase, Phase::Build) && latest.is_some_and(cargo_compiling);
    let (headline, detail) = describe(task.phase, outcome, cancelling, waiting, compiling);
    let written = matches!(outcome, Some(Finished::Export(ExportResult::Written { .. })));
    let failed = matches!(outcome, Some(Finished::Failed(_)));
    let stage = if written { 5 } else { stage_index(task.phase) };
    for (Stage(index), mut strip) in &mut stages {
        strip.set_if_neq(BackgroundColor(match *index {
            index if index < stage => c::COPPER_BORDER,
            index if index == stage && failed => c::DANGER_BORDER,
            index if index == stage => c::TEXT_ACCENT,
            _ => c::DIALOG_BORDER,
        }));
    }
    let percent_done = match task.phase {
        Phase::Encode { frames, total } => 100. * frames as f64 / total as f64,
        _ => 0.,
    };
    for mut fill in &mut meter {
        let width = percent(percent_done as f32);
        if fill.width != width { fill.width = width; }
    }

    let options = &task.options;
    let scene = match &options.scene {
        Some(scene) if state.document.as_ref().and_then(|doc| doc.scene.as_ref()) == Some(scene) => "当前场景",
        Some(scene) => scene,
        None => "工程开局",
    };
    for (readout, mut text, mut color, mut node) in &mut readings {
        let value = match readout {
            Readout::Elapsed => format!("已用时 {}", clock_text(current.elapsed)),
            Readout::File => options.output.file_name().unwrap_or(options.output.as_os_str()).to_string_lossy().into_owned(),
            Readout::Specification => format!("{scene} · {} × {} · {} fps", options.settings.width, options.settings.height, options.settings.fps),
            Readout::Headline => {
                color.set_if_neq(TextColor(if failed { c::DANGER_TEXT } else if written { c::TEXT_GREEN }
                    else if waiting || cancelling || task.choice().is_some() { c::TEXT_ACCENT } else { c::TEXT_PRIMARY }));
                headline.into()
            }
            Readout::Detail => detail.clone(),
            Readout::Count => match (outcome, task.phase) {
                (Some(Finished::Export(ExportResult::Written { frames, .. })), _) =>
                    format!("{:.2} 秒 · {frames} 帧", *frames as f64 / f64::from(options.settings.fps)),
                (None, Phase::Capture { frames, total }) => format!("已回读 {frames} / {total} 帧"),
                _ => String::new(),
            },
            Readout::Encode => match task.phase {
                Phase::Encode { frames, total } => format!("已编码 {frames} / {total} 帧 · {:.0}%", percent_done.floor()),
                _ => String::new(),
            },
            Readout::LogAge => match current.output {
                Some(_) if outcome.is_some() => "任务已结束".into(),
                Some((_, 0)) => "最近输出 · 刚刚".into(),
                Some((_, seconds)) => format!("最近输出 · {seconds} 秒前"),
                None => String::new(),
            },
            Readout::Latest => latest.map_or("等待任务输出…", |line| line.text.as_str()).into(),
            Readout::Output => match outcome {
                Some(Finished::Export(ExportResult::Written { path, .. })) => crate::project::display_path(path),
                _ => String::new(),
            },
            Readout::Footer => {
                // 文件后来被移动或系统打开失败时，单独提示定位结果并保留发布回执。
                color.set_if_neq(TextColor(if task.reveal_error.is_some() { c::DANGER_TEXT } else { c::TEXT_MUTED }));
                match outcome {
                    None => "导出成功后写入目标文件".into(),
                    Some(Finished::Failed(_) | Finished::Cancelled) => "保留已有影片与作者草稿".into(),
                    _ => task.reveal_error.clone().unwrap_or_default(),
                }
            }
        };
        if matches!(readout, Readout::Elapsed | Readout::Footer) { display(&mut node, !value.is_empty()); }
        if text.0 != value { text.0 = value; }
    }
}

fn cargo_lock(line: &RecentLine) -> bool {
    line.source == LogSource::Stderr && line.text.trim_start().starts_with("Blocking waiting for file lock")
}

fn cargo_compiling(line: &RecentLine) -> bool {
    line.source == LogSource::Stderr && ["Compiling ", "Building "].iter()
        .any(|prefix| line.text.trim_start().starts_with(prefix))
}

fn stage_index(phase: Phase) -> u8 {
    match phase {
        Phase::Check => 0,
        Phase::Build => 1,
        Phase::Load | Phase::Capture { .. } => 2,
        Phase::Encode { .. } => 3,
        Phase::Publish => 4,
    }
}

fn describe(phase: Phase, outcome: Option<&Finished>, cancelling: bool, waiting: bool, compiling: bool) -> (&'static str, String) {
    if let Some(outcome) = outcome {
        return match outcome {
            Finished::Export(ExportResult::Written { .. }) => ("导出完成", "MP4 文件已写入所选位置".into()),
            Finished::Export(ExportResult::Choice(_)) => ("等待选择对白分支", "选择这份影片要拍摄的对白".into()),
            Finished::Cancelled => ("已取消导出", "本次任务已结束".into()),
            Finished::Failed(error) => {
                let title = match phase {
                    Phase::Check => "导出检查失败",
                    Phase::Build => "工程准备失败",
                    Phase::Load | Phase::Capture { .. } => "逐帧摄影失败",
                    Phase::Encode { .. } => "视频编码失败",
                    Phase::Publish => "写入视频失败",
                };
                let summary = error.lines().find(|line| !line.trim().is_empty()).unwrap_or(error);
                let advice = error.lines().find(|line| line.starts_with("处理建议："));
                (title, advice.map_or_else(|| summary.into(), |advice| format!("{summary}\n{advice}")))
            }
        };
    }
    let (headline, detail) = if cancelling {
        ("正在取消导出", "等待本次后台进程退出并清理暂存文件")
    } else if waiting {
        ("正在等待构建锁", "占用文件锁的 Cargo 任务结束后继续")
    } else {
        match phase {
            Phase::Check => ("正在检查导出设置", "核对演出文件、输出目录和 H.264 编码器"),
            Phase::Build if compiling => ("正在编译工程", "Cargo · Debug 构建"),
            Phase::Build => ("正在准备工程运行程序", "Cargo · Debug 构建"),
            Phase::Load => ("正在加载拍摄场景", "等待摄影进程交回画面"),
            Phase::Capture { .. } => ("正在逐帧摄影", "每帧完成回读后推进影片时间"),
            Phase::Encode { .. } => ("正在编码视频", "FFmpeg · H.264"),
            Phase::Publish => ("正在写入输出文件", "编码结果已核对，正在发布 MP4"),
        }
    };
    (headline, detail.into())
}

fn clock_text(seconds: u64) -> String {
    if seconds >= 3600 {
        format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}
