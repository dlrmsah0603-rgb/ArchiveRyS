// Channel watch tab: monitor YouTube channels for live streams and record them.
use eframe::egui::{self, Ui};

use crate::app::channel_watch::RecordingState;
use crate::app::state::AppState;
use crate::i18n::Language;

fn tr(ko: bool, en: &'static str, kr: &'static str) -> &'static str {
    if ko { kr } else { en }
}

fn quality_label(ko: bool, quality: &str) -> &'static str {
    match quality {
        "1080" => "1080p",
        "720" => "720p",
        "audio" => tr(ko, "Audio only", "오디오만"),
        _ => tr(ko, "Best", "최고 화질"),
    }
}

fn quality_combo(ui: &mut Ui, ko: bool, id: impl std::hash::Hash + std::fmt::Debug, value: &mut String) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(id)
        .selected_text(quality_label(ko, value))
        .show_ui(ui, |ui| {
            for q in ["best", "1080", "720", "audio"] {
                if ui.selectable_value(value, q.to_owned(), quality_label(ko, q)).changed() {
                    changed = true;
                }
            }
        });
    changed
}

pub(super) fn render_channel_watch_tab(ui: &mut Ui, state: &mut AppState) {
    let ko = matches!(state.config.language.resolve(), Language::KoKr);
    let default_cookies = state.item_defaults.use_cookies;
    let mut add_error: Option<String> = None;
    let mut remove_channel: Option<u64> = None;
    let mut stop_recording: Option<u64> = None;
    let mut dirty = false;

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let watch = &mut state.channel_watch;

        ui.heading(tr(ko, "Channel live watch", "채널 라이브 감시"));
        ui.horizontal(|ui| {
            if ui
                .checkbox(&mut watch.enabled, tr(ko, "Monitoring enabled", "감시 사용"))
                .changed()
            {
                dirty = true;
            }
            ui.separator();
            ui.label(tr(ko, "Check every", "확인 간격"));
            if ui
                .add(egui::DragValue::new(&mut watch.interval_secs).range(10..=3600).suffix(" s"))
                .changed()
            {
                dirty = true;
            }
            ui.separator();
            ui.label(tr(ko, "Max simultaneous recordings", "동시 녹화 최대"));
            if ui
                .add(egui::DragValue::new(&mut watch.max_concurrent).range(1..=16))
                .changed()
            {
                dirty = true;
            }
        });
        ui.small(tr(
            ko,
            "Streams that are live are recorded automatically while this app is running. Membership-only and age-restricted streams need cookies (Advance tab).",
            "앱이 실행되는 동안 라이브가 감지되면 자동으로 녹화합니다. 멤버십 전용/연령제한 스트림은 쿠키가 필요합니다 (고급 탭).",
        ));
        ui.separator();

        // Add channel form.
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut watch.input_url)
                    .hint_text("https://www.youtube.com/@IRyS/")
                    .desired_width(320.0),
            );
            quality_combo(ui, ko, "watch-new-quality", &mut watch.input_quality);
            ui.checkbox(
                &mut watch.input_live_from_start,
                tr(ko, "From start", "처음부터"),
            );
        });
        ui.horizontal(|ui| {
            ui.label(tr(ko, "Output folder (empty = default)", "저장 폴더 (비우면 기본값)"));
            ui.add(
                egui::TextEdit::singleline(&mut watch.input_output_dir).desired_width(260.0),
            );
            if ui.button(tr(ko, "Add channel", "채널 추가")).clicked() {
                if let Err(error) = watch.add_channel_from_input(default_cookies) {
                    add_error = Some(error);
                }
            }
        });
        if let Some(error) = &add_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.separator();

        // Channel list.
        ui.strong(tr(ko, "Watched channels", "감시 중인 채널"));
        if watch.channels.is_empty() {
            ui.weak(tr(ko, "No channels yet.", "등록된 채널이 없습니다."));
        }
        let statuses = watch.statuses.clone();
        for channel in watch.channels.iter_mut() {
            ui.horizontal_wrapped(|ui| {
                if ui.checkbox(&mut channel.enabled, "").changed() {
                    dirty = true;
                }
                ui.strong(&channel.name);
                ui.weak(&channel.url);
                if quality_combo(ui, ko, ("watch-quality", channel.id), &mut channel.quality) {
                    dirty = true;
                }
                if ui
                    .checkbox(&mut channel.live_from_start, tr(ko, "From start", "처음부터"))
                    .changed()
                {
                    dirty = true;
                }
                if ui.checkbox(&mut channel.use_cookies, tr(ko, "Cookies", "쿠키")).changed() {
                    dirty = true;
                }
                if ui.small_button(tr(ko, "Remove", "삭제")).clicked() {
                    remove_channel = Some(channel.id);
                }
            });
            if let Some(status) = statuses.get(&channel.id) {
                let mut text = match status.last_checked {
                    Some(at) => format!(
                        "{} {}s {}",
                        tr(ko, "checked", "확인:"),
                        at.elapsed().as_secs(),
                        tr(ko, "ago", "초 전")
                    ),
                    None => String::new(),
                };
                if !status.live_titles.is_empty() {
                    text.push_str(&format!("  | LIVE: {}", status.live_titles.join(", ")));
                }
                if !status.upcoming_titles.is_empty() {
                    text.push_str(&format!(
                        "  | {}: {}",
                        tr(ko, "Upcoming", "예정"),
                        status.upcoming_titles.join(", ")
                    ));
                }
                ui.small(text);
                if let Some(error) = &status.last_error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            }
        }
        ui.separator();

        // Recordings.
        ui.horizontal(|ui| {
            ui.strong(tr(ko, "Recordings", "녹화"));
            if ui.small_button(tr(ko, "Clear finished", "완료 항목 지우기")).clicked() {
                watch.clear_finished_recordings();
            }
        });
        if watch.recordings.is_empty() {
            ui.weak(tr(ko, "Nothing recorded in this session.", "이번 세션에 녹화한 항목이 없습니다."));
        }
        for rec in watch.recordings.iter().rev() {
            ui.horizontal_wrapped(|ui| {
                let (label, color) = match &rec.state {
                    RecordingState::Recording => ("● REC", egui::Color32::from_rgb(220, 60, 60)),
                    RecordingState::Finished => (tr(ko, "Done", "완료"), egui::Color32::from_rgb(70, 170, 90)),
                    RecordingState::Stopped => (tr(ko, "Stopped", "중지됨"), ui.visuals().weak_text_color()),
                    RecordingState::Failed(_) => (tr(ko, "Failed", "실패"), ui.visuals().error_fg_color),
                };
                ui.colored_label(color, label);
                ui.strong(&rec.channel_name);
                ui.label(&rec.title);
                if rec.state == RecordingState::Recording
                    && ui.small_button(tr(ko, "Stop", "중지")).clicked()
                {
                    stop_recording = Some(rec.id);
                }
            });
            match &rec.state {
                RecordingState::Recording => {
                    let progress = rec.progress.lock().map(|p| p.clone()).unwrap_or_default();
                    if !progress.is_empty() {
                        ui.small(progress);
                    }
                }
                RecordingState::Failed(error) => {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                _ => {}
            }
        }
        ui.separator();

        ui.strong(tr(ko, "Log", "로그"));
        for line in watch.log.iter().rev().take(30) {
            ui.small(line);
        }
    });

    if let Some(id) = remove_channel {
        state.channel_watch.remove_channel(id);
    }
    if let Some(id) = stop_recording {
        state.channel_watch.stop_recording(id);
    }
    if dirty {
        state.channel_watch.mark_dirty();
    }
}

