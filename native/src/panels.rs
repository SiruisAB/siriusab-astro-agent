//! Native feature pages. All mutations go through the same validated backend as the web UI.
mod advisor;
mod experiments;
mod files_skills;
mod memory;
mod settings;
pub mod ssh;

use crate::{
    network::{ApiAction, ApiRequest, CommandMessage},
    pretty_json,
};
use eframe::egui;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    sync::mpsc::Sender,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Page {
    #[default]
    Conversation,
    Files,
    Skills,
    Memory,
    Knowledge,
    Experiments,
    Subagents,
    Advisor,
    Ssh,
    Settings,
    Activity,
}

pub const PAGES: [(Page, &str); 11] = [
    (Page::Conversation, "对话"),
    (Page::Files, "工作区文件"),
    (Page::Skills, "技能"),
    (Page::Memory, "会话记忆"),
    (Page::Knowledge, "科研知识"),
    (Page::Experiments, "实验记录"),
    (Page::Subagents, "子 Agent"),
    (Page::Advisor, "网页顾问"),
    (Page::Ssh, "远程终端 (SSH)"),
    (Page::Settings, "设置"),
    (Page::Activity, "执行记录"),
];

pub struct Panels {
    pub page: Page,
    pub file_pane: bool,
    pub attachments: Vec<String>,
    pub selected_skills: Vec<Value>,
    pub reasoning_effort: String,
    pub usage: Value,
    pub activity: VecDeque<Value>,
    pub notice: String,
    pub error: String,
    pub mode: String,
    pub sid: String,
    data: HashMap<String, Value>,
    pending: HashMap<String, (u64, bool)>,
    counter: u64,
    files: files_skills::Files,
    skills: files_skills::Skills,
    settings: settings::Settings,
    memory: memory::Memory,
    knowledge: memory::Knowledge,
    experiments: experiments::Experiments,
    advisor: advisor::Advisor,
    pub ssh: ssh::SshWorkspace,
}

impl Default for Panels {
    fn default() -> Self {
        Self {
            page: Page::Conversation,
            file_pane: false,
            attachments: Vec::new(),
            selected_skills: Vec::new(),
            reasoning_effort: "none".to_owned(),
            usage: Value::Null,
            activity: VecDeque::new(),
            notice: String::new(),
            error: String::new(),
            mode: "agent".to_owned(),
            sid: String::new(),
            data: HashMap::new(),
            pending: HashMap::new(),
            counter: 0,
            files: Default::default(),
            skills: Default::default(),
            settings: Default::default(),
            memory: Default::default(),
            knowledge: Default::default(),
            experiments: experiments::Experiments::new(),
            advisor: Default::default(),
            ssh: Default::default(),
        }
    }
}

impl Panels {
    pub fn reset_project(&mut self) {
        // Keep request identifiers monotonic and preserve active SSH tabs across local project switches.
        let counter = self.counter;
        let file_pane = self.file_pane;
        let ssh = std::mem::take(&mut self.ssh);
        *self = Self::default();
        self.counter = counter;
        self.file_pane = file_pane;
        self.ssh = ssh;
    }

    pub fn wants_live_update(&self) -> bool {
        self.page == Page::Advisor && !self.sid.is_empty()
    }

    pub fn tick(&mut self, tx: &Sender<CommandMessage>) {
        if !self.wants_live_update() {
            return;
        }
        let now = Instant::now();
        if self.advisor.next_status_poll.is_none_or(|due| now >= due) {
            self.advisor.next_status_poll = Some(now + std::time::Duration::from_secs(1));
            if !self.loading("advisor_jobs") {
                self.session_get(tx, "advisor_jobs", "web-advisors");
            }
            if !self.loading("advisor_locks") {
                self.get(tx, "advisor_locks", "/api/web-advisors/locks", vec![]);
            }
            if !self.advisor.job.is_empty() && !self.loading("advisor_detail") {
                self.load_advisor_detail(tx);
            }
        }
        if self.advisor.preview && self.advisor.next_image_poll.is_none_or(|due| now >= due) {
            self.advisor.next_image_poll = Some(now + std::time::Duration::from_secs(2));
            if !self.advisor.job.is_empty() && !self.loading("advisor_image") {
                let path = self.session_path(&format!(
                    "web-advisors/{}/preview",
                    segment(&self.advisor.job)
                ));
                self.post(
                    tx,
                    "advisor_image",
                    &path,
                    self.owner_query(),
                    json!({"confirmed":true}),
                );
            }
        }
    }

