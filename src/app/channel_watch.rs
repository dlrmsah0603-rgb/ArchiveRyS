//! Channel live watcher: periodically probes YouTube channels for live or
//! upcoming streams and records live ones with independent yt-dlp processes.
//! It deliberately bypasses the serial download queue so that several streams
//! can be recorded concurrently for hours without blocking normal downloads.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::infrastructure::{
    ToolPaths, resolve_output_dir, run_tracked_command_output, spawn_tracked_child,
};

const MAX_RECORDED_IDS: usize = 2000;
const MAX_LOG_LINES: usize = 200;
const FAST_POLL_SECS: u64 = 15;
const UPCOMING_WINDOW_SECS: i64 = 10 * 60;
const RECORD_ATTEMPTS: u32 = 3;
const RECORD_RETRY_DELAY: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct WatchedChannel {
    pub id: u64,
    pub url: String,
    pub name: String,
    pub enabled: bool,
    /// "best" | "1080" | "720" | "audio"
    pub quality: String,
    pub live_from_start: bool,
    pub use_cookies: bool,
    /// Empty means the application's download directory.
    pub output_dir: String,
}

#[derive(Default, Serialize, Deserialize)]
struct SavedWatch {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    interval_secs: u64,
    #[serde(default)]
    max_concurrent: usize,
    #[serde(default)]
    channels: Vec<WatchedChannel>,
    #[serde(default)]
    recorded: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LiveStatus {
    Live,
    Upcoming,
}

#[derive(Clone, Debug)]
pub(crate) struct LiveEntry {
    pub id: String,
    pub title: String,
    pub status: LiveStatus,
    pub release_timestamp: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RecordingState {
    Recording,
    Finished,
    Failed(String),
    Stopped,
}

pub(crate) struct Recording {
    pub id: u64,
    pub channel_id: u64,
    pub channel_name: String,
    pub video_id: String,
    pub title: String,
    pub state: RecordingState,
    pub progress: Arc<Mutex<String>>,
    cancel: Arc<AtomicBool>,
}

#[derive(Default, Clone)]
pub(crate) struct ChannelStatus {
    pub last_checked: Option<Instant>,
    pub last_error: Option<String>,
    pub live_titles: Vec<String>,
    pub upcoming_titles: Vec<String>,
}

enum WatchEvent {
    Probe {
        channel_id: u64,
        result: Result<Vec<LiveEntry>, String>,
    },
    RecordingEnded {
        recording_id: u64,
        result: Result<(), String>,
    },
}

pub(crate) struct ChannelWatchState {
    pub channels: Vec<WatchedChannel>,
    pub enabled: bool,
    pub interval_secs: u64,
    pub max_concurrent: usize,
    pub recordings: Vec<Recording>,
    pub statuses: HashMap<u64, ChannelStatus>,
    pub log: VecDeque<String>,
    // Add-channel form.
    pub input_url: String,
    pub input_quality: String,
    pub input_live_from_start: bool,
    pub input_output_dir: String,
    recorded: VecDeque<String>,
    recorded_set: HashSet<String>,
    tx: Sender<WatchEvent>,
    rx: Receiver<WatchEvent>,
    next_id: u64,
    last_poll: Option<Instant>,
    probes_in_flight: HashSet<u64>,
    fast_until: Option<Instant>,
    dirty: bool,
    store_path: PathBuf,
    default_dir: String,
}

fn store_path() -> PathBuf {
    crate::infrastructure::runtime_config_file_path()
        .parent()
        .map(|dir| dir.join("channel_watch.json"))
        .unwrap_or_else(|| PathBuf::from("channel_watch.json"))
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Normalizes any channel URL (`@handle`, `/channel/UC..`, `/videos`, `/live`)
/// to its `/streams` tab.
pub(crate) fn channel_streams_url(url: &str) -> String {
    let (base, suffix) = split_channel_url(url);
    let _ = suffix;
    format!("{base}/streams")
}

fn channel_live_url(url: &str) -> String {
    let (base, _) = split_channel_url(url);
    format!("{base}/live")
}

fn split_channel_url(url: &str) -> (String, &'static str) {
    let mut base = url.trim().trim_end_matches('/').to_owned();
    for tab in [
        "/streams", "/live", "/videos", "/featured", "/shorts", "/playlists", "/community",
        "/membership", "/about",
    ] {
        if let Some(stripped) = base.strip_suffix(tab) {
            base = stripped.trim_end_matches('/').to_owned();
            break;
        }
    }
    (base, "")
}

pub(crate) fn is_probable_channel_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://"))
        && (lower.contains("youtube.com/@")
            || lower.contains("youtube.com/channel/")
            || lower.contains("youtube.com/c/")
            || lower.contains("youtube.com/user/"))
}

fn default_channel_name(url: &str) -> String {
    let (base, _) = split_channel_url(url);
    base.rsplit('/').next().unwrap_or("channel").to_owned()
}

fn format_selector(quality: &str) -> &'static str {
    match quality {
        "1080" => "bv*[height<=1080]+ba/b[height<=1080]/b",
        "720" => "bv*[height<=720]+ba/b[height<=720]/b",
        "audio" => "ba/b",
        _ => "bv*+ba/b",
    }
}

impl ChannelWatchState {
    pub(crate) fn load() -> Self {
        let (tx, rx) = mpsc::channel();
        let path = store_path();
        let saved: SavedWatch = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let next_id = saved.channels.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        let recorded: VecDeque<String> = saved.recorded.into_iter().collect();
        let recorded_set = recorded.iter().cloned().collect();
        Self {
            channels: saved.channels,
            enabled: saved.enabled,
            interval_secs: if saved.interval_secs == 0 { 60 } else { saved.interval_secs.clamp(10, 3600) },
            max_concurrent: if saved.max_concurrent == 0 { 3 } else { saved.max_concurrent.clamp(1, 16) },
            recordings: Vec::new(),
            statuses: HashMap::new(),
            log: VecDeque::new(),
            input_url: String::new(),
            input_quality: "best".to_owned(),
            input_live_from_start: false,
            input_output_dir: String::new(),
            recorded,
            recorded_set,
            tx,
            rx,
            next_id,
            last_poll: None,
            probes_in_flight: HashSet::new(),
            fast_until: None,
            dirty: false,
            store_path: path,
            default_dir: String::new(),
        }
    }

