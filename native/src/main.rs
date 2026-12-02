mod network;
mod onboarding;
mod panels;
mod terminal;
mod theme;

#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    env,
    path::PathBuf,
    sync::mpsc::{Receiver, Sender},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use eframe::egui;
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use network::{
    ATTACHMENT_LIMIT, ATTACHMENT_TOTAL_BYTES, ApiAction, ApiRequest, AttachmentSelection,
    CommandMessage, EventMessage,
};
use onboarding::{OnboardingAction, OnboardingState};
use panels::{Page, Panels};
use serde_json::{Value, json};

const MODES: [(&str, &str); 4] = [
    ("agent", "Agent"),
    ("chat", "Chat"),
    ("research", "Research"),
    ("code", "Code"),
];

fn attachment_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

#[derive(Clone)]
struct ChatMessage {
    role: String,
    text: String,
    details: Value,
}

impl ChatMessage {
    fn now(role: &str, text: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            text: text.into(),
            details: json!({"timestamp": local_timestamp()}),
        }
    }
}

#[cfg(windows)]
fn local_timestamp() -> String {
    #[repr(C)]
    #[derive(Default)]
    struct LocalTime {
        year: u16,
        month: u16,
        weekday: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        millisecond: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(time: *mut LocalTime);
    }
    let mut time = LocalTime::default();
    // GetLocalTime writes a SYSTEMTIME value into this correctly sized structure.
    unsafe { GetLocalTime(&mut time) };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        time.year, time.month, time.day, time.hour, time.minute, time.second
    )
}

#[cfg(not(windows))]
fn local_timestamp() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!(
        "{:02}:{:02}:{:02} UTC",
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60
    )
}

fn nonnegative_number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .filter(|number| number.is_finite() && *number >= 0.0)
}

fn provider_name(profile: &Value) -> &str {
    profile["provider"]
        .as_str()
        .or(profile["label"].as_str())
        .or(profile["id"].as_str())
        .unwrap_or("默认供应商")
}

fn model_name(profile: &Value) -> &str {
    [&profile["model"], &profile["label"], &profile["id"]]
        .into_iter()
        .filter_map(Value::as_str)
        .find(|name| !name.trim().is_empty())
        .unwrap_or("选择模型")
}

fn matches_session_filter(item: &Value, archived: bool, lowercase_query: &str) -> bool {
    item["archived"].as_bool().unwrap_or(false) == archived
        && (lowercase_query.is_empty()
            || item["title"]
                .as_str()
                .unwrap_or("新对话")
                .to_lowercase()
                .contains(lowercase_query))
}

fn local_timestamp_seconds(value: &str) -> Option<i64> {
    let (date, time) = value.split_once('T')?;
    let mut date_parts = date.split('-').map(|part| part.parse::<i64>().ok());
    let year = date_parts.next()??;
    let month = date_parts.next()??;
    let day = date_parts.next()??;
    let mut time_parts = time
        .split(':')
        .map(|part| part.get(..2).unwrap_or(part).parse::<i64>().ok());
    let hour = time_parts.next()??;
    let minute = time_parts.next()??;
    let second = time_parts.next()??;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.rem_euclid(4) == 0
            && (year.rem_euclid(100) != 0 || year.rem_euclid(400) == 0) =>
        {
            29
        }
        2 => 28,
        _ => 0,
    };
    if year < 1
        || !(1..=12).contains(&month)
        || !(1..=days_in_month).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }

    // Convert a local calendar date to a timezone-independent linear value;
    // session timestamps are stored as local, timezone-naive ISO strings.
    let adjusted_year = year - i64::from(month <= 2);
    let era = adjusted_year.div_euclid(400);
    let year_of_era = adjusted_year - era * 400;
    let shifted_month = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

fn session_recency_label(updated: &str, now: &str) -> Option<String> {
    let age = local_timestamp_seconds(now)?
        .saturating_sub(local_timestamp_seconds(updated)?)
        .max(0);
    Some(if age < 60 {
        "刚刚".into()
    } else if age < 3_600 {
        format!("{}分", age / 60)
    } else if age < 86_400 {
        format!("{}时", age / 3_600)
    } else if age < 30 * 86_400 {
        format!("{}天", age / 86_400)
    } else if age < 365 * 86_400 {
        format!("{}月", age / (30 * 86_400))
    } else {
        format!("{}年", age / (365 * 86_400))
    })
}

fn render_message_details(ui: &mut egui::Ui, role: &str, details: &Value, streaming: bool) {
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let timestamp = details["timestamp"].as_str();
        let label = if matches!(role, "user" | "supplement") {
            "发送"
        } else if streaming {
            "开始回复"
        } else {
            "回复"
        };
        let time = timestamp.and_then(|stamp| {
            let clock = stamp
                .split_once('T')
                .or_else(|| stamp.split_once(' '))
                .map_or(stamp, |(_, clock)| clock);
            clock.get(..8)
        });
        ui.label(
            egui::RichText::new(time.map_or_else(|| "时间未记录".into(), |time| format!("{label} {time}")))
                .size(11.0)
                .color(theme::MUTED),
        )
        .on_hover_text(timestamp.unwrap_or("此历史消息没有记录时间"));
        if !matches!(role, "user" | "supplement" | "notice" | "thinking") {
            if let Some(elapsed) = nonnegative_number(&details["elapsed_seconds"]) {
                ui.label(egui::RichText::new("·").size(11.0).color(theme::MUTED));
                ui.label(
                    egui::RichText::new(format!("耗时 {elapsed:.1}s"))
                        .size(11.0)
                        .color(theme::MUTED),
                )
                .on_hover_text(
                    "本次请求从提交到完成的耗时，包含模型等待、工具和审批时间；恢复任务单独计时",
                );
            }
            let rate = nonnegative_number(&details["usage"]["rate"]);
            ui.label(egui::RichText::new("·").size(11.0).color(theme::MUTED));
            ui.label(
                egui::RichText::new(match rate {
                    Some(rate) => format!("{rate:.1} tok/s"),
                    None if streaming => "速率：统计中".into(),
                    None => "速率：未提供".into(),
                })
                .size(11.0)
                .color(theme::MUTED),
            )
            .on_hover_text(
                "最近一次已完成模型调用的输出 token 数 ÷ 调用耗时（含首段等待）；由后端统计，不使用字符数估算",
            );
        }
    });
}

fn render_chat_bubble(
    ui: &mut egui::Ui,
    cache: &mut CommonMarkCache,
    message: &ChatMessage,
    streaming: bool,
) {
    let role = message.role.as_str();
    let text = message.text.as_str();
    let from_user = matches!(role, "user" | "supplement");
    let available = (ui.available_width() - 8.0).max(1.0);
    let max_width = if from_user {
        (available * 0.82).min(640.0)
    } else {
        (available * 0.96).min(880.0)
    };
    let width = if from_user {
        let text_width = ui
            .painter()
            .layout(
                text.to_owned(),
                egui::FontId::proportional(14.0),
                ui.visuals().text_color(),
                (max_width - 32.0).max(1.0),
            )
            .size()
            .x;
        (text_width + 32.0).max(150.0).min(max_width)
    } else {
        max_width
    };
    let (fill, stroke) = if from_user {
        (theme::ACCENT_SOFT, theme::ACCENT_BORDER)
    } else if role == "partial" {
        (theme::WARNING_SOFT, theme::WARNING)
    } else if role == "notice" {
        (theme::SUBTLE, theme::BORDER)
    } else {
        (theme::SURFACE, theme::BORDER)
    };
    let role_color = if from_user {
        theme::ACCENT
    } else if role == "partial" {
        theme::WARNING
    } else {
        theme::MUTED
    };
    let layout = if from_user {
        egui::Layout::right_to_left(egui::Align::TOP)
    } else {
        egui::Layout::left_to_right(egui::Align::TOP)
    };
    ui.with_layout(layout, |ui| {
        // Allocate the bubble at the row's start edge before laying out its text.
        // A Frame directly in a right-to-left row otherwise spans the whole row.
        ui.allocate_ui_with_layout(
            egui::vec2(width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                egui::Frame::new()
                    .fill(fill)
                    .stroke(egui::Stroke::new(1.0, stroke))
                    .corner_radius(egui::CornerRadius::same(12))
                    .inner_margin(egui::Margin::symmetric(15, 11))
                    .show(ui, |ui| {
                        // Keep text in reading order even inside a right-aligned message row.
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            let content_width = (width - 32.0).max(1.0);
                            ui.set_width(content_width);
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                            ui.style_mut()
                                .text_styles
                                .insert(egui::TextStyle::Body, egui::FontId::proportional(14.0));
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(match role {
                                        "user" => "你",
                                        "supplement" => "你 · 补充指令",
                                        "thinking" => "思考过程",
                                        "partial" => "已停止 · 未完成",
                                        "notice" => "系统提示",
                                        _ if streaming => "Agent · 正在生成",
                                        _ => "Agent",
                                    })
                                    .size(12.0)
                                    .color(role_color)
                                    .strong(),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add(
                                                theme::quiet_button(
                                                    egui::RichText::new("复制")
                                                        .small()
                                                        .color(theme::MUTED),
                                                )
                                                .small(),
                                            )
                                            .on_hover_text("复制这条消息的原文")
                                            .clicked()
                                        {
                                            ui.ctx().copy_text(text.to_owned());
                                        }
                                    },
                                );
                            });
                            ui.add_space(4.0);
                            if role == "assistant" {
                                // Keep CJK glyphs and Latin list markers on one font's baseline.
                                theme::use_chat_markdown_font(ui);
                                // Keep prose constrained to the bubble so paragraphs and list
                                // items wrap instead of becoming one clipped horizontal line.
                                ui.set_width(content_width);
                                ui.set_max_width(content_width);
                                ui.spacing_mut().item_spacing.y = 6.0;
                                CommonMarkViewer::new()
                                    .indentation_spaces(3)
                                    .extra_prose_line_height(4.0)
                                    .max_image_width(Some(content_width as usize))
                                    .show(ui, cache, text);
                            } else if matches!(role, "thinking" | "partial") {
                                egui::CollapsingHeader::new(if role == "thinking" {
                                    "查看思考过程"
                                } else {
                                    "查看部分回复"
                                })
                                .default_open(false)
                                .show(ui, |ui| {
                                    ui.add(egui::Label::new(text).wrap().selectable(true));
                                });
                            } else {
                                ui.add(egui::Label::new(text).wrap().selectable(true));
                            }
                            render_message_details(ui, role, &message.details, streaming);
                        });
                    });
            },
        );
    });
    ui.add_space(12.0);
}

struct NativeWorkbench {
    command_tx: Sender<CommandMessage>,
    event_rx: Receiver<EventMessage>,
    panels: Panels,
    ui_scale: f32,
    default_mode: String,
    onboarding_done: bool,
    onboarding: OnboardingState,
    mode_prompts: HashMap<String, String>,
    mode_prompt_disabled: HashSet<String>,
    prompt_viewer_open: bool,
    markdown_cache: CommonMarkCache,
    mode: String,
    profile: String,
    profiles: Vec<Value>,
    sessions: Vec<Value>,
    projects: Value,
    workspace_path: String,
    project_switching: bool,
    archive_loading: bool,
    archived_view: bool,
    session_filter: String,
    approval_mode: String,
    session: Option<String>,
    messages: Vec<ChatMessage>,
    prompt: String,
    attachment_upload: Option<u64>,
    attachment_sequence: u64,
    uploaded_sizes: HashMap<String, u64>,
    attachment_warning: String,
    stream: String,
    draft: String,
    interactions: Vec<Value>,
    edit_buffers: HashMap<String, String>,
    note_buffers: HashMap<String, String>,
    chosen_decisions: HashMap<String, Vec<Option<Value>>>,
    submitted_interactions: HashSet<String>,
    pending: Option<Value>,
    pending_loading: bool,
    pending_error: bool,
    busy: bool,
    status: String,
    error: String,
    last_state_refresh: Instant,
    turn_started: Instant,
    reply_started_at: Option<String>,
    continue_after_stop: Option<String>,
    stop_confirmed: bool,
    continue_waiting_for_pending: bool,
    supplement_sequence: u64,
    supplements: HashMap<String, String>,
    supplement_message_indices: HashMap<String, usize>,
}