    pub fn sync_scope(&mut self, mode: &str, sid: Option<&str>) {
        let sid = sid.unwrap_or_default();
        if self.mode == mode && self.sid == sid {
            return;
        }
        self.mode = mode.to_owned();
        self.sid = sid.to_owned();
        self.data.retain(|key, _| global_key(key));
        self.pending.retain(|key, _| global_key(key));
        self.memory = Default::default();
        self.knowledge = Default::default();
        self.experiments = experiments::Experiments::new();
        self.experiments.scope = if sid.is_empty() {
            "unlinked"
        } else {
            "session"
        }
        .into();
        self.advisor = Default::default();
        self.activity.clear();
        self.usage = Value::Null;
        self.attachments.clear();
        self.error.clear();
    }

    pub fn mutating(&self) -> bool {
        self.pending.values().any(|(_, write)| *write)
    }
    pub fn has_file_preview(&self) -> bool {
        !self.files.selected.is_empty()
    }
    pub fn loading(&self, key: &str) -> bool {
        self.pending.contains_key(key)
    }
    fn value(&self, key: &str) -> Value {
        self.data.get(key).cloned().unwrap_or(Value::Null)
    }
    fn owner_query(&self) -> Vec<(String, String)> {
        vec![("mode".into(), self.mode.clone())]
    }
    fn session_path(&self, suffix: &str) -> String {
        format!("/api/sessions/{}/{}", segment(&self.sid), suffix)
    }
    pub fn next_request_id(&mut self, key: &str) -> u64 {
        self.counter += 1;
        let id = self.counter;
        self.pending.insert(key.into(), (id, false));
        self.error.clear();
        id
    }
    fn request(
        &mut self,
        tx: &Sender<CommandMessage>,
        key: &str,
        path: String,
        query: Vec<(String, String)>,
        action: ApiAction,
    ) {
        self.counter += 1;
        let id = self.counter;
        let write = !matches!(action, ApiAction::Get);
        self.pending.insert(key.into(), (id, write));
        self.error.clear();
        if tx
            .send(CommandMessage::Api(ApiRequest {
                id,
                key: key.into(),
                path,
                query,
                action,
            }))
            .is_err()
        {
            self.pending.remove(key);
            self.error = "网络工作线程已退出，请重新启动原生工作台".into();
        }
    }
    fn get(
        &mut self,
        tx: &Sender<CommandMessage>,
        key: &str,
        path: &str,
        query: Vec<(String, String)>,
    ) {
        self.request(tx, key, path.into(), query, ApiAction::Get);
    }
    fn post(
        &mut self,
        tx: &Sender<CommandMessage>,
        key: &str,
        path: &str,
        query: Vec<(String, String)>,
        payload: Value,
    ) {
        if self.loading(key) {
            return;
        }
        self.request(tx, key, path.into(), query, ApiAction::Post(payload));
    }
    fn session_get(&mut self, tx: &Sender<CommandMessage>, key: &str, suffix: &str) {
        if self.sid.is_empty() {
            return;
        }
        self.get(tx, key, &self.session_path(suffix), self.owner_query());
    }
    fn session_post(
        &mut self,
        tx: &Sender<CommandMessage>,
        key: &str,
        suffix: &str,
        payload: Value,
    ) {
        if self.sid.is_empty() {
            return;
        }
        self.post(
            tx,
            key,
            &self.session_path(suffix),
            self.owner_query(),
            payload,
        );
    }