    pub(crate) fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    fn save(&mut self) {
        self.dirty = false;
        let saved = SavedWatch {
            enabled: self.enabled,
            interval_secs: self.interval_secs,
            max_concurrent: self.max_concurrent,
            channels: self.channels.clone(),
            recorded: self.recorded.iter().cloned().collect(),
        };
        let Ok(text) = serde_json::to_string_pretty(&saved) else { return };
        if let Some(parent) = self.store_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = self.store_path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &self.store_path);
        }
    }

    pub(crate) fn push_log(&mut self, line: impl Into<String>) {
        if self.log.len() >= MAX_LOG_LINES {
            self.log.pop_front();
        }
        self.log.push_back(line.into());
    }

    pub(crate) fn add_channel_from_input(&mut self, default_use_cookies: bool) -> Result<(), String> {
        let url = self.input_url.trim().to_owned();
        if !is_probable_channel_url(&url) {
            return Err("Enter a YouTube channel URL such as https://www.youtube.com/@IRyS/".to_owned());
        }
        let (base, _) = split_channel_url(&url);
        if self.channels.iter().any(|c| split_channel_url(&c.url).0.eq_ignore_ascii_case(&base)) {
            return Err("This channel is already being watched.".to_owned());
        }
        let id = self.next_id;
        self.next_id += 1;
        self.channels.push(WatchedChannel {
            id,
            name: default_channel_name(&url),
            url: base,
            enabled: true,
            quality: self.input_quality.clone(),
            live_from_start: self.input_live_from_start,
            use_cookies: default_use_cookies,
            output_dir: self.input_output_dir.trim().to_owned(),
        });
        self.input_url.clear();
        self.dirty = true;
        // Probe the new channel right away.
        self.last_poll = None;
        Ok(())
    }

    pub(crate) fn remove_channel(&mut self, channel_id: u64) {
        self.channels.retain(|c| c.id != channel_id);
        self.statuses.remove(&channel_id);
        self.dirty = true;
    }

    pub(crate) fn stop_recording(&mut self, recording_id: u64) {
        if let Some(rec) = self.recordings.iter().find(|r| r.id == recording_id) {
            rec.cancel.store(true, Ordering::Release);
        }
    }

    pub(crate) fn clear_finished_recordings(&mut self) {
        self.recordings.retain(|r| r.state == RecordingState::Recording);
    }

    pub(crate) fn active_recording_count(&self) -> usize {
        self.recordings.iter().filter(|r| r.state == RecordingState::Recording).count()
    }

    /// True when the watcher needs periodic wake-ups even without user input.
    pub(crate) fn needs_wakeup(&self) -> bool {
        (self.enabled && self.channels.iter().any(|c| c.enabled)) || self.active_recording_count() > 0
    }

    pub(crate) fn current_interval(&self) -> Duration {
        if self.fast_until.is_some_and(|until| Instant::now() < until) {
            Duration::from_secs(self.interval_secs.min(FAST_POLL_SECS))
        } else {
            Duration::from_secs(self.interval_secs)
        }
    }

    /// Cancels all recordings; called when the application exits.
    pub(crate) fn shutdown(&mut self) {
        if self.dirty {
            self.save();
        }
        for rec in &self.recordings {
            rec.cancel.store(true, Ordering::Release);
        }
    }

    /// Called once per UI frame.
    pub(crate) fn tick(&mut self, tool_paths: &ToolPaths, ko: bool, default_dir: &str) {
        if self.default_dir != default_dir {
            self.default_dir = default_dir.to_owned();
        }
        while let Ok(event) = self.rx.try_recv() {
            match event {
                WatchEvent::Probe { channel_id, result } => self.handle_probe(channel_id, result, tool_paths, ko),
                WatchEvent::RecordingEnded { recording_id, result } => self.handle_recording_end(recording_id, result, ko),
            }
        }

        if self.enabled {
            let due = match self.last_poll {
                None => true,
                Some(last) => last.elapsed() >= self.current_interval(),
            };
            if due && self.tool_ready(tool_paths) {
                self.last_poll = Some(Instant::now());
                let channels: Vec<WatchedChannel> =
                    self.channels.iter().filter(|c| c.enabled).cloned().collect();
                for channel in channels {
                    if self.probes_in_flight.insert(channel.id) {
                        self.spawn_probe(channel, tool_paths.clone());
                    }
                }
            }
        }

        if self.dirty {
            self.save();
        }
    }

    fn tool_ready(&mut self, tool_paths: &ToolPaths) -> bool {
        match tool_paths.validate_yt_dlp_available() {
            Ok(_) => true,
            Err(error) => {
                // Avoid log spam: only record when the message changes.
                if self.log.back().map(String::as_str) != Some(error.as_str()) {
                    self.push_log(error);
                }
                false
            }
        }
    }

    fn spawn_probe(&self, channel: WatchedChannel, tool_paths: ToolPaths) {
        let tx = self.tx.clone();
        let _ = thread::Builder::new().name("channel-watch-probe".into()).spawn(move || {
            let result = probe_channel(&tool_paths, &channel);
            let _ = tx.send(WatchEvent::Probe { channel_id: channel.id, result });
        });
    }

    fn handle_probe(
        &mut self,
        channel_id: u64,
        result: Result<Vec<LiveEntry>, String>,
        tool_paths: &ToolPaths,
        ko: bool,
    ) {
        self.probes_in_flight.remove(&channel_id);
        let Some(channel) = self.channels.iter().find(|c| c.id == channel_id).cloned() else {
            return;
        };
        let status = self.statuses.entry(channel_id).or_default();
        status.last_checked = Some(Instant::now());
        let entries = match result {
            Ok(entries) => {
                status.last_error = None;
                entries
            }
            Err(error) => {
                if status.last_error.as_deref() != Some(error.as_str()) {
                    status.last_error = Some(error.clone());
                    let line = format!("[{}] {}", channel.name, error);
                    self.push_log(line);
                }
                return;
            }
        };
        status.live_titles = entries.iter().filter(|e| e.status == LiveStatus::Live).map(|e| e.title.clone()).collect();
        status.upcoming_titles = entries.iter().filter(|e| e.status == LiveStatus::Upcoming).map(|e| e.title.clone()).collect();

        let now = unix_now();
        for entry in &entries {
            match entry.status {
                LiveStatus::Upcoming => {
                    if entry.release_timestamp.is_none_or(|ts| ts - now <= UPCOMING_WINDOW_SECS) {
                        self.fast_until = Some(Instant::now() + Duration::from_secs(90));
                    }
                }
                LiveStatus::Live => {
                    if self.recorded_set.contains(&entry.id)
                        || self.recordings.iter().any(|r| r.video_id == entry.id && r.state == RecordingState::Recording)
                    {
                        continue;
                    }
                    if self.active_recording_count() >= self.max_concurrent {
                        continue; // retried on the next probe
                    }
                    self.start_recording(&channel, entry, tool_paths, ko);
                }
            }
        }
    }

    fn remember_recorded(&mut self, video_id: &str) {
        if self.recorded_set.insert(video_id.to_owned()) {
            self.recorded.push_back(video_id.to_owned());
            while self.recorded.len() > MAX_RECORDED_IDS {
                if let Some(old) = self.recorded.pop_front() {
                    self.recorded_set.remove(&old);
                }
            }
            self.dirty = true;
        }
    }

    fn start_recording(&mut self, channel: &WatchedChannel, entry: &LiveEntry, tool_paths: &ToolPaths, ko: bool) {
        let dir_text = if channel.output_dir.trim().is_empty() {
            self.default_dir.clone()
        } else {
            channel.output_dir.clone()
        };
        let output_dir = match resolve_output_dir(&dir_text) {
            Ok(dir) => dir,
            Err(error) => {
                self.push_log(format!("[{}] {error}", channel.name));
                return;
            }
        };
        self.remember_recorded(&entry.id);
        let recording_id = self.next_id;
        self.next_id += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new(String::new()));
        self.recordings.push(Recording {
            id: recording_id,
            channel_id: channel.id,
            channel_name: channel.name.clone(),
            video_id: entry.id.clone(),
            title: entry.title.clone(),
            state: RecordingState::Recording,
            progress: progress.clone(),
            cancel: cancel.clone(),
        });
        self.push_log(format!("[{}] recording started: {}", channel.name, entry.title));
        notify(
            if ko { "라이브 녹화 시작" } else { "Live recording started" },
            &channel.name,
            &entry.title,
        );

        let url = format!("https://www.youtube.com/watch?v={}", entry.id);
        let tool_paths = tool_paths.clone();
        let channel = channel.clone();
        let tx = self.tx.clone();
        let _ = thread::Builder::new().name("channel-watch-record".into()).spawn(move || {
            let result = record_stream(&tool_paths, &channel, &url, &output_dir, &cancel, &progress);
            let _ = tx.send(WatchEvent::RecordingEnded { recording_id, result });
        });
    }

    fn handle_recording_end(&mut self, recording_id: u64, result: Result<(), String>, ko: bool) {
        let Some(index) = self.recordings.iter().position(|r| r.id == recording_id) else {
            return;
        };
        let cancelled = self.recordings[index].cancel.load(Ordering::Acquire);
        let (name, title) = (self.recordings[index].channel_name.clone(), self.recordings[index].title.clone());
        match result {
            Ok(()) => {
                self.recordings[index].state = RecordingState::Finished;
                self.push_log(format!("[{name}] recording finished: {title}"));
                notify(if ko { "라이브 녹화 완료" } else { "Live recording finished" }, &name, &title);
            }
            Err(_) if cancelled => {
                self.recordings[index].state = RecordingState::Stopped;
                self.push_log(format!("[{name}] recording stopped: {title}"));
            }
            Err(error) => {
                self.recordings[index].state = RecordingState::Failed(error.clone());
                self.push_log(format!("[{name}] recording failed: {title}: {error}"));
                notify(if ko { "라이브 녹화 실패" } else { "Live recording failed" }, &title, &error);
            }
        }
    }
}