impl NativeWorkbench {
    #[cfg(test)]
    fn new(
        command_tx: Sender<CommandMessage>,
        event_rx: Receiver<EventMessage>,
        ui_scale: f32,
    ) -> Self {
        Self::new_with_prefs(
            command_tx,
            event_rx,
            UiPreferences {
                scale: ui_scale,
                default_mode: "agent".to_owned(),
                onboarding_done: true,
                mode_prompt_disabled: Vec::new(),
            },
        )
    }

    fn new_with_prefs(
        command_tx: Sender<CommandMessage>,
        event_rx: Receiver<EventMessage>,
        prefs: UiPreferences,
    ) -> Self {
        let mode = normalize_mode(&prefs.default_mode).to_owned();
        let mut onboarding = OnboardingState::new(!prefs.onboarding_done, &mode);
        let _ = command_tx.send(CommandMessage::RefreshState { mode: mode.clone() });
        if onboarding.open {
            let id = onboarding.next_request_id();
            let _ = command_tx.send(CommandMessage::Api(ApiRequest {
                id,
                key: "onboarding_settings".into(),
                path: "/api/settings".into(),
                query: vec![],
                action: ApiAction::Get,
            }));
        }

        Self {
            command_tx,
            event_rx,
            panels: Panels::default(),
            ui_scale: prefs.scale,
            default_mode: mode.clone(),
            onboarding_done: prefs.onboarding_done,
            onboarding,
            mode_prompts: HashMap::new(),
            mode_prompt_disabled: prefs.mode_prompt_disabled.into_iter().collect(),
            prompt_viewer_open: false,
            markdown_cache: CommonMarkCache::default(),
            mode,
            profile: String::new(),
            profiles: Vec::new(),
            sessions: Vec::new(),
            projects: Value::Null,
            workspace_path: String::new(),
            project_switching: false,
            archive_loading: false,
            archived_view: false,
            session_filter: String::new(),
            approval_mode: "default".into(),
            session: None,
            messages: Vec::new(),
            prompt: String::new(),
            attachment_upload: None,
            attachment_sequence: 0,
            uploaded_sizes: HashMap::new(),
            attachment_warning: String::new(),
            stream: String::new(),
            draft: String::new(),
            interactions: Vec::new(),
            edit_buffers: HashMap::new(),
            note_buffers: HashMap::new(),
            chosen_decisions: HashMap::new(),
            submitted_interactions: HashSet::new(),
            pending: None,
            pending_loading: false,
            pending_error: false,
            busy: false,
            status: "正在连接项目服务…".to_owned(),
            error: String::new(),
            last_state_refresh: Instant::now(),
            turn_started: Instant::now(),
            reply_started_at: None,
            continue_after_stop: None,
            stop_confirmed: false,
            continue_waiting_for_pending: false,
            supplement_sequence: 0,
            supplements: HashMap::new(),
            supplement_message_indices: HashMap::new(),
        }
    }