    pub fn receive(
        &mut self,
        id: u64,
        key: String,
        result: Result<Value, String>,
        tx: &Sender<CommandMessage>,
    ) -> bool {
        if self.pending.get(&key).map(|(expected, _)| *expected) != Some(id) {
            return false;
        }
        self.pending.remove(&key);
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                if key == "advisor_image" {
                    self.advisor.preview = false;
                    self.advisor.texture = None;
                }
                if key.starts_with("ssh_") {
                    self.handle_ssh_api_result(&key, &Err(error.clone()), tx);
                    if !key.starts_with("ssh_sftp_list:") {
                        self.error = error;
                    }
                    return false;
                }
                self.error = error;
                return false;
            }
        };
        if value["cancelled"] == true {
            self.notice = "操作已取消".into();
            return false;
        }
        if key.starts_with("ssh_") {
            self.handle_ssh_api_result(&key, &Ok(value), tx);
            return false;
        }
        let mut refresh = false;
        match key.as_str() {
            "settings" | "settings_save" => {
                self.settings.load(&value);
                if key == "settings_save" {
                    refresh = true;
                    self.notice = if value["restart_required"] == true {
                        format!(
                            "设置已保存；端口 {} 下次重启后端时生效，当前连接保持不变。",
                            value["port"]
                        )
                    } else {
                        "设置已保存，下一轮生效；密钥输入已清空。".into()
                    };
                }
                self.data.insert("settings".into(), value.clone());
            }
            "skills" => {
                let rows = rows(&value["skills"]);
                self.selected_skills.retain(|entry| {
                    rows.iter().any(|item| {
                        item["enabled"] == true
                            && item["name"] == entry["name"]
                            && item["checksum"] == entry["checksum"]
                    })
                });
            }
            "skill_detail" => self.skills.detail = value.clone(),
            "skill_toggle" | "skill_import" => {
                self.notice = if key == "skill_import" {
                    "技能已导入，默认禁用；请审阅说明、资源和许可证后再启用。".into()
                } else {
                    "技能启用状态已更新。".into()
                };
                self.get(tx, "skills", "/api/skills", vec![]);
                if let Some(name) = value["name"]
                    .as_str()
                    .or_else(|| self.skills.detail["name"].as_str())
                {
                    self.get(
                        tx,
                        "skill_detail",
                        &format!("/api/skills/{}", segment(name)),
                        vec![],
                    );
                }
            }
            "files" => {
                self.files.tree_entries.insert(String::new(), rows(&value));
            }
            other if other.starts_with("files:") => {
                let folder = &other["files:".len()..];
                self.files
                    .tree_entries
                    .insert(folder.to_owned(), rows(&value));
            }
            "memory" | "memory_save" => {
                self.data.insert("memory".into(), value.clone());
                if key == "memory_save" {
                    self.memory.edits.clear();
                    self.memory.confirm = false;
                    self.notice = "上下文已更新，完整原文与旧版本均保留。".into();
                    self.load_memory_detail(
                        tx,
                        value["active_version"].as_str().map(str::to_owned),
                        0,
                    );
                } else if self.memory.selected.is_none() && self.value("memory_detail").is_null() {
                    let selected = value["active_version"]
                        .as_str()
                        .or_else(|| value["versions"][0]["version_id"].as_str())
                        .map(str::to_owned);
                    self.load_memory_detail(tx, selected, 0);
                }
            }
            "memory_detail" => {
                let default = string(&value["summary"]);
                self.memory.summary = self
                    .memory
                    .selected
                    .as_ref()
                    .and_then(|id| self.memory.edits.get(id))
                    .cloned()
                    .unwrap_or(default);
            }
            "knowledge_search" => self.knowledge.hits = value.clone(),
            "knowledge_source" => self.knowledge.source = value.clone(),
            "knowledge_save" => {
                self.data.insert("knowledge".into(), value.clone());
                self.knowledge.editor = false;
                self.notice = "科研知识已保存。".into();
            }
            "memory_reindex" => {
                self.notice = format!("已重建 {} 个检索片段；原文与摘要未改动。", value["chunks"])
            }
            "experiment_detail" | "experiment_save" => {
                self.experiments.detail = value.clone();
                self.experiments.editing = false;
                self.experiments.acknowledged = false;
                self.data.remove("experiment_check");
                if key == "experiment_save" {
                    self.experiments.create_key = None;
                    self.experiments.create_payload = None;
                    self.notice = "实验记录已保存；没有启动或停止任何实验进程。".into();
                    self.refresh_experiments(tx);
                }
            }
            "experiment_export" => {
                self.notice = format!("ZIP 已保存到 {}", string(&value["saved_to"]))
            }
            "advisor_jobs" => {
                if self.advisor.job.is_empty()
                    && let Some(job) = rows(&value).first()
                    && let Some(id) = job["job_id"].as_str()
                {
                    self.advisor.job = id.to_owned();
                    self.load_advisor_detail(tx);
                }
            }
            "advisor_detail" => self.advisor.detail = value.clone(),
            "advisor_image" => match advisor::decode_preview(&value) {
                Ok(image) => {
                    if self.advisor.preview {
                        self.advisor.image = Some(image);
                        self.advisor.texture = None;
                        self.advisor.next_image_poll =
                            Some(Instant::now() + std::time::Duration::from_secs(2));
                    }
                }
                Err(error) => {
                    self.advisor.preview = false;
                    self.advisor.texture = None;
                    self.error = error;
                }
            },
            "advisor_action" => {
                self.notice = value["message"]
                    .as_str()
                    .unwrap_or("操作已完成，没有重新发送顾问请求。 ")
                    .to_owned();
                self.advisor.confirm = false;
                self.get(tx, "advisor_browser", "/api/web-advisors/browser", vec![]);
                self.get(tx, "advisor_locks", "/api/web-advisors/locks", vec![]);
                self.session_get(tx, "advisor_jobs", "web-advisors");
                if !self.advisor.job.is_empty() {
                    self.load_advisor_detail(tx);
                }
            }
            _ => {}
        }
        if key != "advisor_image" {
            self.data.insert(key, value);
        }
        refresh
    }

    pub fn log(&mut self, event: Value) {
        if self.activity.len() >= 300 {
            self.activity.pop_front();
        }
        self.activity.push_back(event);
    }

    pub fn render(
        &mut self,
        ui: &mut egui::Ui,
        tx: &Sender<CommandMessage>,
        locked: bool,
        ui_scale: &mut f32,
        default_mode: &mut String,
        reopen_onboarding: &mut bool,
    ) {
        let page = self.page;
        let width = ui.available_width().clamp(1.0, 920.0);
        let total_height = ui.available_height().max(1.0);
        ui.vertical_centered(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(width, total_height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(width);
                    ui.set_min_height(total_height);
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.heading(
                                PAGES
                                    .iter()
                                    .find(|(p, _)| *p == page)
                                    .map(|(_, label)| *label)
                                    .unwrap_or("工作台"),
                            );
                            ui.label(
                                egui::RichText::new("项目工作区")
                                    .color(crate::theme::MUTED)
                                    .small(),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_enabled(!self.mutating(), egui::Button::new("刷新"))
                                .clicked()
                            {
                                self.refresh_page(tx);
                            }
                            if ui.add(crate::theme::quiet_button("← 返回对话")).clicked() {
                                self.page = Page::Conversation;
                            }
                            if self.pending.values().any(|_| true) {
                                ui.spinner();
                            }
                        });
                    });
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(8.0);
                    if !self.notice.is_empty() {
                        crate::theme::banner(
                            ui,
                            crate::theme::ACCENT_SOFT,
                            crate::theme::ACCENT_BORDER,
                            |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        egui::RichText::new(&self.notice).color(crate::theme::INK),
                                    );
                                    if ui.small_button("清除").clicked() {
                                        self.notice.clear();
                                    }
                                });
                            },
                        );
                        ui.add_space(6.0);
                    }
                    if !self.error.is_empty() {
                        crate::theme::banner(
                            ui,
                            crate::theme::ERROR_SOFT,
                            crate::theme::ERROR,
                            |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.colored_label(crate::theme::ERROR, &self.error);
                                    if ui.small_button("关闭").clicked() {
                                        self.error.clear();
                                    }
                                });
                            },
                        );
                        ui.add_space(6.0);
                    }
                    let needs_session =
                        matches!(page, Page::Memory | Page::Knowledge | Page::Subagents);
                    if needs_session && self.sid.is_empty() {
                        crate::theme::card(ui, |ui| {
                            ui.label("请先从左侧打开已有会话。新会话在发送第一条消息后生成。");
                        });
                        return;
                    }
                    self.ensure_page(tx);
                    let scroll_height = ui.available_height().max(120.0);
                    egui::ScrollArea::vertical()
                        .id_salt(("feature-page", format!("{page:?}")))
                        .max_height(scroll_height)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            match page {
                                Page::Files => self.render_files(ui, tx, locked),
                                Page::Skills => self.render_skills(ui, tx, locked),
                                Page::Settings => self.render_settings(
                                    ui,
                                    tx,
                                    locked,
                                    ui_scale,
                                    default_mode,
                                    reopen_onboarding,
                                ),
                                Page::Memory => self.render_memory(ui, tx, locked),
                                Page::Knowledge => self.render_knowledge(ui, tx, locked),
                                Page::Experiments => self.render_experiments(ui, tx, locked),
                                Page::Subagents => self.render_subagents(ui, tx),
                                Page::Advisor => self.render_advisor(ui, tx, locked),
                                Page::Activity => self.render_activity(ui),
                                _ => {}
                            }
                        });
                },
            );
        });
    }

    fn ensure_page(&mut self, tx: &Sender<CommandMessage>) {
        let key = match self.page {
            Page::Files => "files",
            Page::Skills => "skills",
            Page::Settings => "settings",
            Page::Memory => "memory",
            Page::Knowledge => "knowledge",
            Page::Experiments => "experiment_list",
            Page::Subagents => "subagents",
            Page::Advisor => "advisor_browser",
            _ => return,
        };
        if !self.data.contains_key(key) && !self.loading(key) {
            self.refresh_page(tx);
        }
    }
    fn refresh_page(&mut self, tx: &Sender<CommandMessage>) {
        match self.page {
            Page::Files => self.load_files(tx),
            Page::Skills => self.get(tx, "skills", "/api/skills", vec![]),
            Page::Settings => self.get(tx, "settings", "/api/settings", vec![]),
            Page::Memory => self.session_get(tx, "memory", "memory"),
            Page::Knowledge => self.session_get(tx, "knowledge", "knowledge"),
            Page::Subagents => self.session_get(tx, "subagents", "subagents"),
            Page::Experiments => self.refresh_experiments(tx),
            Page::Advisor => {
                self.get(tx, "advisor_browser", "/api/web-advisors/browser", vec![]);
                self.get(tx, "advisor_locks", "/api/web-advisors/locks", vec![]);
                self.session_get(tx, "advisor_jobs", "web-advisors");
            }
            _ => {}
        }
    }
    fn render_activity(&mut self, ui: &mut egui::Ui) {
        if ui.button("清空本地显示").clicked() {
            self.activity.clear();
        }
        if self.activity.is_empty() {
            ui.label("工具、技能、检索、实验和子任务事件会显示在这里。");
        }
        for (index, event) in self.activity.iter().rev().enumerate() {
            egui::CollapsingHeader::new(event_label(event))
                .id_salt(("activity", index))
                .show(ui, |ui| {
                    read_text(ui, &pretty_json(event));
                });
        }
    }
}