fn notify(title: &str, line_1: &str, line_2: &str) {
    let (title, line_1, line_2) = (title.to_owned(), line_1.to_owned(), line_2.chars().take(180).collect::<String>());
    let _ = thread::Builder::new().name("channel-watch-toast".into()).spawn(move || {
        let _ = crate::infrastructure::channel_watch_notify::send_channel_watch_toast(&title, &line_1, &line_2);
    });
}

fn parse_entries(stdout: &[u8], out: &mut Vec<LiveEntry>) {
    for line in String::from_utf8_lossy(stdout).lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line.trim()) else { continue };
        let Some(id) = value.get("id").and_then(|v| v.as_str()) else { continue };
        let status = match value.get("live_status").and_then(|v| v.as_str()) {
            Some("is_live") => LiveStatus::Live,
            Some("is_upcoming") => LiveStatus::Upcoming,
            Some(_) => continue,
            None => {
                if value.get("is_live").and_then(|v| v.as_bool()) == Some(true) {
                    LiveStatus::Live
                } else {
                    continue;
                }
            }
        };
        if out.iter().any(|e| e.id == id) {
            continue;
        }
        out.push(LiveEntry {
            id: id.to_owned(),
            title: value.get("title").and_then(|v| v.as_str()).unwrap_or(id).to_owned(),
            status,
            release_timestamp: value.get("release_timestamp").and_then(|v| v.as_i64()),
        });
    }
}