    fn receive_events(&mut self) {
        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                EventMessage::Status(status) => self.status = status,
                EventMessage::Error(error) => {
                    self.error = error;
                    if self.workspace_path.is_empty() {
                        self.attachment_upload = None;
                    }
                    if self.pending_loading {
                        self.pending_loading = false;
                        self.pending_error = true;
                    }
                    if self.continue_waiting_for_pending {
                        self.continue_waiting_for_pending = false;
                        self.finish_stop_continuation(false);
                    }
                }
                EventMessage::State { mode, value } => {
                    if mode != self.mode || self.project_switching {
                        continue;
                    }
                    self.projects = value["projects"].clone();
                    self.workspace_path =
                        value["workspace_path"].as_str().unwrap_or_default().into();
                    self.profiles = value["profiles"].as_array().cloned().unwrap_or_default();
                    self.sessions = value["sessions"].as_array().cloned().unwrap_or_default();
                    if let Some(prompts) = value["mode_prompts"].as_object() {
                        for (k, v) in prompts {
                            if let Some(text) = v.as_str() {
                                self.mode_prompts.insert(k.clone(), text.to_owned());
                            }
                        }
                    }
                    if !self.profiles.iter().any(|item| item["id"] == self.profile) {
                        self.profile = self
                            .profiles
                            .first()
                            .and_then(|item| item["id"].as_str())
                            .unwrap_or_default()
                            .to_owned();
                    }
                    self.last_state_refresh = Instant::now();
                    if self.onboarding.open && self.onboarding.settings_snapshot.is_none() {
                        self.request_onboarding_settings();
                    }
                }
                EventMessage::Session { mode, id, value } => {
                    if mode != self.mode || self.session.as_deref() != Some(&id) {
                        continue;
                    }
                    self.messages = value
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(message_from_value)
                        .collect();
                }
                EventMessage::Pending { mode, id, value } => {
                    if mode == self.mode && self.session.as_deref() == Some(&id) {
                        self.pending_loading = false;
                        self.pending_error = false;
                        self.pending = (!value.is_null()).then_some(value);
                        if self.continue_waiting_for_pending {
                            self.continue_waiting_for_pending = false;
                            self.finish_stop_continuation(self.pending.is_none());
                        }
                    }
                }
                EventMessage::TurnConnected => self.status = "任务正在运行".to_owned(),
                EventMessage::TurnClosed => {
                    self.busy = false;
                    self.interactions.clear();
                    self.submitted_interactions.clear();
                    self.clear_interaction_buffers();
                    self.continue_waiting_for_pending = self.stop_confirmed
                        && self.continue_after_stop.is_some()
                        && self.session.is_some();
                    self.command_tx
                        .send(CommandMessage::RefreshState {
                            mode: self.mode.clone(),
                        })
                        .ok();
                    self.refresh_session_and_pending();
                    if !self.continue_waiting_for_pending {
                        self.finish_stop_continuation(false);
                    }
                }
                EventMessage::Turn(event) => self.apply_turn_event(event),
                EventMessage::AttachmentsUploaded { id, result } => {
                    if self.attachment_upload != Some(id) {
                        continue;
                    }
                    self.attachment_upload = None;
                    match result {
                        Ok(batch) => {
                            for (path, size) in batch.files {
                                if self.panels.attachments.len() >= ATTACHMENT_LIMIT {
                                    break;
                                }
                                self.uploaded_sizes.insert(path.clone(), size);
                                self.panels.attachments.push(path);
                            }
                            self.attachment_warning = batch.issues.join("\n");
                        }
                        Err(error) => self.attachment_warning = error,
                    }
                }
                EventMessage::ProjectChanged(value) => {
                    self.project_switching = false;
                    if !value.is_null() {
                        self.panels.reset_project();
                        self.sessions.clear();
                        self.projects = Value::Null;
                        self.workspace_path = value["path"].as_str().unwrap_or_default().into();
                        self.archived_view = false;
                        self.new_session();
                        self.status = "项目已切换；输入框中未发送的文字已保留".into();
                        self.command_tx
                            .send(CommandMessage::RefreshState {
                                mode: self.mode.clone(),
                            })
                            .ok();
                    }
                }
                EventMessage::ProjectFailed(error) => {
                    self.project_switching = false;
                    self.error = error;
                }
                EventMessage::ArchiveFailed(error) => {
                    self.archive_loading = false;
                    self.error = error;
                }
                EventMessage::SessionArchived { mode, id, archived } => {
                    self.archive_loading = false;
                    if mode == self.mode {
                        for item in &mut self.sessions {
                            if item["id"] == id {
                                item["archived"] = json!(archived);
                            }
                        }
                        self.status = if archived {
                            "会话已归档，历史内容完整保留"
                        } else {
                            "会话已恢复"
                        }
                        .into();
                        self.command_tx
                            .send(CommandMessage::RefreshState { mode })
                            .ok();
                    }
                }
                EventMessage::Api { id, key, result } => {
                    if key == "onboarding_settings" {
                        match result {
                            Ok(value) => {
                                self.onboarding.settings_snapshot = Some(value);
                                self.onboarding.error.clear();
                            }
                            Err(error) => {
                                self.onboarding.error = error;
                            }
                        }
                    } else if key == "onboarding_save" {
                        self.onboarding.saving = false;
                        match result {
                            Ok(saved) => {
                                self.onboarding.api_key.clear();
                                self.onboarding.settings_snapshot = Some(saved);
                                self.onboarding.open = false;
                                self.onboarding_done = true;
                                self.default_mode =
                                    normalize_mode(&self.onboarding.preferred_mode).to_owned();
                                let _ = self.save_current_ui_preferences();
                                let target_mode = self.default_mode.clone();
                                self.set_mode(&target_mode);
                                if let Some(profile_id) = self.onboarding.target_profile_id.take() {
                                    self.profile = profile_id;
                                }
                                self.command_tx
                                    .send(CommandMessage::RefreshState {
                                        mode: self.mode.clone(),
                                    })
                                    .ok();
                                self.status = "已完成初始配置，欢迎使用 Astro Agent".to_owned();
                            }
                            Err(error) => {
                                self.onboarding.error = error;
                                self.request_onboarding_settings();
                            }
                        }
                    } else if self.panels.receive(id, key, result, &self.command_tx) {
                        self.command_tx
                            .send(CommandMessage::RefreshState {
                                mode: self.mode.clone(),
                            })
                            .ok();
                    }
                }
                EventMessage::SshWs { tab_id, event } => {
                    self.panels
                        .ssh
                        .handle_ws_event(&tab_id, &event, &self.command_tx);
                }
                EventMessage::SshWsClosed { tab_id, error } => {
                    self.panels.ssh.handle_ws_closed(&tab_id, error);
                }
                EventMessage::SshKeyPicked(picked) => {
                    if let Some(path) = picked {
                        self.panels.ssh.profile_draft.key_path = path;
                    }
                }
            }
        }
    }

    fn apply_turn_event(&mut self, event: Value) {
        match event["kind"].as_str().unwrap_or_default() {
            "session" => {
                self.session = event["id"].as_str().map(str::to_owned);
                self.supplements.clear();
                self.supplement_message_indices.clear();
                self.status = "任务已提交".to_owned();
            }
            "delta" => {
                let text = event["text"].as_str().unwrap_or_default();
                if !text.is_empty() && self.reply_started_at.is_none() {
                    self.reply_started_at = Some(local_timestamp());
                }
                self.stream.push_str(text);
            }
            "draft" => self
                .draft
                .push_str(event["text"].as_str().unwrap_or_default()),
            "approval" | "question" => {
                if !self
                    .interactions
                    .iter()
                    .any(|item| item["id"] == event["id"])
                {
                    self.interactions.push(event.clone());
                }
                self.status = if event["type"] == "approval" {
                    "等待操作审批".to_owned()
                } else {
                    "等待补充回答".to_owned()
                };
            }
            "decision_error" => {
                self.error = event["text"].as_str().unwrap_or_default().to_owned();
                if let Some(id) = event["id"].as_str() {
                    self.submitted_interactions.remove(id);
                    self.chosen_decisions.remove(id);
                    self.edit_buffers.remove(id);
                    self.note_buffers.remove(id);
                    let prefix = format!("{id}:");
                    self.edit_buffers.retain(|key, _| !key.starts_with(&prefix));
                    self.note_buffers.retain(|key, _| !key.starts_with(&prefix));
                }
            }
            "decision_saved" => self.status = "审批已保存，等待任务继续".to_owned(),
            "decision_invalidated" => {
                self.status = event["text"].as_str().unwrap_or("旧审批已失效").to_owned();
                self.interactions.clear();
                self.submitted_interactions.clear();
                self.clear_interaction_buffers();
            }
            "stop_requested" => {
                self.status = event["text"].as_str().unwrap_or("正在停止…").to_owned();
            }
            "stopped" => {
                self.stop_confirmed = true;
                self.status = event["text"].as_str().unwrap_or("本轮已停止").to_owned();
                self.restore_supplements(&event["pending"]);
                if !self.stream.is_empty() {
                    self.messages.push(ChatMessage {
                        role: "partial".into(),
                        text: self.stream.clone(),
                        details: self.completed_details(&event),
                    });
                }
                self.stream.clear();
                self.draft.clear();
            }
            "done" => {
                for reply in event["user_replies"].as_array().into_iter().flatten() {
                    if let Some(text) = reply.as_str() {
                        self.messages.push(ChatMessage::now("user", text));
                    }
                }
                let answer = event["markdown"]
                    .as_str()
                    .unwrap_or(&self.stream)
                    .to_owned();
                self.messages.push(ChatMessage {
                    role: "assistant".to_owned(),
                    text: answer,
                    details: self.completed_details(&event),
                });
                if let Some(reasoning) = event["thinking"]["reasoning"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                {
                    self.messages.push(ChatMessage::now("thinking", reasoning));
                }
                self.stream.clear();
                self.draft.clear();
                self.interactions.clear();
                self.status = "已完成".to_owned();
            }
            "error" => {
                self.error = event["text"].as_str().unwrap_or("任务失败").to_owned();
                self.restore_supplements(&event["pending"]);
                if !self.stream.is_empty() {
                    self.messages.push(ChatMessage {
                        role: "partial".into(),
                        text: self.stream.clone(),
                        details: self.completed_details(&event),
                    });
                }
                self.stream.clear();
                self.draft.clear();
                self.status = "任务失败".to_owned();
            }
            "status" => self.status = event["text"].as_str().unwrap_or_default().to_owned(),
            "tool" => {
                self.status = format!(
                    "{} · {}",
                    event["name"].as_str().unwrap_or("工具"),
                    event["status"].as_str().unwrap_or("处理中")
                );
            }
            "usage" => self.panels.usage = event.clone(),
            "compact" => {
                self.panels.log(event.clone());
                self.messages.push(ChatMessage::now(
                    "notice",
                    event["text"].as_str().unwrap_or("上下文已压缩"),
                ));
                self.stream.clear();
                self.draft.clear();
                self.status = "上下文已压缩".into();
            }
            "steer_accepted" | "steer_applied" | "steer_unapplied" | "steer_error" | "skill"
            | "experiment" | "web_advisor" | "retrieval" | "subagent" => {
                self.panels.log(event.clone());
                if event["kind"] == "experiment" {
                    self.status = format!(
                        "已冻结实验计划 · {}",
                        event["title"].as_str().unwrap_or_default()
                    );
                } else if event["kind"] == "steer_applied" {
                    if let Some(id) = event["id"].as_str() {
                        if let Some(text) = self.supplements.remove(id) {
                            self.update_supplement_message(
                                id,
                                &format!("[补充已进入任务上下文]\n{text}"),
                            );
                        }
                    }
                    self.status = "补充指令已进入任务上下文".into();
                } else if event["kind"] == "steer_accepted" {
                    if let Some(id) = event["id"].as_str() {
                        if let Some(text) = self.supplements.get(id) {
                            self.update_supplement_message(
                                id,
                                &format!("[已接收，等待安全步骤]\n{text}"),
                            );
                        }
                    }
                    self.status = "补充已接收，等待安全步骤".into();
                } else if event["kind"] == "steer_unapplied" {
                    self.restore_supplements(&event["items"]);
                    self.status = "补充尚未应用，已保留在输入框".into();
                } else if event["kind"] == "steer_error" {
                    if let Some(id) = event["id"].as_str() {
                        if let Some(text) = self.supplements.remove(id) {
                            self.update_supplement_message(
                                id,
                                &format!(
                                    "[补充未提交：{}]\n{text}",
                                    event["text"].as_str().unwrap_or("后端拒绝")
                                ),
                            );
                            self.prompt = [text, self.prompt.clone()]
                                .into_iter()
                                .filter(|v| !v.trim().is_empty())
                                .collect::<Vec<_>>()
                                .join("\n\n");
                        }
                    }
                    self.error = event["text"]
                        .as_str()
                        .unwrap_or("补充未提交，内容已保留")
                        .to_owned();
                }
            }
            "steer" => {}
            _ => {}
        }
    }

    fn completed_details(&self, event: &Value) -> Value {
        if event["details"].is_object() {
            return event["details"].clone();
        }
        json!({"timestamp": local_timestamp(), "elapsed_seconds": self.turn_started.elapsed().as_secs_f64(), "usage": self.panels.usage})
    }

    fn set_mode(&mut self, mode: &str) {
        if self.busy || self.panels.mutating() {
            return;
        }
        if self.mode == mode {
            self.new_session();
            return;
        }
        self.mode = mode.to_owned();
        self.clear_attachment_draft();
        self.session_filter.clear();
        self.profile.clear();
        self.panels.selected_skills.clear();
        self.panels.usage = Value::Null;
        self.reply_started_at = None;
        self.panels.page = Page::Conversation;
        self.archived_view = false;
        self.supplements.clear();
        self.supplement_message_indices.clear();
        self.session = None;
        self.messages.clear();
        self.pending = None;
        self.pending_loading = false;
        self.pending_error = false;
        self.interactions.clear();
        self.clear_interaction_buffers();
        self.stream.clear();
        self.draft.clear();
        self.error.clear();
        self.status = "新对话".to_owned();
        self.command_tx
            .send(CommandMessage::RefreshState {
                mode: self.mode.clone(),
            })
            .ok();
    }

    fn load_session(&mut self, id: String) {
        if self.busy || self.panels.mutating() || self.session.as_deref() == Some(&id) {
            return;
        }
        self.session = Some(id.clone());
        self.clear_attachment_draft();
        self.panels.usage = Value::Null;
        self.reply_started_at = None;
        self.panels.page = Page::Conversation;
        self.supplements.clear();
        self.supplement_message_indices.clear();
        self.messages.clear();
        self.pending = None;
        self.interactions.clear();
        self.clear_interaction_buffers();
        self.stream.clear();
        self.draft.clear();
        self.error.clear();
        self.command_tx
            .send(CommandMessage::LoadSession {
                mode: self.mode.clone(),
                session: id.clone(),
            })
            .ok();
        self.load_pending();
    }

    fn new_session(&mut self) {
        if self.busy || self.panels.mutating() {
            return;
        }
        self.session = None;
        self.clear_attachment_draft();
        self.panels.usage = Value::Null;
        self.reply_started_at = None;
        self.panels.page = Page::Conversation;
        self.archived_view = false;
        self.session_filter.clear();
        self.supplements.clear();
        self.supplement_message_indices.clear();
        self.messages.clear();
        self.pending = None;
        self.pending_loading = false;
        self.pending_error = false;
        self.interactions.clear();
        self.clear_interaction_buffers();
        self.stream.clear();
        self.draft.clear();
        self.error.clear();
        self.status = "新对话".to_owned();
    }

    fn refresh_session_and_pending(&mut self) {
        let Some(session) = self.session.clone() else {
            return;
        };
        self.command_tx
            .send(CommandMessage::LoadSession {
                mode: self.mode.clone(),
                session: session.clone(),
            })
            .ok();
        self.load_pending();
    }

    fn load_pending(&mut self) {
        let Some(session) = self.session.clone() else {
            self.pending_loading = false;
            self.pending_error = false;
            return;
        };
        self.pending_loading = true;
        self.pending_error = false;
        if self
            .command_tx
            .send(CommandMessage::LoadPending {
                mode: self.mode.clone(),
                session,
            })
            .is_err()
        {
            self.pending_loading = false;
            self.pending_error = true;
            self.error = "无法检查会话待处理状态；检查成功前不会提交新任务。".into();
        }
    }

    fn clear_interaction_buffers(&mut self) {
        self.edit_buffers.clear();
        self.note_buffers.clear();
        self.chosen_decisions.clear();
        self.submitted_interactions.clear();
    }

    fn clear_attachment_draft(&mut self) {
        self.panels.attachments.clear();
        self.uploaded_sizes.clear();
        self.attachment_upload = None;
        self.attachment_warning.clear();
    }

    fn can_add_agent_attachment(&self) -> bool {
        self.mode == "agent"
            && !self.busy
            && !self.project_switching
            && !self.archive_loading
            && !self.session_archived()
            && !self.panels.mutating()
            && self.pending.is_none()
            && self.attachment_upload.is_none()
    }

    fn add_agent_attachments(&mut self, selection: AttachmentSelection) {
        if !self.can_add_agent_attachment() {
            self.attachment_warning =
                "当前无法添加附件，请在可发送新消息的 Agent 会话中重试。".into();
            return;
        }
        let slots = ATTACHMENT_LIMIT.saturating_sub(self.panels.attachments.len());
        let used = self.uploaded_sizes.values().sum::<u64>();
        let remaining_bytes = ATTACHMENT_TOTAL_BYTES.saturating_sub(used);
        if slots == 0 || remaining_bytes == 0 {
            self.attachment_warning = "已达到附件数量或大小上限，请先移除部分附件。".into();
            return;
        }
        self.attachment_sequence = self.attachment_sequence.wrapping_add(1);
        let id = self.attachment_sequence;
        self.attachment_warning.clear();
        if self
            .command_tx
            .send(CommandMessage::UploadAttachments {
                id,
                selection,
                slots,
                remaining_bytes,
            })
            .is_ok()
        {
            self.attachment_upload = Some(id);
        } else {
            self.attachment_warning = "未能连接本机附件服务，请重启工作台。".into();
        }
    }

    fn has_agent_attachments(&self) -> bool {
        self.mode == "agent" && !self.panels.attachments.is_empty()
    }

    fn send_prompt(&mut self) {
        let mut question = self.prompt.trim();
        if question.is_empty() && self.has_agent_attachments() {
            question = "请分析这些附件。";
        }
        if question.is_empty()
            || self.busy
            || self.panels.mutating()
            || self.pending.is_some()
            || self.pending_loading
            || self.pending_error
            || self.profile.is_empty()
            || self.project_switching
            || self.archive_loading
            || self.session_archived()
            || self.attachment_upload.is_some()
        {
            return;
        }
        if !self.panels.attachments.is_empty()
            && question
                .split_whitespace()
                .next()
                .is_some_and(|word| word.eq_ignore_ascii_case("/compact"))
        {
            self.attachment_warning = "压缩上下文指令不能带附件，请先移除附件。".into();
            return;
        }

        let question = question.to_owned();
        let mut payload = json!({
            "mode": self.mode.clone(),
            "profile": self.profile.clone(),
            "session": self.session.clone(),
            "text": question.clone(),
            "attachments": self.panels.attachments,
            "approval_mode": self.approval_mode,
            "use_default_prompt": self.is_mode_prompt_enabled(&self.mode),
        });
        if !self.panels.selected_skills.is_empty() {
            payload["skills"] = json!(self.panels.selected_skills);
        }
        if self.selected_profile().is_some_and(|profile| {
            profile["reasoning_efforts"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
                || profile["model"]
                    .as_str()
                    .is_some_and(|model| model.eq_ignore_ascii_case("qwen3.8-27b-coder390"))
        }) {
            payload["reasoning_effort"] = json!(self.panels.reasoning_effort);
        }
        if self
            .command_tx
            .send(CommandMessage::StartTurn(payload))
            .is_err()
        {
            self.error = "原生网络工作线程已退出".to_owned();
            return;
        }

        let history_question = if !self.panels.attachments.is_empty() {
            let names = self
                .panels
                .attachments
                .iter()
                .map(|path| attachment_name(path))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{question}\n\n[本轮附加了文件：{names}]")
        } else {
            question
        };
        self.prompt.clear();
        self.clear_attachment_draft();
        self.panels.selected_skills.clear();
        self.messages
            .push(ChatMessage::now("user", history_question));
        self.panels.usage = Value::Null;
        self.reply_started_at = None;
        self.stream.clear();
        self.draft.clear();
        self.interactions.clear();
        self.clear_interaction_buffers();
        self.error.clear();
        self.busy = true;
        self.turn_started = Instant::now();
        self.status = "正在连接模型…".to_owned();
    }

    fn request_stop_and_continue(&mut self) {
        let text = self.prompt.trim();
        if text.is_empty() || !self.busy || self.continue_after_stop.is_some() {
            return;
        }
        self.continue_after_stop = Some(text.to_owned());
        self.prompt.clear();
        self.command_tx.send(CommandMessage::Stop).ok();
        self.status = "正在停止；确认停止且无待处理任务后才会继续…".into();
    }

    fn finish_stop_continuation(&mut self, may_continue: bool) {
        self.stop_confirmed = false;
        let Some(queued) = self.continue_after_stop.take() else {
            return;
        };
        self.prompt = [queued, self.prompt.trim().to_owned()]
            .into_iter()
            .filter(|text| !text.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        if self.prompt.chars().count() > 48_000 {
            self.status = "停止已确认，但合并补充超过 48000 字符；请精简后手动发送。".into();
            return;
        }
        if may_continue && self.pending.is_none() {
            self.send_prompt();
        } else {
            self.status = "没有确认停止或仍有待处理任务；补充已留在输入框，未自动发送。".into();
        }
    }

    fn selected_profile(&self) -> Option<&Value> {
        self.profiles
            .iter()
            .find(|item| item["id"].as_str() == Some(&self.profile))
    }

    fn send_supplement(&mut self) {
        let text = self.prompt.trim();
        if text.is_empty() || !self.busy {
            return;
        }
        self.supplement_sequence = self.supplement_sequence.wrapping_add(1);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let id = format!(
            "native-{}-{}-{}",
            std::process::id(),
            nanos,
            self.supplement_sequence
        );
        let text = text.to_owned();
        self.supplements.insert(id.clone(), text.clone());
        if self
            .command_tx
            .send(CommandMessage::Decision(
                json!({"kind":"steer","id":id,"text":text}),
            ))
            .is_err()
        {
            self.error = "无法发送补充指令".into();
            return;
        }
        self.panels
            .log(json!({"kind":"steer_accepted","text":text,"id":id}));
        self.messages.push(ChatMessage::now(
            "supplement",
            format!("[补充提交中]\n{text}"),
        ));
        self.supplement_message_indices
            .insert(id.clone(), self.messages.len() - 1);
        self.prompt.clear();
        self.status = "补充指令已提交，等待后端确认".into();
    }

    fn restore_supplements(&mut self, items: &Value) {
        let mut restore = Vec::new();
        for item in items.as_array().into_iter().flatten() {
            if let Some(id) = item["id"].as_str() {
                if let Some(text) = self.supplements.remove(id) {
                    self.update_supplement_message(
                        id,
                        &format!("[补充尚未应用，已保留在输入框]\n{text}"),
                    );
                    restore.push(text);
                }
            }
        }
        if !restore.is_empty() {
            restore.push(self.prompt.clone());
            self.prompt = restore
                .into_iter()
                .filter(|text| !text.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n\n");
        }
    }

    fn update_supplement_message(&mut self, id: &str, text: &str) {
        if let Some(index) = self.supplement_message_indices.get(id).copied() {
            if let Some(message) = self.messages.get_mut(index) {
                message.text = text.to_owned();
            }
        }
    }

    fn resume_pending(&mut self) {
        if self.busy {
            return;
        }
        let Some(pending) = self.pending.as_ref() else {
            return;
        };
        if pending["status"] != "waiting" {
            return;
        }
        let (Some(session), Some(profile)) = (
            self.session.clone(),
            pending["profile"].as_str().map(str::to_owned),
        ) else {
            return;
        };
        let payload = json!({
            "mode": self.mode,
            "profile": profile,
            "session": session,
            "text": "",
            "attachments": [],
            "resume": true,
        });
        if self
            .command_tx
            .send(CommandMessage::StartTurn(payload))
            .is_err()
        {
            self.error = "原生网络工作线程已退出".to_owned();
            return;
        }
        self.busy = true;
        self.turn_started = Instant::now();
        self.reply_started_at = None;
        self.panels.usage = Value::Null;
        self.status = "正在恢复待审批任务…".to_owned();
        self.error.clear();
    }

    fn render_navigation(&mut self, ui: &mut egui::Ui) -> bool {
        let mut focus_main = false;
        let nav_locked =
            self.busy || self.panels.mutating() || self.project_switching || self.archive_loading;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Astro Agent").size(17.0).strong());
            egui::containers::menu::MenuButton::from_button(theme::quiet_button("工具 ▾").small())
                .ui(ui, |ui| {
                    for (page, label) in panels::PAGES {
                        if matches!(page, Page::Conversation | Page::Settings | Page::Files) {
                            continue;
                        }
                        if ui
                            .selectable_label(self.panels.page == page, label)
                            .clicked()
                        {
                            self.panels.page = page;
                            self.panels.error.clear();
                            self.panels.notice.clear();
                            focus_main = true;
                            ui.close();
                        }
                    }
                });
        });
        let current = self.projects["current"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let entries = self.projects["projects"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("项目")
                    .color(theme::MUTED)
                    .small()
                    .strong(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(!nav_locked, theme::quiet_button("＋").small())
                    .on_hover_text("打开或添加项目文件夹…")
                    .clicked()
                {
                    self.project_switching = true;
                    self.command_tx
                        .send(CommandMessage::OpenProject { id: None })
                        .ok();
                }
            });
        });
        let mut chosen = current.clone();
        egui::ScrollArea::vertical()
            .id_salt("project-list")
            .max_height(132.0)
            .min_scrolled_height(0.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for project in &entries {
                    if let Some(id) = project["id"].as_str() {
                        let name = project["name"].as_str().unwrap_or(id);
                        let selected = current == id;
                        let response = ui
                            .add_enabled_ui(!nav_locked && project["available"] != false, |ui| {
                                ui.add_sized(
                                    [ui.available_width(), 29.0],
                                    theme::row_button(name, selected),
                                )
                            })
                            .inner
                            .on_hover_text(project["path"].as_str().unwrap_or_default());
                        if response.clicked() {
                            chosen = id.to_owned();
                        }
                    }
                }
            });
        if chosen != current {
            self.project_switching = true;
            self.command_tx
                .send(CommandMessage::OpenProject { id: Some(chosen) })
                .ok();
        }
        egui::Frame::new()
            .fill(theme::SUBTLE)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(8))
            .inner_margin(egui::Margin::same(3))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().interact_size.y = 24.0;
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.spacing_mut().button_padding = egui::vec2(5.0, 3.0);
                    for (mode, label) in MODES {
                        let selected = self.mode == mode;
                        let button = if selected {
                            egui::Button::new(
                                egui::RichText::new(label).strong().color(theme::ACCENT),
                            )
                            .fill(theme::SURFACE)
                            .stroke(egui::Stroke::new(1.0, theme::ACCENT_BORDER))
                            .small()
                        } else {
                            theme::quiet_button(label).small()
                        };
                        if ui.add_enabled(!nav_locked, button).clicked() {
                            self.set_mode(mode);
                            focus_main = true;
                        }
                    }
                });
            });
        ui.separator();
        ui.horizontal(|ui| {
            if ui
                .add(egui::Button::selectable(
                    self.panels.page == Page::Conversation,
                    egui::RichText::new("会话").strong(),
                ))
                .clicked()
            {
                self.panels.page = Page::Conversation;
                focus_main = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !nav_locked,
                        egui::Button::new("＋")
                            .small()
                            .min_size(egui::vec2(28.0, 28.0)),
                    )
                    .on_hover_text("新建对话")
                    .clicked()
                {
                    self.new_session();
                    focus_main = true;
                }
                if ui
                    .add(egui::Button::selectable(
                        self.archived_view,
                        egui::RichText::new("已归档").small(),
                    ))
                    .on_hover_text(if self.archived_view {
                        "返回当前会话"
                    } else {
                        "查看已归档会话"
                    })
                    .clicked()
                {
                    self.archived_view = !self.archived_view;
                }
            });
        });
        ui.add(
            egui::TextEdit::singleline(&mut self.session_filter)
                .id_salt("session-filter")
                .desired_width(ui.available_width())
                .hint_text("⌕  搜索对话"),
        );
        let query = self.session_filter.trim().to_lowercase();
        // Reserve room for the separator, SSH shortcut, and pinned settings entry.
        let list_height = (ui.available_height() - 104.0).max(0.0);
        let now = local_timestamp();
        egui::ScrollArea::vertical()
            .id_salt("session-list")
            .max_height(list_height)
            .min_scrolled_height(0.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut selected = None;
                let mut archive = None;
                let mut visible = false;
                ui.spacing_mut().item_spacing.y = 1.0;
                for item in &self.sessions {
                    if !matches_session_filter(item, self.archived_view, &query) {
                        continue;
                    }
                    let Some(id) = item["id"].as_str() else {
                        continue;
                    };
                    visible = true;
                    let title = item["title"].as_str().unwrap_or("新对话");
                    ui.horizontal(|ui| {
                        const ACTION_WIDTH: f32 = 24.0;
                        const TIME_WIDTH: f32 = 30.0;
                        const ROW_HEIGHT: f32 = 29.0;
                        ui.spacing_mut().item_spacing.x = 2.0;
                        ui.spacing_mut().button_padding = egui::vec2(5.0, 3.0);
                        let title_width = (ui.available_width()
                            - ACTION_WIDTH
                            - TIME_WIDTH
                            - 2.0 * ui.spacing().item_spacing.x)
                            .max(20.0);
                        let response = ui
                            .add_enabled_ui(!nav_locked, |ui| {
                                ui.add_sized(
                                    [title_width, ROW_HEIGHT],
                                    theme::row_button(title, self.session.as_deref() == Some(id)),
                                )
                            })
                            .inner;
                        if response.on_hover_text(title).clicked() {
                            selected = Some(id.to_owned());
                        }
                        let recency = item["updated"]
                            .as_str()
                            .and_then(|updated| session_recency_label(updated, &now))
                            .unwrap_or_default();
                        ui.add_sized(
                            [TIME_WIDTH, ROW_HEIGHT],
                            egui::Label::new(
                                egui::RichText::new(recency).small().color(theme::MUTED),
                            ),
                        );
                        ui.add_enabled_ui(!nav_locked && item["pending"] != true, |ui| {
                            egui::containers::menu::MenuButton::from_button(
                                theme::quiet_button("⋯").small(),
                            )
                            .ui(ui, |ui| {
                                if ui
                                    .button(if self.archived_view {
                                        "恢复会话"
                                    } else {
                                        "归档会话"
                                    })
                                    .clicked()
                                {
                                    archive = Some(id.to_owned());
                                    ui.close();
                                }
                            });
                        });
                    });
                }
                if !visible {
                    ui.label(
                        egui::RichText::new(if !query.is_empty() {
                            "没有匹配的会话"
                        } else if self.archived_view {
                            "暂无归档会话"
                        } else {
                            "暂无会话"
                        })
                        .small()
                        .color(theme::MUTED),
                    );
                }
                if let Some(id) = selected {
                    if self.session.as_deref() == Some(&id) {
                        self.panels.page = Page::Conversation;
                    } else {
                        self.load_session(id);
                    }
                    focus_main = true;
                }
                if let Some(session) = archive {
                    self.archive_loading = true;
                    self.command_tx
                        .send(CommandMessage::ArchiveSession {
                            mode: self.mode.clone(),
                            session,
                            archived: !self.archived_view,
                        })
                        .ok();
                }
            });
        ui.separator();
        let live_ssh = self
            .panels
            .ssh
            .tabs
            .values()
            .filter(|t| t.status() == "connected")
            .count();
        let ssh_label = if live_ssh > 0 {
            format!(">_  远程终端 ({live_ssh})")
        } else {
            ">_  远程终端 (SSH)".to_owned()
        };
        if ui
            .add_sized(
                [ui.available_width(), 32.0],
                egui::Button::selectable(
                    self.panels.page == Page::Ssh,
                    egui::RichText::new(ssh_label).strong(),
                ),
            )
            .clicked()
        {
            self.panels.page = Page::Ssh;
            self.panels.error.clear();
            focus_main = true;
        }
        if ui
            .add_sized(
                [ui.available_width(), 32.0],
                egui::Button::selectable(
                    self.panels.page == Page::Settings,
                    egui::RichText::new("⚙  设置").strong(),
                ),
            )
            .clicked()
        {
            self.panels.page = Page::Settings;
            focus_main = true;
        }
        focus_main
    }

    fn session_archived(&self) -> bool {
        self.session.as_deref().is_some_and(|sid| {
            self.sessions
                .iter()
                .any(|item| item["id"].as_str() == Some(sid) && item["archived"] == true)
        })
    }

    fn render_workbench_header(&mut self, ui: &mut egui::Ui) {
        let project = std::path::Path::new(&self.workspace_path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("项目工作区");
        let title = if self.panels.page == Page::Conversation {
            self.session
                .as_deref()
                .map(|id| {
                    self.sessions
                        .iter()
                        .find(|item| item["id"] == id)
                        .and_then(|item| item["title"].as_str())
                        .filter(|title| !title.trim().is_empty())
                        .unwrap_or("当前会话")
                })
                .unwrap_or("新对话")
        } else {
            project
        };
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.set_min_height(32.0);
                if ui
                    .add(egui::Button::selectable(
                        self.panels.page == Page::Ssh,
                        "远程终端",
                    ))
                    .clicked()
                {
                    self.panels.page = if self.panels.page == Page::Ssh {
                        Page::Conversation
                    } else {
                        Page::Ssh
                    };
                }
                if ui
                    .add(egui::Button::selectable(
                        self.panels.file_pane,
                        if self.panels.file_pane {
                            "隐藏文件"
                        } else {
                            "项目文件"
                        },
                    ))
                    .clicked()
                {
                    self.panels.file_pane = !self.panels.file_pane;
                }
            let (status, color) = if !self.error.is_empty() {
                ("有错误".to_owned(), theme::ERROR)
            } else if self.busy {
                (
                    format!("运行 {:.1}s", self.turn_started.elapsed().as_secs_f32()),
                    theme::ACCENT,
                )
            } else {
                (self.status.clone(), theme::MUTED)
            };
            if ui.available_width() >= 200.0 || self.busy || !self.error.is_empty() {
                let width = (ui.available_width() * 0.42).clamp(50.0, 188.0);
                ui.add_sized(
                    [width, 22.0],
                    egui::Label::new(egui::RichText::new(&status).small().color(color)).truncate(),
                )
                .on_hover_text(if self.error.is_empty() {
                    &self.status
                } else {
                    &self.error
                });
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(title).strong().size(16.0)).truncate())
                    .on_hover_text(title);
            });
        });
    }

    fn render_messages(&mut self, ui: &mut egui::Ui) {
        if self.session.is_none()
            && self.messages.is_empty()
            && !self.busy
            && self.pending.is_none()
        {
            ui.add_space((ui.available_height() * 0.18).min(88.0));
            let card_width = (ui.available_width() - 32.0).clamp(1.0, 500.0);
            ui.vertical_centered(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(card_width, 0.0),
                    egui::Layout::top_down(egui::Align::Center),
                    |ui| {
                        theme::card(ui, |ui| {
                            ui.set_width((card_width - 28.0).max(1.0));
                            ui.vertical_centered(|ui| {
                                let mode_hint = match self.mode.as_str() {
                                    "chat" => "Chat 模式 · 文献问答与文档分析",
                                    "research" => "Research 模式 · 科研构思与证据核验",
                                    "code" => "Code 模式 · 代码工程与调试",
                                    _ => "Agent 模式 · 文件工具与多步执行",
                                };
                                theme::pill_badge(
                                    ui,
                                    mode_hint,
                                    theme::ACCENT_SOFT,
                                    theme::ACCENT_BORDER,
                                    theme::ACCENT,
                                );
                                ui.add_space(10.0);
                                ui.heading("开始一段新对话");
                                ui.add_space(4.0);
                                ui.label(
                                    egui::RichText::new("在下方输入问题，或描述想完成的任务。")
                                        .color(theme::MUTED),
                                );
                                ui.add_space(10.0);
                                ui.label(
                                    egui::RichText::new(
                                        "Enter 发送  ·  Shift+Enter 换行  ·  Agent 模式支持拖拽附件",
                                    )
                                    .small()
                                    .color(theme::MUTED),
                                );
                            });
                        });
                    },
                );
            });
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt(("conversation", &self.mode, self.session.as_deref()))
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // The scroll area needs the whole viewport; only its content is width-limited.
                theme::reading_column(ui, |ui| self.render_transcript(ui));
            });
    }

    fn render_transcript(&mut self, ui: &mut egui::Ui) {
        ui.add_space(10.0);
        for (index, message) in self.messages.iter().enumerate() {
            ui.push_id(("message", index), |ui| {
                render_chat_bubble(ui, &mut self.markdown_cache, message, false);
            });
        }

        if !self.draft.is_empty() {
            egui::CollapsingHeader::new("内部草稿")
                .default_open(false)
                .show(ui, |ui| {
                    ui.add(egui::Label::new(&self.draft).selectable(true));
                });
        }

        if !self.stream.is_empty() {
            ui.push_id("streaming-answer", |ui| {
                        render_chat_bubble(
                            ui,
                            &mut self.markdown_cache,
                            &ChatMessage {
                                role: "assistant".into(), text: self.stream.clone(),
                                details: json!({"timestamp": self.reply_started_at, "elapsed_seconds": self.turn_started.elapsed().as_secs_f64(), "usage": self.panels.usage}),
                            },
                            true,
                        );
                    });
        }

        self.render_interactions(ui);
        self.render_resume_card(ui);
    }

    fn render_interactions(&mut self, ui: &mut egui::Ui) {
        let mut pending_decision: Option<(String, Value)> = None;
        let interactions = self.interactions.clone();

        for interaction in interactions {
            let Some(id) = interaction["id"].as_str().map(str::to_owned) else {
                continue;
            };
            let already_submitted = self.submitted_interactions.contains(&id);
            ui.push_id(("interaction", &id), |ui| {
                theme::card(ui, |ui| {
                    ui.heading(if interaction["type"] == "approval" {
                        "等待操作审批"
                    } else {
                        "需要补充回答"
                    });

                    if already_submitted {
                        ui.label("正在提交决策…");
                        return;
                    }

                    if interaction["type"] == "approval" {
                        let Some(actions) = interaction["actions"].as_array() else {
                            return;
                        };
                        let mut choices = self
                            .chosen_decisions
                            .get(&id)
                            .cloned()
                            .unwrap_or_else(|| vec![None; actions.len()]);
                        choices.resize(actions.len(), None);

                        for (index, action) in actions.iter().enumerate() {
                            ui.separator();
                            ui.strong(action["name"].as_str().unwrap_or("工具操作"));
                            if let Some(description) = action["description"]
                                .as_str()
                                .filter(|text| !text.is_empty())
                            {
                                ui.label(description);
                            }
                            if let Some(command) =
                                action["command"].as_str().filter(|text| !text.is_empty())
                            {
                                ui.add(egui::Label::new(command).selectable(true));
                            } else {
                                ui.add(
                                    egui::Label::new(pretty_json(&action["args"])).selectable(true),
                                );
                            }

                            let edit_key = format!("{id}:{index}");
                            let args_text = self
                                .edit_buffers
                                .entry(edit_key.clone())
                                .or_insert_with(|| pretty_json(&action["args"]));
                            egui::CollapsingHeader::new("修改参数 JSON").show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(args_text)
                                        .desired_rows(5)
                                        .code_editor(),
                                );
                            });
                            let note = self.note_buffers.entry(edit_key.clone()).or_default();
                            ui.add(
                                egui::TextEdit::singleline(note)
                                    .hint_text("拒绝原因或回复内容（可选）"),
                            );

                            let allowed = action["allowed_decisions"]
                                .as_array()
                                .cloned()
                                .unwrap_or_else(|| {
                                    vec![json!("approve"), json!("edit"), json!("reject")]
                                });
                            ui.horizontal_wrapped(|ui| {
                                for option in allowed {
                                    let Some(choice) = option.as_str() else {
                                        continue;
                                    };
                                    let label = match choice {
                                        "approve" => "批准执行",
                                        "reject" => "拒绝",
                                        "edit" => "修改后执行",
                                        "respond" => "回复结果",
                                        _ => choice,
                                    };
                                    if ui.button(label).clicked() {
                                        match make_approval_decision(
                                            choice,
                                            action,
                                            self.edit_buffers.get(&edit_key),
                                            self.note_buffers.get(&edit_key),
                                        ) {
                                            Ok(value) if actions.len() == 1 => {
                                                pending_decision = Some((
                                                    id.clone(),
                                                    single_decision_value(&interaction, value),
                                                ));
                                            }
                                            Ok(value) => choices[index] = Some(value),
                                            Err(error) => self.error = error,
                                        }
                                    }
                                }
                            });
                        }

                        if actions.len() > 1 {
                            self.chosen_decisions.insert(id.clone(), choices.clone());
                            let ready = choices.iter().all(Option::is_some);
                            if ui
                                .add_enabled(ready, egui::Button::new("提交全部决策"))
                                .clicked()
                            {
                                let decisions: Vec<Value> =
                                    choices.iter().filter_map(Clone::clone).collect();
                                pending_decision =
                                    Some((id.clone(), json!({"decisions": decisions})));
                            }
                        }
                    } else {
                        ui.label(
                            interaction["question"]
                                .as_str()
                                .unwrap_or("请提供继续任务所需的信息"),
                        );
                        let answer = self.edit_buffers.entry(id.clone()).or_default();
                        ui.add(egui::TextEdit::multiline(answer).desired_rows(3));

                        if interaction["type"] == "confirmation" {
                            ui.horizontal(|ui| {
                                if ui.button("批准").clicked() {
                                    pending_decision = Some((
                                        id.clone(),
                                        json!({
                                            "approved": true,
                                            "reason": answer,
                                        }),
                                    ));
                                }
                                if ui.button("拒绝").clicked() {
                                    pending_decision = Some((
                                        id.clone(),
                                        json!({
                                            "approved": false,
                                            "reason": answer,
                                        }),
                                    ));
                                }
                            });
                        } else {
                            ui.horizontal_wrapped(|ui| {
                                for option in
                                    interaction["options"].as_array().into_iter().flatten()
                                {
                                    if let Some(option) = option.as_str() {
                                        if ui.button(option).clicked() {
                                            pending_decision =
                                                Some((id.clone(), json!({"answer": option})));
                                        }
                                    }
                                }
                            });
                            if ui.button("回答并继续").clicked() {
                                let value = if interaction["type"] == "custom" {
                                    match serde_json::from_str(answer) {
                                        Ok(value) => value,
                                        Err(error) => {
                                            self.error = format!("回复 JSON 无效：{error}");
                                            Value::Null
                                        }
                                    }
                                } else {
                                    json!({"answer": answer})
                                };
                                if !value.is_null() {
                                    pending_decision = Some((id.clone(), value));
                                }
                            }
                        }
                    }
                });
            });

            if pending_decision.is_some() {
                break;
            }
        }

        if let Some((id, value)) = pending_decision {
            self.submitted_interactions.insert(id.clone());
            self.error.clear();
            self.command_tx
                .send(CommandMessage::Decision(json!({
                    "kind": "decision",
                    "id": id,
                    "value": value,
                })))
                .ok();
        }
    }

    fn render_resume_card(&mut self, ui: &mut egui::Ui) {
        let Some(pending) = self.pending.clone() else {
            return;
        };
        theme::card(ui, |ui| {
            ui.strong("该会话有未完成任务");
            ui.label(match pending["status"].as_str() {
                Some("waiting") => "任务正在等待审批或回答。",
                _ => "任务尚未完成，可查看后放弃。",
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if pending["status"] == "waiting"
                    && ui
                        .add_enabled(!self.busy, theme::primary_button("继续审批"))
                        .clicked()
                {
                    self.resume_pending();
                }
                if let Some(run_id) = pending["run_id"].as_str() {
                    let run_id = run_id.to_owned();
                    if ui.button("放弃待处理任务").clicked() {
                        if let Some(session) = self.session.clone() {
                            self.command_tx
                                .send(CommandMessage::Discard {
                                    mode: self.mode.clone(),
                                    session,
                                    run_id,
                                })
                                .ok();
                        }
                    }
                }
            });
        });
    }

    fn render_composer_options(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width();
        let model_width = (width * 0.42).clamp(132.0, 260.0).min(width.max(1.0));
        let model_label = self
            .selected_profile()
            .map(|item| format!("{} · {}", provider_name(item), model_name(item)))
            .unwrap_or_else(|| "选择供应商 / 模型".into());
        let locked = self.busy
            || self.project_switching
            || self.archive_loading
            || self.panels.mutating()
            || self.pending.is_some();
        ui.add_enabled_ui(!locked, |ui| {
            egui::ComboBox::from_id_salt("composer-model-picker")
                .width(model_width)
                .height(260.0)
                .truncate()
                .selected_text(&model_label)
                .show_ui(ui, |ui| {
                    let mut providers = BTreeMap::<&str, Vec<(&str, &Value)>>::new();
                    for item in &self.profiles {
                        if let Some(id) = item["id"].as_str().filter(|id| !id.is_empty()) {
                            providers
                                .entry(provider_name(item))
                                .or_default()
                                .push((id, item));
                        }
                    }
                    if providers.is_empty() {
                        ui.label("请先在设置中添加模型");
                    }
                    for (index, (provider, models)) in providers.into_iter().enumerate() {
                        if index > 0 {
                            ui.separator();
                        }
                        ui.label(egui::RichText::new(provider).small().strong().weak());
                        for (id, item) in models {
                            let model = model_name(item);
                            let option = ui.add(
                                egui::Button::selectable(self.profile == id, model).truncate(),
                            );
                            if option.clicked() {
                                self.profile = id.to_owned();
                            }
                            if let Some(alias) = item["label"]
                                .as_str()
                                .filter(|label| *label != model && !label.is_empty())
                            {
                                option.on_hover_text(format!("{model}\n档案：{alias}"));
                            } else {
                                option.on_hover_text(model);
                            }
                        }
                    }
                })
                .response
                .on_hover_text(&model_label);
        });
        ui.add_enabled_ui(!locked, |ui| {
            egui::ComboBox::from_id_salt("composer-approval")
                .width(128.0)
                .truncate()
                .selected_text(match self.approval_mode.as_str() {
                    "ask" => "操作：逐次确认",
                    "read_only" => "操作：只读",
                    _ => "操作：默认审批",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.approval_mode,
                        "default".into(),
                        "默认审批（沿用原规则）",
                    );
                    ui.selectable_value(&mut self.approval_mode, "ask".into(), "逐次确认工具操作");
                    ui.selectable_value(
                        &mut self.approval_mode,
                        "read_only".into(),
                        "只读（阻止修改操作）",
                    );
                });
        });
        let reasoning_profile = self
            .selected_profile()
            .filter(|item| {
                item["reasoning_efforts"]
                    .as_array()
                    .is_some_and(|items| !items.is_empty())
                    || item["model"]
                        .as_str()
                        .is_some_and(|model| model.eq_ignore_ascii_case("qwen3.8-27b-coder390"))
            })
            .cloned();
        if let Some(profile) = reasoning_profile {
            let mut levels: Vec<String> = profile["reasoning_efforts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            if levels.is_empty()
                && profile["model"]
                    .as_str()
                    .is_some_and(|model| model.eq_ignore_ascii_case("qwen3.8-27b-coder390"))
            {
                levels = vec!["xhigh".into()];
            }
            if !levels
                .iter()
                .any(|level| level == &self.panels.reasoning_effort)
            {
                self.panels.reasoning_effort = "none".into();
            }
            ui.add_enabled_ui(!locked, |ui| {
                egui::ComboBox::from_id_salt("composer-reasoning")
                    .width(112.0)
                    .selected_text(match self.panels.reasoning_effort.as_str() {
                        "none" => "思考：关闭".into(),
                        value => format!("思考：{value}"),
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.panels.reasoning_effort,
                            "none".to_owned(),
                            "关闭",
                        );
                        for level in &levels {
                            if !matches!(level.as_str(), "low" | "high" | "xhigh" | "max" | "ultra")
                            {
                                continue;
                            }
                            ui.selectable_value(
                                &mut self.panels.reasoning_effort,
                                level.clone(),
                                level,
                            );
                        }
                    });
            });
        }
        let prompt_on = self.is_mode_prompt_enabled(&self.mode);
        let prompt_btn = if prompt_on {
            egui::Button::new(egui::RichText::new("提示词 ✓").small().color(theme::ACCENT))
                .fill(theme::ACCENT_SOFT)
                .stroke(egui::Stroke::new(1.0, theme::ACCENT_BORDER))
        } else {
            egui::Button::new(egui::RichText::new("提示词 ✕").small().color(theme::WARNING))
                .fill(theme::WARNING_SOFT)
                .stroke(egui::Stroke::new(1.0, theme::WARNING))
        };
        if ui
            .add(prompt_btn)
            .on_hover_text("查看当前模式的默认系统提示词，并选择是否启用")
            .clicked()
        {
            self.prompt_viewer_open = !self.prompt_viewer_open;
        }
    }

    fn is_mode_prompt_enabled(&self, mode: &str) -> bool {
        !self.mode_prompt_disabled.contains(mode)
    }

    fn save_current_ui_preferences(&self) -> Result<(), String> {
        let mut disabled: Vec<String> = self.mode_prompt_disabled.iter().cloned().collect();
        disabled.sort();
        save_ui_preferences(&UiPreferences {
            scale: self.ui_scale,
            default_mode: self.default_mode.clone(),
            onboarding_done: self.onboarding_done,
            mode_prompt_disabled: disabled,
        })
    }

    fn render_prompt_viewer(&mut self, ctx: &egui::Context) {
        if !self.prompt_viewer_open {
            return;
        }
        let mode_label = MODES
            .iter()
            .find(|(m, _)| *m == self.mode)
            .map(|(_, label)| *label)
            .unwrap_or("Agent");
        let mut open = self.prompt_viewer_open;
        let mut enabled = self.is_mode_prompt_enabled(&self.mode);
        let prompt_text = self
            .mode_prompts
            .get(&self.mode)
            .cloned()
            .unwrap_or_else(|| "正在加载当前模式的默认提示词…".to_owned());
        let locked = self.busy || self.pending.is_some();

        egui::Window::new(format!("{mode_label} 模式默认提示词"))
            .id(egui::Id::unique("mode-prompt-viewer-window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(540.0)
            .default_height(400.0)
            .show(ctx, |ui| {
                ui.add_enabled_ui(!locked, |ui| {
                    if ui
                        .checkbox(
                            &mut enabled,
                            format!("在「{mode_label}」模式中启用默认系统提示词"),
                        )
                        .changed()
                    {
                        if enabled {
                            self.mode_prompt_disabled.remove(&self.mode);
                        } else {
                            self.mode_prompt_disabled.insert(self.mode.clone());
                        }
                        if let Err(err) = self.save_current_ui_preferences() {
                            self.error = format!("提示词偏好未能保存：{err}");
                        }
                    }
                });
                ui.label(
                    egui::RichText::new(if enabled {
                        "当前已启用：发送消息时会自动附带下方模式角色与行为提示词。"
                    } else {
                        "当前已关闭：发送消息时不再注入下方模式默认提示词，仅保留你的输入、已选技能与核心安全/工具规则。"
                    })
                    .small()
                    .color(theme::MUTED),
                );
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .id_salt(("mode-prompt-body", &self.mode))
                    .max_height((ui.available_height() - 42.0).max(160.0))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let mut buf = prompt_text.clone();
                        ui.add_sized(
                            [ui.available_width(), ui.available_height().max(160.0)],
                            egui::TextEdit::multiline(&mut buf)
                                .font(egui::FontId::proportional(13.0))
                                .interactive(false),
                        );
                    });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.small_button("复制提示词").clicked() {
                        ui.ctx().copy_text(prompt_text.clone());
                        self.status = "已复制当前模式提示词".to_owned();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("关闭").clicked() {
                            self.prompt_viewer_open = false;
                        }
                    });
                });
            });
        if !open {
            self.prompt_viewer_open = false;
        }
    }

    fn render_composer_details(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if let Some(rate) = nonnegative_number(&self.panels.usage["rate"]) {
                ui.label(format!("速率 {rate:.1} tok/s"));
            } else if self.busy {
                ui.label("速率：统计中");
            }
            if let Some(input) = self.panels.usage["input"].as_u64() {
                ui.label(format!("输入 {input} tok"));
            }
            if let Some(limit) = self.panels.usage["limit"].as_u64() {
                if limit > 0 {
                    ui.label(format!(
                        "上下文 {:.0}%",
                        self.panels.usage["input"].as_u64().unwrap_or(0) as f64 * 100.0
                            / limit as f64
                    ));
                }
            }
            if self.panels.usage["cached"].is_number() {
                ui.label(format!("缓存 {} tok", self.panels.usage["cached"]));
            }
        });
        if !self.panels.attachments.is_empty() {
            let mut remove = None;
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(7.0, 4.0);
                ui.spacing_mut().interact_size = egui::vec2(18.0, 22.0);
                ui.spacing_mut().button_padding = egui::vec2(5.0, 2.0);
                let max_name_width = (ui.available_width() - 45.0).clamp(30.0, 180.0);
                let font = egui::TextStyle::Small.resolve(ui.style());
                ui.horizontal_wrapped(|ui| {
                    for (i, path) in self.panels.attachments.iter().enumerate() {
                        let name = attachment_name(path);
                        let width = ui
                            .painter()
                            .layout_no_wrap(name.into(), font.clone(), theme::INK)
                            .size()
                            .x
                            .min(max_name_width)
                            .ceil();
                        ui.allocate_ui_with_layout(
                            egui::vec2(width + 40.0, 24.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                egui::Frame::new()
                                    .fill(theme::SUBTLE)
                                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                                    .corner_radius(egui::CornerRadius::same(10))
                                    .inner_margin(egui::Margin::symmetric(5, 2))
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        if ui
                                            .small_button("×")
                                            .on_hover_text(format!("移除 {name}"))
                                            .clicked()
                                        {
                                            remove = Some(i);
                                        }
                                        ui.add_sized(
                                            [width, 18.0],
                                            egui::Label::new(egui::RichText::new(name).small())
                                                .truncate(),
                                        )
                                        .on_hover_text(name);
                                    });
                            },
                        );
                    }
                });
            });
            if let Some(index) = remove {
                let path = self.panels.attachments.remove(index);
                self.uploaded_sizes.remove(&path);
                self.attachment_warning.clear();
            }
        }
        if self.attachment_upload.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.small("正在添加附件，完成后即可发送。");
            });
        }
        if !self.attachment_warning.is_empty() {
            ui.colored_label(theme::WARNING, &self.attachment_warning);
        }
        if !self.panels.selected_skills.is_empty() {
            ui.label(format!(
                "本轮技能：{}",
                self.panels
                    .selected_skills
                    .iter()
                    .filter_map(|s| s["name"].as_str())
                    .collect::<Vec<_>>()
                    .join("、")
            ));
        }
        if !self.error.is_empty() {
            ui.colored_label(theme::ERROR, &self.error);
        }
        if self.session_archived() {
            ui.small("此会话已归档，恢复后可继续发送消息。");
        }
    }

    fn composer_enter_pressed(ui: &egui::Ui, input_id: egui::Id) -> bool {
        let ime_id = input_id.with("ime-composing");
        if !ui.memory(|memory| memory.has_focus(input_id)) || !ui.input(|input| input.focused) {
            ui.data_mut(|data| data.remove::<bool>(ime_id));
            return false;
        }

        let mut composing = ui.data(|data| data.get_temp::<bool>(ime_id).unwrap_or(false));
        // Enter can arrive in the same frame as an IME commit. In that frame it
        // belongs to the candidate picker, even if composition has just ended.
        let mut ime_handled = composing;
        let enter = ui.input(|input| {
            let mut enter = false;
            for event in &input.events {
                match event {
                    egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) => {
                        composing = !text.is_empty();
                        ime_handled |= composing;
                    }
                    egui::Event::Ime(egui::ImeEvent::Commit(text)) => {
                        composing = false;
                        ime_handled |= !text.is_empty();
                    }
                    #[allow(deprecated)]
                    egui::Event::Ime(egui::ImeEvent::Disabled) => composing = false,
                    egui::Event::Key {
                        key: egui::Key::Enter,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if modifiers.matches_exact(egui::Modifiers::NONE) => enter = true,
                    _ => {}
                }
            }
            enter
        });
        ui.data_mut(|data| data.insert_temp(ime_id, composing));
        enter && !ime_handled
    }

    fn render_footer(&mut self, ui: &mut egui::Ui) -> egui::Response {
        let can_start = !self.busy
            && !self.project_switching
            && !self.archive_loading
            && !self.session_archived()
            && !self.panels.mutating()
            && self.pending.is_none()
            && !self.pending_loading
            && !self.pending_error
            && !self.profile.is_empty()
            && self.attachment_upload.is_none();
        let drag_hover = self.can_add_agent_attachment()
            && ui.input(|input| !input.raw.hovered_files.is_empty());
        let mut composer = egui::Frame::new()
            .fill(theme::SURFACE)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(16))
            .shadow(egui::Shadow {
                offset: [0, 2],
                blur: 8,
                spread: 0,
                color: egui::Color32::from_black_alpha(10),
            })
            .inner_margin(egui::Margin::symmetric(14, 10))
            .begin(ui);
        const INPUT_MIN_HEIGHT: f32 = 52.0;
        const INPUT_MAX_HEIGHT: f32 = 78.0;
        let (input, enter_pressed) = egui::ScrollArea::vertical()
            .id_salt("composer-text")
            .max_height(INPUT_MAX_HEIGHT)
            // The reading column measures from zero height; keep the editor's
            // own scroll viewport nonzero or it cannot receive pointer input.
            .min_scrolled_height(INPUT_MAX_HEIGHT)
            .auto_shrink([false, false])
            .show(&mut composer.content_ui, |ui| {
                let input_id = ui.make_persistent_id("message-input");
                let enter_pressed = Self::composer_enter_pressed(ui, input_id);
                let response = ui.add(
                    egui::TextEdit::multiline(&mut self.prompt)
                        .id(input_id)
                        .return_key(egui::KeyboardShortcut::new(
                            egui::Modifiers::SHIFT,
                            egui::Key::Enter,
                        ))
                        .font(egui::FontId::proportional(14.0))
                        .frame(egui::Frame::NONE)
                        .min_size(egui::vec2(0.0, INPUT_MIN_HEIGHT))
                        .desired_width(f32::INFINITY)
                        .desired_rows(2)
                        .hint_text(if drag_hover {
                            "松开鼠标即可添加附件（发送前可移除）"
                        } else if self.busy {
                            "输入要交给 Agent 的补充内容…"
                        } else {
                            "输入问题或描述你想完成的任务…"
                        }),
                );
                (response, enter_pressed)
            })
            .inner;
        let enter_pressed = enter_pressed && input.has_focus();
        let ui_composer = &mut composer.content_ui;
        ui_composer.separator();
        ui_composer.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(7.0, 5.0);
            ui.spacing_mut().interact_size.y = 32.0;
            ui.spacing_mut().button_padding = egui::vec2(8.0, 5.0);
            if self.mode == "agent" {
                if ui
                    .add_enabled(
                        self.can_add_agent_attachment(),
                        egui::Button::new("＋").min_size(egui::vec2(34.0, 34.0)),
                    )
                    .on_hover_text("添加 PDF、图片、Office 文档、文本或代码附件")
                    .clicked()
                {
                    self.add_agent_attachments(AttachmentSelection::PickFiles);
                }
            }
            self.render_composer_options(ui);
            let has_text = !self.prompt.trim().is_empty();
            if !self.busy {
                let has_content = has_text || self.has_agent_attachments();
                let ready = can_start && has_content;
                let send = ui
                    .add_enabled(
                        ready,
                        egui::Button::new(egui::RichText::new("↑").strong().color(if ready {
                            egui::Color32::WHITE
                        } else {
                            theme::MUTED
                        }))
                        .fill(if ready { theme::ACCENT } else { theme::SUBTLE })
                        .stroke(egui::Stroke::new(
                            1.0,
                            if ready { theme::ACCENT } else { theme::BORDER },
                        ))
                        .min_size(egui::vec2(36.0, 36.0))
                        .corner_radius(egui::CornerRadius::same(18)),
                    )
                    .on_hover_text("发送（Enter）")
                    .clicked();
                if ready && (send || enter_pressed) {
                    self.send_prompt();
                }
                if self.profile.is_empty() && ui.small_button("先配置模型").clicked() {
                    self.panels.page = Page::Settings;
                }
            } else {
                if ui
                    .add_enabled(
                        self.continue_after_stop.is_none(),
                        egui::Button::new(egui::RichText::new("停止").color(theme::ERROR))
                            .fill(theme::ERROR_SOFT)
                            .stroke(egui::Stroke::new(1.0, theme::ERROR))
                            .min_size(egui::vec2(60.0, 30.0)),
                    )
                    .clicked()
                {
                    self.command_tx.send(CommandMessage::Stop).ok();
                    self.status = "正在停止…".into();
                }
                let can_supplement = has_text && self.continue_after_stop.is_none();
                let supplement = ui
                    .add_enabled(
                        can_supplement,
                        theme::primary_button("发送补充").min_size(egui::vec2(76.0, 30.0)),
                    )
                    .clicked();
                if can_supplement && (supplement || enter_pressed) {
                    self.send_supplement();
                }
                if ui
                    .add_enabled(
                        has_text && self.continue_after_stop.is_none(),
                        egui::Button::new("停止并补充").min_size(egui::vec2(90.0, 30.0)),
                    )
                    .clicked()
                {
                    self.request_stop_and_continue();
                }
            }
        });
        if input.has_focus() || drag_hover {
            composer.frame.stroke = egui::Stroke::new(1.5, theme::ACCENT);
        }
        composer.end(ui)
    }

    fn render_footer_details(&mut self, ui: &mut egui::Ui) {
        if self.continue_after_stop.is_some() {
            ui.small("停止并补充已排队；若连接中断、停止未确认或仍有待处理任务，内容会留在输入框，不会自动发送。");
        }
        if self.pending_loading {
            ui.small("正在确认该会话是否有待审批/恢复任务；完成检查前不能发送新任务。");
        }
        if self.pending_error {
            ui.horizontal(|ui| {
                ui.colored_label(
                    theme::WARNING,
                    "未能确认会话状态；为避免重复任务，发送已暂停。",
                );
                if ui.button("重新检查待处理任务").clicked() {
                    self.load_pending();
                }
            });
        }
        self.render_composer_details(ui);
    }
    fn request_onboarding_settings(&mut self) {
        let id = self.onboarding.next_request_id();
        self.command_tx
            .send(CommandMessage::Api(ApiRequest {
                id,
                key: "onboarding_settings".into(),
                path: "/api/settings".into(),
                query: vec![],
                action: ApiAction::Get,
            }))
            .ok();
    }

    fn complete_onboarding_skip(&mut self) {
        self.onboarding.open = false;
        self.onboarding.saving = false;
        self.onboarding.api_key.clear();
        self.onboarding.error.clear();
        self.onboarding_done = true;
        self.default_mode = normalize_mode(&self.onboarding.preferred_mode).to_owned();
        let _ = self.save_current_ui_preferences();
        let target_mode = self.default_mode.clone();
        self.set_mode(&target_mode);
        self.status = "已跳过 API Key 配置，可在左下角「⚙ 设置」中随时添加".to_owned();
    }

    fn render_shell(&mut self, ui: &mut egui::Ui) {
        if self.onboarding.open {
            let mut action = OnboardingAction::None;
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(theme::CANVAS)
                        .inner_margin(egui::Margin::symmetric(20, 16)),
                )
                .show(ui, |ui| {
                    action = self.onboarding.render(ui, self.profiles.len());
                });
            match action {
                OnboardingAction::None => {}
                OnboardingAction::ReloadSettings => self.request_onboarding_settings(),
                OnboardingAction::Skip => self.complete_onboarding_skip(),
                OnboardingAction::SaveAndStart => match self.onboarding.build_save_payload() {
                    Ok((_id, payload)) => {
                        self.onboarding.saving = true;
                        self.onboarding.error.clear();
                        let req_id = self.onboarding.next_request_id();
                        if self
                            .command_tx
                            .send(CommandMessage::Api(ApiRequest {
                                id: req_id,
                                key: "onboarding_save".into(),
                                path: "/api/settings".into(),
                                query: vec![],
                                action: ApiAction::Post(payload),
                            }))
                            .is_err()
                        {
                            self.onboarding.saving = false;
                            self.onboarding.error =
                                "无法连接本机设置服务，请重试或暂时跳过。".to_owned();
                        }
                    }
                    Err(error) => {
                        self.onboarding.error = error;
                    }
                },
            }
            return;
        }
        let nav = egui::Panel::left("navigation")
            .resizable(true)
            .default_size(216.0)
            .size_range(196.0..=280.0)
            .frame(
                egui::Frame::new()
                    .fill(theme::RAIL)
                    .inner_margin(egui::Margin::symmetric(12, 14)),
            )
            .show(ui, |ui| self.render_navigation(ui));
        const SIDEBAR_BREAKPOINT: f32 = 820.0;
        if nav.inner && ui.available_width() < SIDEBAR_BREAKPOINT {
            self.panels.file_pane = false;
        }
        let header = egui::Panel::top("workbench-header")
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .inner_margin(egui::Margin::symmetric(16, 6)),
            )
            .show(ui, |ui| self.render_workbench_header(ui));
        ui.painter().hline(
            header.response.rect.x_range(),
            header.response.rect.bottom(),
            egui::Stroke::new(1.0, theme::BORDER),
        );
        let locked =
            self.busy || self.pending.is_some() || self.panels.mutating() || self.project_switching;

        let available_width = ui.available_width();
        let files_take_center = self.panels.file_pane && available_width < SIDEBAR_BREAKPOINT;
        if self.panels.file_pane && !files_take_center {
            let preview_open = self.panels.has_file_preview();
            let minimum_width = if preview_open { 420.0 } else { 240.0 };
            let maximum_width = (available_width - 340.0).max(minimum_width);
            let default_width = if preview_open { 600.0 } else { 290.0 };
            // Keep independent sizes so opening a preview never permanently widens the browser.
            egui::Panel::right(if preview_open {
                "quick-file-preview"
            } else {
                "quick-files"
            })
            .resizable(true)
            .default_size(default_width)
            .size_range(minimum_width..=maximum_width)
            .frame(
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .inner_margin(egui::Margin::same(12)),
            )
            .show(ui, |ui| {
                ui.label(egui::RichText::new("项目文件").strong());
                self.panels.render_files(ui, &self.command_tx, locked);
            });
        }
        let page = self.panels.page;
        if !files_take_center && page == Page::Conversation {
            if self.mode == "agent" {
                // Winit reports file drops to the window, without a drop position.
                let dropped = ui.input_mut(|input| std::mem::take(&mut input.raw.dropped_files));
                if !dropped.is_empty() {
                    self.add_agent_attachments(AttachmentSelection::Dropped(
                        dropped.iter().map(|file| file.path().to_owned()).collect(),
                    ));
                }
            }
            let height_id = ui.scope_id().with("composer-card-height");
            let measured_height = ui.data_mut(|data| data.get_temp::<f32>(height_id));
            let card_height = measured_height.unwrap_or_else(|| {
                if ui.available_width() < 690.0 {
                    236.0
                } else {
                    204.0
                }
            });
            let details_height = if self.continue_after_stop.is_some()
                || self.pending_loading
                || self.pending_error
                || !self.error.is_empty()
                || !self.panels.attachments.is_empty()
                || self.attachment_upload.is_some()
                || !self.attachment_warning.is_empty()
                || !self.panels.selected_skills.is_empty()
            {
                68.0
            } else if self.busy || !self.panels.usage.is_null() || self.session_archived() {
                44.0
            } else {
                0.0
            };
            const VERTICAL_MARGIN: i8 = 6;
            let gap = if details_height > 0.0 {
                ui.spacing().item_spacing.y
            } else {
                0.0
            };
            egui::Panel::bottom("conversation-composer")
                .resizable(false)
                .exact_size(card_height + details_height + gap + 2.0 * f32::from(VERTICAL_MARGIN))
                .frame(
                    egui::Frame::new()
                        .fill(theme::CANVAS)
                        .inner_margin(egui::Margin::symmetric(16, VERTICAL_MARGIN)),
                )
                .show(ui, |ui| {
                    let footer_bottom = ui.available_rect_before_wrap().bottom();
                    theme::reading_column(ui, |ui| {
                        // The toolbar can wrap. Use its measured card height to
                        // anchor the input and controls, with details above them.
                        let top = ui.next_widget_position().y;
                        let footer_top = (footer_bottom - card_height).max(top);
                        let details_height = details_height.min(footer_top - top - gap);
                        if details_height >= 16.0 {
                            ui.allocate_ui_with_layout(
                                egui::vec2(ui.available_width(), details_height),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    egui::ScrollArea::vertical()
                                        .id_salt("composer-details")
                                        .max_height(details_height)
                                        .auto_shrink([false, true])
                                        .show(ui, |ui| self.render_footer_details(ui));
                                },
                            );
                        }
                        ui.add_space((footer_top - ui.next_widget_position().y).max(0.0));
                        let height = ui
                            .push_id("composer-card", |ui| self.render_footer(ui))
                            .inner
                            .rect
                            .height();
                        if measured_height.is_none_or(|previous| (previous - height).abs() > 0.5) {
                            ui.data_mut(|data| data.insert_temp(height_id, height));
                            ui.ctx().request_repaint();
                        }
                    });
                });
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::CANVAS)
                    .inner_margin(egui::Margin::symmetric(16, 12)),
            )
            .show(ui, |ui| {
                if files_take_center {
                    ui.heading("项目文件");
                    self.panels.render_files(ui, &self.command_tx, locked);
                } else if page == Page::Conversation {
                    self.render_messages(ui);
                } else if page == Page::Ssh {
                    self.panels.render_ssh(ui, &self.command_tx);
                    if let Some(snippet) = self.panels.ssh.send_to_ai_pending.take() {
                        if !self.prompt.is_empty() && !self.prompt.ends_with('\n') {
                            self.prompt.push('\n');
                        }
                        self.prompt.push_str(&snippet);
                        self.panels.page = Page::Conversation;
                        self.status = "已把远程终端输出填入对话输入框".to_owned();
                    }
                } else {
                    let old_scale = self.ui_scale;
                    let old_mode = self.default_mode.clone();
                    let mut reopen_onboarding = false;
                    self.panels.render(
                        ui,
                        &self.command_tx,
                        locked,
                        &mut self.ui_scale,
                        &mut self.default_mode,
                        &mut reopen_onboarding,
                    );
                    if self.ui_scale != old_scale || self.default_mode != old_mode {
                        self.default_mode = normalize_mode(&self.default_mode).to_owned();
                        if self.ui_scale != old_scale {
                            ui.ctx().set_zoom_factor(self.ui_scale);
                        }
                        if let Err(error) = self.save_current_ui_preferences() {
                            self.panels.error = format!("界面偏好未能保存：{error}");
                        }
                    }
                    if reopen_onboarding {
                        self.onboarding.preferred_mode = self.default_mode.clone();
                        self.onboarding.error.clear();
                        self.onboarding.open = true;
                        self.request_onboarding_settings();
                    }
                }
            });
        self.render_prompt_viewer(ui.ctx());
    }
}