fn global_key(key: &str) -> bool {
    key.starts_with("settings")
        || key.starts_with("skill")
        || key.starts_with("ssh")
        || key == "official"
        || key == "files"
        || key.starts_with("files:")
        || key == "preview"
        || key == "advisor_browser"
        || key == "advisor_locks"
        || key == "advisor_action"
}
pub fn segment(value: &str) -> String {
    value
        .as_bytes()
        .iter()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(b) {
                (*b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}
pub fn operation_id() -> String {
    format!(
        "native-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    )
}
fn string(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}
fn rows(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}
fn read_text(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(text).selectable(true).wrap());
}
fn field(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.label(label);
    ui.add(egui::TextEdit::singleline(value).desired_width(f32::INFINITY));
}
fn multiline(ui: &mut egui::Ui, label: &str, value: &mut String, lines: usize) {
    ui.label(label);
    ui.add(
        egui::TextEdit::multiline(value)
            .desired_rows(lines)
            .desired_width(f32::INFINITY),
    );
}
fn json_object(text: &str, label: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(if text.trim().is_empty() { "{}" } else { text })
        .map_err(|_| format!("{label}必须是有效 JSON 对象"))?;
    if !value.is_object() {
        return Err(format!("{label}必须是 JSON 对象"));
    }
    Ok(value)
}
fn event_label(value: &Value) -> String {
    format!(
        "{} · {}{}{}",
        value["kind"].as_str().unwrap_or("事件"),
        value["name"].as_str().unwrap_or_default(),
        value["phase"].as_str().unwrap_or_default(),
        value["status"].as_str().unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn open_file_is_painted_beside_the_browser_instead_of_below_it() {
        let (tx, _rx) = mpsc::channel();
        let mut panels = Panels {
            mode: "chat".into(),
            ..Panels::default()
        };
        panels.files.selected = "docs/sample.txt".into();
        panels.data.insert(
            "files".into(),
            json!([{"name":"sample.txt","path":"docs/sample.txt","folder":false}]),
        );
        panels.data.insert(
            "preview".into(),
            json!({"text":"preview body","attach":true}),
        );
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(420.0, 440.0),
                )),
                ..Default::default()
            },
            |ui| panels.render_files(ui, &tx, false),
        );
        out.textures_delta.clear();
        let painted = |value: &str| {
            out.shapes.iter().find_map(|entry| match &entry.shape {
                egui::Shape::Text(text) if text.galley.text() == value => {
                    let center = text.galley.rect.translate(text.pos.to_vec2()).center();
                    entry.clip_rect.contains(center).then_some(text.pos)
                }
                _ => None,
            })
        };
        let preview_title = painted("sample.txt").expect("preview title should be visible");
        let browser_control = painted("根目录").expect("file browser should be visible");
        let body = painted("preview body").expect("preview body should be visible");
        assert!(preview_title.x > browser_control.x + 100.0);
        assert!(
            (body.x - preview_title.x).abs() <= 2.0,
            "expected the same column, preview={preview_title:?}, body={body:?}"
        );
        assert!(preview_title.y <= browser_control.y + 24.0);
    }

    #[test]
    fn folder_expands_into_hierarchical_children_and_splitter_resizes_preview() {
        let (tx, rx) = mpsc::channel();
        let mut panels = Panels::default();
        panels.data.insert(
            "files".into(),
            json!([
                {"name": "src", "path": "src", "folder": true},
                {"name": "README.md", "path": "README.md", "folder": false}
            ]),
        );
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let run_frame = |panels: &mut Panels, events: Vec<egui::Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 440.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| panels.render_files(ui, &tx, false),
            );
            out.textures_delta.clear();
            out
        };
        let find_text = |out: &egui::FullOutput, value: &str| {
            out.shapes.iter().find_map(|entry| match &entry.shape {
                egui::Shape::Text(text) if text.galley.text() == value => {
                    let center = text.galley.rect.translate(text.pos.to_vec2()).center();
                    entry.clip_rect.contains(center).then_some(text.pos)
                }
                _ => None,
            })
        };

        // 1. Expand "src" folder inline.
        let out = run_frame(&mut panels, vec![]);
        let src_pos = find_text(&out, "▸ src").expect("folder should show collapsed marker");
        run_frame(
            &mut panels,
            vec![
                egui::Event::PointerMoved(src_pos),
                egui::Event::PointerButton {
                    pos: src_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: src_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let req = rx
            .try_iter()
            .find_map(|cmd| match cmd {
                CommandMessage::Api(req) if req.key == "files:src" => Some(req),
                _ => None,
            })
            .expect("clicking folder should request its children");
        panels.receive(
            req.id,
            req.key,
            Ok(json!([{"name": "lib.rs", "path": "src/lib.rs", "folder": false}])),
            &tx,
        );
        let expanded_out = run_frame(&mut panels, vec![]);
        let expanded_folder = find_text(&expanded_out, "▾ src").expect("folder should expand");
        let child_file = find_text(&expanded_out, "· lib.rs").expect("child file should appear");
        assert!(child_file.x > expanded_folder.x + 8.0);
        assert!(child_file.y > expanded_folder.y);

        // 2. Open child file and drag the middle divider to widen the tree column.
        panels.files.selected = "src/lib.rs".into();
        panels.data.insert(
            "preview".into(),
            json!({"text": "pub fn ok() {}", "attach": true}),
        );
        let before = run_frame(&mut panels, vec![]);
        let before_title = find_text(&before, "lib.rs").expect("preview title visible");
        let splitter_pos = egui::pos2(before_title.x - 5.0, 200.0);
        let dragged_pos = egui::pos2(splitter_pos.x + 70.0, 200.0);
        run_frame(
            &mut panels,
            vec![
                egui::Event::PointerMoved(splitter_pos),
                egui::Event::PointerButton {
                    pos: splitter_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        run_frame(&mut panels, vec![egui::Event::PointerMoved(dragged_pos)]);
        run_frame(
            &mut panels,
            vec![egui::Event::PointerButton {
                pos: dragged_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let after = run_frame(&mut panels, vec![]);
        let after_title = find_text(&after, "lib.rs").expect("preview title after drag");
        assert!(after_title.x > before_title.x + 50.0);
    }

    #[test]
    fn previous_project_responses_cannot_repopulate_file_preview() {
        let (tx, _rx) = mpsc::channel();
        let mut panels = Panels::default();
        panels.get(&tx, "preview", "/api/preview", vec![]);
        let old = panels.counter;
        panels.reset_project();
        panels.get(&tx, "preview", "/api/preview", vec![]);
        let current = panels.counter;
        assert!(current > old);
        panels.receive(
            old,
            "preview".into(),
            Ok(json!({"text":"old-project"})),
            &tx,
        );
        assert!(panels.value("preview").is_null());
        panels.receive(
            current,
            "preview".into(),
            Ok(json!({"text":"new-project"})),
            &tx,
        );
        assert_eq!(panels.value("preview")["text"], "new-project");
    }

    #[test]
    fn advisor_live_poll_is_scoped_and_images_require_explicit_preview() {
        let (tx, rx) = mpsc::channel();
        let mut panels = Panels {
            page: Page::Advisor,
            ..Panels::default()
        };
        panels.sync_scope("agent", Some("test-session"));
        assert!(panels.wants_live_update());
        panels.tick(&tx);

        let Some((id, _)) = panels.pending.get("advisor_jobs").copied() else {
            panic!("advisor page should request task status for the selected session");
        };
        panels.receive(
            id,
            "advisor_jobs".into(),
            Ok(json!([{"job_id":"w-test","status":"sent","provider":"chatgpt"}])),
            &tx,
        );
        assert!(!panels.advisor.job.is_empty());
        assert!(!panels.advisor.preview);

        panels.advisor.preview = true;
        panels.tick(&tx);
        let requests = rx
            .try_iter()
            .filter_map(|command| match command {
                CommandMessage::Api(request) => Some(request),
                _ => None,
            })
            .collect::<Vec<_>>();
        let preview = requests
            .iter()
            .find(|request| request.key == "advisor_image")
            .unwrap();
        assert_eq!(
            preview.path,
            "/api/sessions/test-session/web-advisors/w-test/preview"
        );
        assert!(matches!(&preview.action, ApiAction::Post(value) if value["confirmed"] == true));

        panels.page = Page::Files;
        panels.advisor.next_image_poll = None;
        panels.tick(&tx);
        assert!(rx.try_iter().all(
            |command| !matches!(command, CommandMessage::Api(ApiRequest { key, .. }) if key == "advisor_image")
        ));
    }

    #[test]
    fn advisor_login_button_stays_enabled_while_chat_is_locked() {
        let (tx, _rx) = mpsc::channel();
        let mut panels = Panels {
            page: Page::Advisor,
            ..Panels::default()
        };
        panels.data.insert(
            "advisor_browser".into(),
            json!({
                "cdp_endpoint": "http://127.0.0.1:9222",
                "connected": false,
                "message": "CDP 未连接"
            }),
        );
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let run_frame = |panels: &mut Panels, events: Vec<egui::Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(720.0, 480.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| panels.render_advisor(ui, &tx, true),
            );
            out.textures_delta.clear();
            out
        };
        let out = run_frame(&mut panels, vec![]);
        let btn_pos = out
            .shapes
            .iter()
            .find_map(|entry| match &entry.shape {
                egui::Shape::Text(text) if text.galley.text() == "打开专用登录窗口…" => {
                    let center = text.galley.rect.translate(text.pos.to_vec2()).center();
                    entry.clip_rect.contains(center).then_some(center)
                }
                _ => None,
            })
            .expect("login button should be visible");
        let after = run_frame(
            &mut panels,
            vec![
                egui::Event::PointerMoved(btn_pos),
                egui::Event::PointerButton {
                    pos: btn_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: btn_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let confirmation_shown = after.shapes.iter().any(|entry| {
            matches!(&entry.shape, egui::Shape::Text(text) if text.galley.text().contains("将打开项目专用的官网登录窗口"))
        });
        assert!(
            confirmation_shown,
            "opening the dedicated login browser should remain clickable even while chat turn/approval locks the composer"
        );
    }
}