fn probe_channel(tool_paths: &ToolPaths, channel: &WatchedChannel) -> Result<Vec<LiveEntry>, String> {
    let mut entries = Vec::new();

    // 1) /streams tab: live and upcoming broadcasts (flat, cheap).
    let streams_url = channel_streams_url(&channel.url);
    let mut command = tool_paths.prepare_channel_watch_probe_command(&streams_url, channel.use_cookies, true)?;
    let output = run_tracked_command_output(&mut command, "channel-watch streams probe")
        .map_err(|e| format!("Could not run yt-dlp: {e}"))?;
    parse_entries(&output.stdout, &mut entries);
    let streams_error = (!output.status.success() && output.stdout.is_empty())
        .then(|| last_meaningful_line(&String::from_utf8_lossy(&output.stderr)));

    // 2) /live: redirects to the current live video when the channel is live.
    //    Failure ("not currently live") is the normal case and is ignored.
    let live_url = channel_live_url(&channel.url);
    if let Ok(mut command) = tool_paths.prepare_channel_watch_probe_command(&live_url, channel.use_cookies, false) {
        if let Ok(output) = run_tracked_command_output(&mut command, "channel-watch live probe") {
            parse_entries(&output.stdout, &mut entries);
        }
    }

    match streams_error {
        Some(error) if entries.is_empty() => Err(error),
        _ => Ok(entries),
    }
}