impl eframe::App for NativeWorkbench {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.receive_events();
        if self.last_state_refresh.elapsed() > Duration::from_secs(60) {
            self.command_tx
                .send(CommandMessage::RefreshState {
                    mode: self.mode.clone(),
                })
                .ok();
            self.last_state_refresh = Instant::now();
        }
        self.panels.sync_scope(&self.mode, self.session.as_deref());
        self.panels.tick(&self.command_tx);
        self.render_shell(ui);

        let refresh_after = if self.busy || self.panels.wants_live_update() {
            Duration::from_secs(1)
        } else {
            Duration::from_secs(60).saturating_sub(self.last_state_refresh.elapsed())
        };
        ui.ctx().request_repaint_after(refresh_after);
    }
}

fn main() -> eframe::Result {
    let root = find_project_root()
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        system_font_fallback: true,
        viewport: egui::ViewportBuilder::default()
            .with_title("Astro Agent 原生工作台")
            .with_inner_size([1280.0, 820.0])
            .with_drag_and_drop(true)
            .with_min_inner_size([800.0, 600.0]),
        ..Default::default()
    };

    let prefs = load_ui_preferences();
    let ui_scale = prefs.scale;
    eframe::run_native(
        "Astro Agent 原生工作台",
        options,
        Box::new(move |creation_context| {
            theme::install(&creation_context.egui_ctx);
            creation_context.egui_ctx.set_zoom_factor(ui_scale);
            let (command_tx, event_rx) = network::start(root, creation_context.egui_ctx.clone());
            Ok(Box::new(NativeWorkbench::new_with_prefs(
                command_tx, event_rx, prefs,
            )))
        }),
    )
}

