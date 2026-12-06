//! Windows toast for channel-watch events (live detected / recording ended).

#[cfg(target_os = "windows")]
pub fn send_channel_watch_toast(title: &str, line_1: &str, line_2: &str) -> Result<(), String> {
    use super::app_identity;
    use win32_notif::{
        NotificationBuilder, ToastsNotifier,
        notification::visual::{Text, text::HintStyle},
    };
    use std::time::{SystemTime, UNIX_EPOCH};

    app_identity::ensure_windows_app_identity()?;
    let notifier = ToastsNotifier::new(Some(app_identity::APP_AUMID))
        .map_err(|error| format!("Could not create Windows Toast notifier: {error}"))?;
    let sequence = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as u32)
        .unwrap_or(1);
    let notification = NotificationBuilder::new()
        .visual(Text::create(0, title).with_style(HintStyle::Title))
        .visual(Text::create(1, line_1))
        .visual(Text::create(2, line_2))
        .build(sequence, &notifier, "channel-watch", "yt-dlp-gui")
        .map_err(|error| format!("Could not create Windows Toast content: {error}"))?;
    notification
        .show()
        .map_err(|error| format!("Could not send Windows Toast: {error}"))
}

#[cfg(not(target_os = "windows"))]
pub fn send_channel_watch_toast(_title: &str, _line_1: &str, _line_2: &str) -> Result<(), String> {
    Err("Windows Toast is only supported on Windows.".to_owned())
}