fn last_meaningful_line(text: &str) -> String {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("yt-dlp failed")
        .to_owned()
}

fn spawn_stream_reader<R: Read + Send + 'static>(
    stream: R,
    progress: Arc<Mutex<String>>,
    tail: Arc<Mutex<VecDeque<String>>>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        for line in BufReader::new(stream).split(b'\n').map_while(Result::ok) {
            let text = String::from_utf8_lossy(&line).trim().to_owned();
            if text.is_empty() {
                continue;
            }
            if text.starts_with("[download]") || text.starts_with("[Merger]") || text.starts_with("frame=") {
                *progress.lock().unwrap_or_else(|e| e.into_inner()) = text.clone();
            }
            let mut tail = tail.lock().unwrap_or_else(|e| e.into_inner());
            if tail.len() >= 20 {
                tail.pop_front();
            }
            tail.push_back(text);
        }
    })
}

fn stop_child(child: &mut Child) {
    #[cfg(windows)]
    crate::infrastructure::terminate_process_tree(child.id());
    let _ = child.kill();
}

fn record_stream(
    tool_paths: &ToolPaths,
    channel: &WatchedChannel,
    url: &str,
    output_dir: &std::path::Path,
    cancel: &Arc<AtomicBool>,
    progress: &Arc<Mutex<String>>,
) -> Result<(), String> {
    let mut last_error = String::new();
    for attempt in 1..=RECORD_ATTEMPTS {
        if cancel.load(Ordering::Acquire) {
            return Err("cancelled".to_owned());
        }
        let mut command = tool_paths.prepare_channel_watch_record_command(
            url,
            channel.use_cookies,
            format_selector(&channel.quality),
            channel.live_from_start,
            output_dir,
        )?;
        let (mut child, mut tracked) = spawn_tracked_child(&mut command, "channel-watch record")
            .map_err(|e| format!("Could not start yt-dlp: {e}"))?;
        let tail = Arc::new(Mutex::new(VecDeque::new()));
        let readers: Vec<_> = [
            child.stdout.take().map(|s| spawn_stream_reader(s, progress.clone(), tail.clone())),
            child.stderr.take().map(|s| spawn_stream_reader(s, progress.clone(), tail.clone())),
        ]
        .into_iter()
        .flatten()
        .collect();

        let status = loop {
            if cancel.load(Ordering::Acquire) {
                stop_child(&mut child);
                let _ = child.wait();
                tracked.finish();
                for reader in readers {
                    let _ = reader.join();
                }
                return Err("cancelled".to_owned());
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => thread::sleep(Duration::from_millis(500)),
                Err(error) => {
                    stop_child(&mut child);
                    tracked.finish();
                    return Err(format!("Could not wait for yt-dlp: {error}"));
                }
            }
        };
        tracked.finish();
        for reader in readers {
            let _ = reader.join();
        }
        if status.success() {
            return Ok(());
        }
        last_error = tail
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .rev()
            .find(|line| line.contains("ERROR"))
            .cloned()
            .unwrap_or_else(|| format!("yt-dlp exited with {status}"));
        if attempt < RECORD_ATTEMPTS {
            // Interruptible retry delay; yt-dlp resumes fragments on rerun.
            let deadline = Instant::now() + RECORD_RETRY_DELAY;
            while Instant::now() < deadline {
                if cancel.load(Ordering::Acquire) {
                    return Err("cancelled".to_owned());
                }
                thread::sleep(Duration::from_millis(250));
            }
        }
    }
    Err(last_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_channel_urls() {
        assert_eq!(channel_streams_url("https://www.youtube.com/@IRyS/"), "https://www.youtube.com/@IRyS/streams");
        assert_eq!(channel_streams_url("https://www.youtube.com/@IRyS/videos"), "https://www.youtube.com/@IRyS/streams");
        assert_eq!(channel_live_url("https://www.youtube.com/@IRyS/streams"), "https://www.youtube.com/@IRyS/live");
        assert!(is_probable_channel_url("https://www.youtube.com/@IRyS/"));
        assert!(!is_probable_channel_url("https://www.youtube.com/watch?v=abc"));
    }

    #[test]
    fn parses_live_entries() {
        let json = br#"{"id":"a","title":"A","live_status":"is_live"}
{"id":"b","title":"B","live_status":"is_upcoming","release_timestamp":123}
{"id":"c","title":"C","live_status":"was_live"}
{"id":"d","title":"D","is_live":true}"#;
        let mut out = Vec::new();
        parse_entries(json, &mut out);
        assert_eq!(out.len(), 3);
        assert_eq!(out[1].status, LiveStatus::Upcoming);
        assert_eq!(out[1].release_timestamp, Some(123));
    }
}