#[derive(Clone, Debug, PartialEq)]
struct UiPreferences {
    scale: f32,
    default_mode: String,
    onboarding_done: bool,
    mode_prompt_disabled: Vec<String>,
}

impl Default for UiPreferences {
    fn default() -> Self {
        Self {
            scale: 0.95,
            default_mode: "agent".to_owned(),
            onboarding_done: false,
            mode_prompt_disabled: Vec::new(),
        }
    }
}

fn normalize_mode(mode: &str) -> &'static str {
    match mode {
        "chat" => "chat",
        "research" => "research",
        "code" => "code",
        _ => "agent",
    }
}

fn ui_preferences_path() -> Option<PathBuf> {
    env::var_os("APPDATA")
        .or_else(|| env::var_os("LOCALAPPDATA"))
        .map(PathBuf::from)
        .map(|base| base.join("AstroAgent").join("native-ui.json"))
}

fn parse_ui_preferences(contents: &str) -> UiPreferences {
    let Ok(value) = serde_json::from_str::<Value>(contents) else {
        return UiPreferences::default();
    };
    UiPreferences {
        scale: value["scale"]
            .as_f64()
            .map(nearest_ui_scale)
            .unwrap_or(0.95),
        default_mode: value["default_mode"]
            .as_str()
            .map(normalize_mode)
            .unwrap_or("agent")
            .to_owned(),
        onboarding_done: value["onboarding_done"].as_bool().unwrap_or(false),
        mode_prompt_disabled: value["mode_prompt_disabled"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| normalize_mode(s).to_owned()))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn load_ui_preferences() -> UiPreferences {
    let Some(path) = ui_preferences_path() else {
        return UiPreferences::default();
    };
    let Ok(contents) = std::fs::read_to_string(path) else {
        return UiPreferences::default();
    };
    parse_ui_preferences(&contents)
}

fn nearest_ui_scale(scale: f64) -> f32 {
    [0.85_f32, 0.90, 0.95, 1.0, 1.05, 1.10, 1.15, 1.20]
        .into_iter()
        .min_by(|left, right| {
            ((*left as f64 - scale).abs()).total_cmp(&((*right as f64 - scale).abs()))
        })
        .unwrap_or(0.95)
}

fn save_ui_preferences(prefs: &UiPreferences) -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }
    let path = ui_preferences_path().ok_or("找不到当前用户的配置目录")?;
    let parent = path.parent().ok_or("界面设置路径无效")?;
    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    std::fs::write(
        path,
        serde_json::to_vec(&json!({
            "scale": nearest_ui_scale(prefs.scale as f64),
            "default_mode": normalize_mode(&prefs.default_mode),
            "onboarding_done": prefs.onboarding_done,
            "mode_prompt_disabled": prefs.mode_prompt_disabled,
        }))
        .map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())
}