/// Compact strip shown above the main queue while recordings exist.
pub(super) fn render_recordings_strip(ui: &mut Ui, state: &mut AppState) {
    if state.channel_watch.recordings.is_empty() {
        return;
    }
    let ko = matches!(state.config.language.resolve(), Language::KoKr);
    let mut stop: Option<u64> = None;
    let mut open_tab = false;
    let mut clear = false;
    let watch = &state.channel_watch;
    let has_finished = watch.recordings.iter().any(|r| r.state != RecordingState::Recording);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.strong(format!(
                "{} ({})",
                tr(ko, "Live recordings", "라이브 녹화"),
                watch.active_recording_count()
            ));
            if ui.small_button(tr(ko, "Channel Watch", "채널 감시")).clicked() {
                open_tab = true;
            }
            if has_finished && ui.small_button(tr(ko, "Clear finished", "완료 항목 지우기")).clicked() {
                clear = true;
            }
        });
        const MAX_ROWS: usize = 4;
        for rec in watch.recordings.iter().rev().take(MAX_ROWS) {
            ui.horizontal(|ui| {
                let (label, color) = match &rec.state {
                    RecordingState::Recording => ("● REC", egui::Color32::from_rgb(220, 60, 60)),
                    RecordingState::Finished => (tr(ko, "Done", "완료"), egui::Color32::from_rgb(70, 170, 90)),
                    RecordingState::Stopped => (tr(ko, "Stopped", "중지됨"), ui.visuals().weak_text_color()),
                    RecordingState::Failed(_) => (tr(ko, "Failed", "실패"), ui.visuals().error_fg_color),
                };
                ui.colored_label(color, label);
                ui.strong(&rec.channel_name);
                ui.add(egui::Label::new(&rec.title).truncate());
                if rec.state == RecordingState::Recording {
                    if ui.small_button(tr(ko, "Stop", "중지")).clicked() {
                        stop = Some(rec.id);
                    }
                    let progress = rec.progress.lock().map(|p| p.clone()).unwrap_or_default();
                    if !progress.is_empty() {
                        ui.weak(progress);
                    }
                }
            });
        }
        if watch.recordings.len() > MAX_ROWS {
            ui.weak(format!("+{}", watch.recordings.len() - MAX_ROWS));
        }
    });
    if let Some(id) = stop {
        state.channel_watch.stop_recording(id);
    }
    if clear {
        state.channel_watch.clear_finished_recordings();
    }
    if open_tab {
        state.active_tab = crate::app::state::AppTab::ChannelWatch;
    }
}