fn find_project_root() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(current) = env::current_dir() {
        candidates.push(current);
    }
    if let Ok(executable) = env::current_exe() {
        if let Some(parent) = executable.parent() {
            candidates.push(parent.to_path_buf());
        }
    }

    for candidate in candidates {
        for ancestor in candidate.ancestors() {
            if ancestor.join("workspace.py").is_file() && ancestor.join("启动.bat").is_file() {
                return Some(ancestor.to_path_buf());
            }
        }
    }
    None
}

fn message_from_value(value: &Value) -> Option<ChatMessage> {
    let role = value["role"].as_str()?.to_owned();
    let text = if role == "assistant" {
        value["markdown"]
            .as_str()
            .or_else(|| value["text"].as_str())
            .unwrap_or("历史回复缺少 Markdown 原文，请重试。")
            .to_owned()
    } else {
        value["text"].as_str().unwrap_or_default().to_owned()
    };
    Some(ChatMessage {
        role,
        text,
        details: value["details"].clone(),
    })
}

fn pretty_json(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

fn single_decision_value(interaction: &Value, decision: Value) -> Value {
    if interaction["protocol"] == "per_call" {
        decision
    } else {
        json!({"decisions": [decision]})
    }
}

fn make_approval_decision(
    choice: &str,
    action: &Value,
    edited_args: Option<&String>,
    note: Option<&String>,
) -> Result<Value, String> {
    let allowed = action["allowed_decisions"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| vec![json!("approve"), json!("edit"), json!("reject")]);
    if !allowed.iter().any(|value| value.as_str() == Some(choice)) {
        return Err("该操作不支持所选的审批决策。".to_owned());
    }

    let mut decision = json!({"type": choice});
    match choice {
        "edit" => {
            let args_text = edited_args.ok_or_else(|| "缺少修改后的参数".to_owned())?;
            let args: Value = serde_json::from_str(args_text)
                .map_err(|error| format!("修改后的参数 JSON 无效：{error}"))?;
            if !args.is_object() {
                return Err("修改后的参数必须是 JSON 对象。".to_owned());
            }
            decision["edited_action"] = json!({"name": action["name"], "args": args});
        }
        "reject" => {
            let reason = note
                .map(String::as_str)
                .filter(|text| !text.trim().is_empty())
                .unwrap_or("用户拒绝执行；不要重复提交此操作。");
            decision["message"] = json!(reason);
        }
        "respond" => {
            let message = note.map(String::as_str).unwrap_or_default().trim();
            if message.is_empty() {
                return Err("请填写回复内容。".to_owned());
            }
            decision["message"] = json!(message);
        }
        _ => {}
    }
    Ok(decision)
}
