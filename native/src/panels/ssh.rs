//! WindTerm-inspired multi-tab SSH terminal, host manager, command snippets, and SFTP browser.

use std::{
    collections::{BTreeMap, HashMap},
    sync::mpsc::Sender,
};

use base64::Engine as _;
use eframe::egui;
use serde_json::{Value, json};

use crate::{
    network::CommandMessage,
    panels::{Panels, segment},
    terminal::{self, TerminalEmulator},
    theme,
};

const CONNECTED_DOT: egui::Color32 = egui::Color32::from_rgb(34, 150, 92);

pub struct SshTabState {
    pub info: Value,
    pub term: TerminalEmulator,
    pub ws_connected: bool,
    pub auth_secret: String,
    pub auth_remember: bool,
    pub sftp_cwd: String,
    pub sftp_parent: String,
    pub sftp_path_input: String,
    pub sftp_entries: Vec<Value>,
    pub sftp_selected: Option<String>,
    pub sftp_loading: bool,
    pub sftp_error: String,
    pub sftp_last_synced_cwd: String,
}

impl SshTabState {
    fn from_info(info: Value) -> Self {
        let cols = info["cols"].as_u64().unwrap_or(100) as usize;
        let rows = info["rows"].as_u64().unwrap_or(30) as usize;
        let cwd = info["remote_cwd"].as_str().unwrap_or("").to_owned();
        Self {
            info,
            term: TerminalEmulator::new(cols, rows),
            ws_connected: false,
            auth_secret: String::new(),
            auth_remember: false,
            sftp_cwd: cwd.clone(),
            sftp_parent: String::new(),
            sftp_path_input: cwd,
            sftp_entries: Vec::new(),
            sftp_selected: None,
            sftp_loading: false,
            sftp_error: String::new(),
            sftp_last_synced_cwd: String::new(),
        }
    }

    pub fn status(&self) -> &str {
        self.info["status"].as_str().unwrap_or("disconnected")
    }

    pub fn title(&self) -> &str {
        self.info["title"].as_str().unwrap_or("SSH")
    }
}

#[derive(Clone, Default)]
pub struct ProfileDraft {
    pub editing: bool,
    pub id: String,
    pub name: String,
    pub group: String,
    pub host: String,
    pub port: String,
    pub username: String,
    pub auth_type: String,
    pub key_path: String,
    pub password: String,
    pub passphrase: String,
    pub remember_secret: bool,
    pub has_saved_password: bool,
    pub has_saved_passphrase: bool,
    pub startup_command: String,
    pub default_remote_dir: String,
    pub keepalive_interval: String,
    pub jump_profile_id: String,
}

impl ProfileDraft {
    fn new_empty() -> Self {
        Self {
            editing: true,
            id: String::new(),
            name: String::new(),
            group: "默认分组".into(),
            host: String::new(),
            port: "22".into(),
            username: "root".into(),
            auth_type: "password".into(),
            key_path: String::new(),
            password: String::new(),
            passphrase: String::new(),
            remember_secret: true,
            has_saved_password: false,
            has_saved_passphrase: false,
            startup_command: String::new(),
            default_remote_dir: String::new(),
            keepalive_interval: "30".into(),
            jump_profile_id: String::new(),
        }
    }

    fn from_profile(p: &Value) -> Self {
        Self {
            editing: true,
            id: p["id"].as_str().unwrap_or("").to_owned(),
            name: p["name"].as_str().unwrap_or("").to_owned(),
            group: p["group"].as_str().unwrap_or("默认分组").to_owned(),
            host: p["host"].as_str().unwrap_or("").to_owned(),
            port: p["port"].as_u64().unwrap_or(22).to_string(),
            username: p["username"].as_str().unwrap_or("root").to_owned(),
            auth_type: p["auth_type"].as_str().unwrap_or("password").to_owned(),
            key_path: p["key_path"].as_str().unwrap_or("").to_owned(),
            password: String::new(),
            passphrase: String::new(),
            remember_secret: p["remember_secret"].as_bool().unwrap_or(true),
            has_saved_password: p["has_saved_password"].as_bool().unwrap_or(false),
            has_saved_passphrase: p["has_saved_passphrase"].as_bool().unwrap_or(false),
            startup_command: p["startup_command"].as_str().unwrap_or("").to_owned(),
            default_remote_dir: p["default_remote_dir"].as_str().unwrap_or("").to_owned(),
            keepalive_interval: p["keepalive_interval"].as_u64().unwrap_or(30).to_string(),
            jump_profile_id: p["jump_profile_id"].as_str().unwrap_or("").to_owned(),
        }
    }
}

#[derive(Clone, Default)]
pub struct SnippetDraft {
    pub editing: bool,
    pub id: String,
    pub group: String,
    pub name: String,
    pub command: String,
    pub auto_enter: bool,
}

#[derive(Clone, Default)]
pub struct SftpEditor {
    pub open: bool,
    pub tab_id: String,
    pub path: String,
    pub text: String,
    pub truncated: bool,
    pub is_binary: bool,
    pub size: u64,
    pub dirty: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum LeftTab {
    #[default]
    Servers,
    Snippets,
}

pub struct SshWorkspace {
    pub loaded: bool,
    pub profiles: Vec<Value>,
    pub snippets: Vec<Value>,
    pub tabs: HashMap<String, SshTabState>,
    pub tab_order: Vec<String>,
    pub active_tab: Option<String>,
    pub quick_target: String,
    pub server_filter: String,
    pub show_left: bool,
    pub show_sftp: bool,
    pub left_width: f32,
    pub sftp_width: f32,
    pub left_tab: LeftTab,
    pub font_size: f32,
    pub find_open: bool,
    pub find_query: String,
    pub find_index: usize,
    pub profile_draft: ProfileDraft,
    pub snippet_draft: SnippetDraft,
    pub sftp_editor: SftpEditor,
    pub sftp_mkdir_open: bool,
    pub sftp_mkdir_name: String,
    pub sftp_rename_from: Option<String>,
    pub sftp_rename_to: String,
    pub sftp_delete_target: Option<(String, bool)>,
    pub confirm_delete_profile: Option<String>,
    pub send_to_ai_pending: Option<String>,
}

impl Default for SshWorkspace {
    fn default() -> Self {
        Self {
            loaded: false,
            profiles: Vec::new(),
            snippets: Vec::new(),
            tabs: HashMap::new(),
            tab_order: Vec::new(),
            active_tab: None,
            quick_target: String::new(),
            server_filter: String::new(),
            show_left: true,
            show_sftp: true,
            left_width: 248.0,
            sftp_width: 320.0,
            left_tab: LeftTab::Servers,
            font_size: 13.5,
            find_open: false,
            find_query: String::new(),
            find_index: 0,
            profile_draft: ProfileDraft::default(),
            snippet_draft: SnippetDraft::default(),
            sftp_editor: SftpEditor::default(),
            sftp_mkdir_open: false,
            sftp_mkdir_name: String::new(),
            sftp_rename_from: None,
            sftp_rename_to: String::new(),
            sftp_delete_target: None,
            confirm_delete_profile: None,
            send_to_ai_pending: None,
        }
    }
}

impl SshWorkspace {
    pub fn apply_state(&mut self, value: &Value, tx: &Sender<CommandMessage>) {
        self.loaded = true;
        if let Some(arr) = value["profiles"].as_array() {
            self.profiles = arr.clone();
        }
        if let Some(arr) = value["snippets"].as_array() {
            self.snippets = arr.clone();
        }
        if let Some(arr) = value["tabs"].as_array() {
            let mut seen = Vec::new();
            for item in arr {
                if let Some(tid) = item["tab_id"].as_str() {
                    seen.push(tid.to_owned());
                    self.upsert_tab(item.clone(), tx);
                }
            }
            self.tab_order.retain(|tid| seen.contains(tid));
            self.tabs.retain(|tid, _| seen.contains(tid));
            if self.active_tab.as_ref().is_some_and(|tid| !self.tabs.contains_key(tid)) {
                self.active_tab = self.tab_order.first().cloned();
            }
        }
    }

    pub fn upsert_tab(&mut self, info: Value, tx: &Sender<CommandMessage>) {
        let Some(tid) = info["tab_id"].as_str().map(str::to_owned) else {
            return;
        };
        if !self.tab_order.contains(&tid) {
            self.tab_order.push(tid.clone());
        }
        let was_present = self.tabs.contains_key(&tid);
        let tab = self
            .tabs
            .entry(tid.clone())
            .or_insert_with(|| SshTabState::from_info(info.clone()));
        tab.info = info;
        if !was_present || !tab.ws_connected {
            tab.ws_connected = true;
            let _ = tx.send(CommandMessage::SshConnectWs { tab_id: tid.clone() });
        }
        if self.active_tab.is_none() {
            self.active_tab = Some(tid);
        }
    }

    pub fn handle_ws_event(&mut self, tab_id: &str, event: &Value, tx: &Sender<CommandMessage>) {
        let Some(tab) = self.tabs.get_mut(tab_id) else {
            return;
        };
        match event["kind"].as_str().unwrap_or("") {
            "snapshot" => {
                tab.info = event["tab"].clone();
                if let Some(b64) = event["data_b64"].as_str()
                    && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64)
                {
                    tab.term.clear_all();
                    tab.term.feed_bytes(&bytes);
                }
                if tab.status() == "connected" && tab.sftp_entries.is_empty() && !tab.sftp_loading {
                    tab.sftp_loading = true;
                    // SFTP initial listing will be requested by active UI tick/ensure
                }
            }
            "output" => {
                if let Some(b64) = event["data_b64"].as_str()
                    && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64)
                {
                    tab.term.feed_bytes(&bytes);
                    for reply in tab.term.take_replies() {
                        let _ = tx.send(CommandMessage::SshInput {
                            tab_id: tab_id.to_owned(),
                            data: reply,
                        });
                    }
                }
            }
            "state" => {
                tab.info = event["tab"].clone();
                if tab.status() == "connected" {
                    tab.auth_secret.clear();
                }
            }
            "closed" => {
                tab.ws_connected = false;
                tab.info["status"] = json!("disconnected");
            }
            _ => {}
        }
    }

    pub fn handle_ws_closed(&mut self, tab_id: &str, error: Option<String>) {
        if let Some(tab) = self.tabs.get_mut(tab_id) {
            tab.ws_connected = false;
            if let Some(err) = error
                && tab.info["error"].as_str().unwrap_or("").is_empty()
            {
                tab.info["error"] = json!(err);
            }
        }
    }
}

impl Panels {
    pub fn render_ssh(&mut self, ui: &mut egui::Ui, tx: &Sender<CommandMessage>) {
        if !self.ssh.loaded && !self.loading("ssh_state") {
            self.get(tx, "ssh_state", "/api/ssh/state", vec![]);
        }

        // Top toolbar (WindTerm style)
        egui::Frame::new()
            .fill(theme::SURFACE)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(10))
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                // Row 1: Navigation, title, view toggles and AI handoff (left-to-right only so wrap never overlaps)
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if ui
                        .add(crate::theme::quiet_button("← 返回对话").small())
                        .clicked()
                    {
                        self.page = crate::panels::Page::Conversation;
                    }
                    ui.separator();
                    ui.label(egui::RichText::new(">_  远程终端 (SSH / SFTP)").strong());
                    ui.separator();
                    if ui
                        .add(egui::Button::selectable(self.ssh.show_left, "会话栏").small())
                        .clicked()
                    {
                        self.ssh.show_left = !self.ssh.show_left;
                    }
                    if ui
                        .add(egui::Button::selectable(self.ssh.show_sftp, "SFTP").small())
                        .clicked()
                    {
                        self.ssh.show_sftp = !self.ssh.show_sftp;
                    }
                    if ui
                        .add(egui::Button::selectable(self.ssh.find_open, "⌕ 查找").small())
                        .clicked()
                    {
                        self.ssh.find_open = !self.ssh.find_open;
                    }
                    if ui.small_button("A-").on_hover_text("缩小终端字体").clicked() {
                        self.ssh.font_size = (self.ssh.font_size - 1.0).max(10.0);
                    }
                    if ui.small_button("A+").on_hover_text("放大终端字体").clicked() {
                        self.ssh.font_size = (self.ssh.font_size + 1.0).min(22.0);
                    }

                    let has_active_term = self
                        .ssh
                        .active_tab
                        .as_ref()
                        .and_then(|id| self.ssh.tabs.get(id))
                        .is_some();
                    if ui
                        .add_enabled(
                            has_active_term,
                            theme::primary_button("输出发给 AI").small(),
                        )
                        .on_hover_text("把选中内容（或最近 60 行输出）填入对话输入框")
                        .clicked()
                        && let Some(tab) = self
                            .ssh
                            .active_tab
                            .as_ref()
                            .and_then(|id| self.ssh.tabs.get(id))
                    {
                        let selected = tab.term.selected_text();
                        let snippet = if !selected.is_empty() {
                            selected
                        } else {
                            tab.term.tail_text(60)
                        };
                        if !snippet.is_empty() {
                            self.ssh.send_to_ai_pending = Some(format!(
                                "以下是远程服务器 `{}` 的终端输出，请帮我分析：\n```\n{}\n```\n",
                                tab.title(),
                                snippet
                            ));
                            self.page = crate::panels::Page::Conversation;
                        } else {
                            self.notice = "当前终端没有可发送的输出".into();
                        }
                    }
                });

                // Row 2: Quick connect and host profile management
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let quick_edit = ui.add(
                        egui::TextEdit::singleline(&mut self.ssh.quick_target)
                            .desired_width(210.0)
                            .hint_text("快速连接：user@host[:22]"),
                    );
                    let enter_connect =
                        quick_edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (ui.add(theme::primary_button("连接").small()).clicked() || enter_connect)
                        && !self.ssh.quick_target.trim().is_empty()
                    {
                        let target = self.ssh.quick_target.trim().to_owned();
                        self.ssh_open_tab(tx, json!({"target": target}));
                    }
                    if ui.small_button("＋ 新建主机").clicked() {
                        self.ssh.show_left = true;
                        self.ssh.left_tab = LeftTab::Servers;
                        self.ssh.profile_draft = ProfileDraft::new_empty();
                    }
                    if !self.ssh.profiles.is_empty() {
                        let mut pick_connect: Option<String> = None;
                        let count = self.ssh.profiles.len();
                        egui::containers::menu::MenuButton::from_button(
                            egui::Button::new(format!("选择服务器 ({count}) ▾")).small(),
                        )
                        .ui(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("ssh-toolbar-server-menu")
                                .max_height(320.0)
                                .show(ui, |ui| {
                                    for p in &self.ssh.profiles {
                                        let pid = p["id"].as_str().unwrap_or("");
                                        let pname = p["name"].as_str().unwrap_or(pid);
                                        let host = p["host"].as_str().unwrap_or("");
                                        let port = p["port"].as_u64().unwrap_or(22);
                                        let user = p["username"].as_str().unwrap_or("");
                                        let label = format!("{pname}  ({user}@{host}:{port})");
                                        if ui.button(label).clicked() {
                                            pick_connect = Some(pid.to_owned());
                                            ui.close();
                                        }
                                    }
                                });
                        });
                        if let Some(pid) = pick_connect {
                            self.ssh_open_tab(tx, json!({"profile_id": pid}));
                        }
                    }
                    if ui
                        .add_enabled(!self.loading("ssh_import"), egui::Button::new("导入 SSH Config").small())
                        .on_hover_text("从 ~/.ssh/config 读取主机配置")
                        .clicked()
                    {
                        self.post(tx, "ssh_import", "/api/ssh/profiles/import-config", vec![], json!({}));
                    }
                });
            });

        if !self.notice.is_empty() || !self.error.is_empty() {
            ui.add_space(4.0);
            if !self.notice.is_empty() {
                theme::banner(ui, theme::ACCENT_SOFT, theme::ACCENT_BORDER, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(&self.notice);
                        if ui.small_button("清除").clicked() {
                            self.notice.clear();
                        }
                    });
                });
            }
            if !self.error.is_empty() {
                theme::banner(ui, theme::ERROR_SOFT, theme::ERROR, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(theme::ERROR, &self.error);
                        if ui.small_button("关闭").clicked() {
                            self.error.clear();
                        }
                    });
                });
            }
        }
        ui.add_space(6.0);

        let full_rect = ui.available_rect_before_wrap();
        let total_w = full_rect.width().max(1.0);
        let height = full_rect.height().max(120.0);
        let splitter_w = 8.0;
        let min_center = 240.0;
        let min_left = 200.0;
        let min_sftp = 210.0;
        let show_left = self.ssh.show_left && total_w >= 540.0;
        let show_sftp = self.ssh.show_sftp && self.ssh.active_tab.is_some() && total_w >= 680.0;

        let mut left_w = 0.0;
        let mut sftp_w = 0.0;
        let mut max_left = 440.0;
        let mut max_sftp = 620.0;
        if show_sftp {
            let left_reserved = if show_left { min_left + splitter_w } else { 0.0 };
            max_sftp = (total_w - min_center - left_reserved - splitter_w)
                .clamp(min_sftp, 620.0);
            sftp_w = self.ssh.sftp_width.clamp(min_sftp, max_sftp);
        }
        if show_left {
            let sftp_reserved = if show_sftp { sftp_w + splitter_w } else { 0.0 };
            max_left = (total_w - min_center - sftp_reserved - splitter_w)
                .clamp(min_left, 440.0);
            left_w = self.ssh.left_width.clamp(min_left, max_left);
        }
        let center_w = (total_w
            - if show_left { left_w + splitter_w } else { 0.0 }
            - if show_sftp { sftp_w + splitter_w } else { 0.0 })
        .max(160.0);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if show_left {
                ui.allocate_ui_with_layout(
                    egui::vec2(left_w, height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        let col_rect = ui.max_rect();
                        ui.set_clip_rect(col_rect.intersect(ui.clip_rect()));
                        ui.set_width(left_w);
                        ui.set_max_width(left_w);
                        self.render_ssh_left(ui, tx);
                    },
                );

                let (split_rect, split_resp) = ui.allocate_exact_size(
                    egui::vec2(splitter_w, height),
                    egui::Sense::click_and_drag(),
                );
                if split_resp.hovered() || split_resp.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                if split_resp.dragged() {
                    self.ssh.left_width = (left_w + split_resp.drag_delta().x).clamp(min_left, max_left);
                }
                if split_resp.double_clicked() {
                    self.ssh.left_width = 248.0_f32.clamp(min_left, max_left);
                }
                let line_col = if split_resp.dragged() {
                    theme::ACCENT
                } else if split_resp.hovered() {
                    theme::ACCENT_BORDER
                } else {
                    theme::BORDER
                };
                ui.painter().vline(
                    split_rect.center().x,
                    split_rect.y_range(),
                    egui::Stroke::new(if split_resp.hovered() || split_resp.dragged() { 2.0 } else { 1.0 }, line_col),
                );
                split_resp.on_hover_text("拖动调整会话栏宽度；双击恢复默认");
            }

            ui.allocate_ui_with_layout(
                egui::vec2(center_w, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    let col_rect = ui.max_rect();
                    ui.set_clip_rect(col_rect.intersect(ui.clip_rect()));
                    ui.set_width(center_w);
                    ui.set_max_width(center_w);
                    self.render_ssh_center(ui, tx);
                },
            );

            if show_sftp {
                let (split_rect, split_resp) = ui.allocate_exact_size(
                    egui::vec2(splitter_w, height),
                    egui::Sense::click_and_drag(),
                );
                if split_resp.hovered() || split_resp.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                if split_resp.dragged() {
                    self.ssh.sftp_width = (sftp_w - split_resp.drag_delta().x).clamp(min_sftp, max_sftp);
                }
                if split_resp.double_clicked() {
                    self.ssh.sftp_width = 320.0_f32.clamp(min_sftp, max_sftp);
                }
                let line_col = if split_resp.dragged() {
                    theme::ACCENT
                } else if split_resp.hovered() {
                    theme::ACCENT_BORDER
                } else {
                    theme::BORDER
                };
                ui.painter().vline(
                    split_rect.center().x,
                    split_rect.y_range(),
                    egui::Stroke::new(if split_resp.hovered() || split_resp.dragged() { 2.0 } else { 1.0 }, line_col),
                );
                split_resp.on_hover_text("拖动调整 SFTP 宽度；双击恢复默认");

                ui.allocate_ui_with_layout(
                    egui::vec2(sftp_w, height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        let col_rect = ui.max_rect();
                        ui.set_clip_rect(col_rect.intersect(ui.clip_rect()));
                        ui.set_width(sftp_w);
                        ui.set_max_width(sftp_w);
                        self.render_sftp_pane(ui, tx);
                    },
                );
            }
        });
    }

    fn ssh_open_tab(&mut self, tx: &Sender<CommandMessage>, mut payload: Value) {
        if let Some(obj) = payload.as_object_mut() {
            obj.entry("cols").or_insert(json!(110));
            obj.entry("rows").or_insert(json!(34));
        }
        self.post(tx, "ssh_tab_open", "/api/ssh/tabs/open", vec![], payload);
    }

    fn render_ssh_left(&mut self, ui: &mut egui::Ui, tx: &Sender<CommandMessage>) {
        theme::card(ui, |ui| {
            ui.set_width(ui.available_width().max(1.0));
            ui.set_height((ui.available_height() - 4.0).max(100.0));
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(egui::Button::selectable(self.ssh.left_tab == LeftTab::Servers, "服务器列表"))
                    .clicked()
                {
                    self.ssh.left_tab = LeftTab::Servers;
                }
                if ui
                    .add(egui::Button::selectable(self.ssh.left_tab == LeftTab::Snippets, "命令片段"))
                    .clicked()
                {
                    self.ssh.left_tab = LeftTab::Snippets;
                }
            });
            ui.separator();

            match self.ssh.left_tab {
                LeftTab::Servers => self.render_server_list(ui, tx),
                LeftTab::Snippets => self.render_snippet_list(ui, tx),
            }
        });
    }

    fn render_server_list(&mut self, ui: &mut egui::Ui, tx: &Sender<CommandMessage>) {
        if self.ssh.profile_draft.editing {
            self.render_profile_editor(ui, tx);
            return;
        }

        ui.horizontal(|ui| {
            let filter_w = (ui.available_width() - 68.0).max(60.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.ssh.server_filter)
                    .desired_width(filter_w)
                    .hint_text("⌕ 过滤主机"),
            );
            if ui.small_button("＋ 主机").clicked() {
                self.ssh.profile_draft = ProfileDraft::new_empty();
            }
        });
        ui.add_space(4.0);

        let filter = self.ssh.server_filter.trim().to_lowercase();
        let mut grouped: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for p in &self.ssh.profiles {
            let name = p["name"].as_str().unwrap_or("");
            let host = p["host"].as_str().unwrap_or("");
            let user = p["username"].as_str().unwrap_or("");
            if !filter.is_empty()
                && !name.to_lowercase().contains(&filter)
                && !host.to_lowercase().contains(&filter)
                && !user.to_lowercase().contains(&filter)
            {
                continue;
            }
            let group = p["group"].as_str().unwrap_or("默认分组").to_owned();
            grouped.entry(group).or_default().push(p.clone());
        }

        let mut connect_id: Option<String> = None;
        let mut edit_profile: Option<Value> = None;
        let mut delete_id: Option<String> = None;

        egui::ScrollArea::vertical()
            .id_salt("ssh-servers-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if grouped.is_empty() {
                    ui.label(
                        egui::RichText::new("暂无保存的 SSH 主机。\n点击「＋ 主机」或「导入 SSH Config」，或上方直接快速连接。")
                            .small()
                            .color(theme::MUTED),
                    );
                    return;
                }
                for (group, items) in grouped {
                    egui::CollapsingHeader::new(egui::RichText::new(&group).strong())
                        .id_salt(("ssh-group", &group))
                        .default_open(true)
                        .show(ui, |ui| {
                            for p in items {
                                let pid = p["id"].as_str().unwrap_or("").to_owned();
                                let pname = p["name"].as_str().unwrap_or(&pid);
                                let host = p["host"].as_str().unwrap_or("");
                                let port = p["port"].as_u64().unwrap_or(22);
                                let user = p["username"].as_str().unwrap_or("");
                                let is_live = self
                                    .ssh
                                    .tabs
                                    .values()
                                    .any(|t| t.info["profile_id"].as_str() == Some(&pid) && t.status() == "connected");
                                ui.group(|ui| {
                                    ui.horizontal(|ui| {
                                        let dot = if is_live { "●" } else { "○" };
                                        let dot_col = if is_live { CONNECTED_DOT } else { theme::MUTED };
                                        ui.colored_label(dot_col, dot);
                                        ui.add(egui::Label::new(egui::RichText::new(pname).strong()).truncate());
                                    });
                                    let addr = format!("{user}@{host}:{port}");
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&addr)
                                                .small()
                                                .color(theme::MUTED),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&addr);
                                    ui.horizontal_wrapped(|ui| {
                                        if ui.add(theme::primary_button("连接").small()).clicked() {
                                            connect_id = Some(pid.clone());
                                        }
                                        if ui.small_button("编辑").clicked() {
                                            edit_profile = Some(p.clone());
                                        }
                                        if ui.small_button("删除").clicked() {
                                            self.ssh.confirm_delete_profile = Some(pid.clone());
                                        }
                                    });
                                    if self.ssh.confirm_delete_profile.as_deref() == Some(&pid) {
                                        ui.horizontal(|ui| {
                                            ui.colored_label(theme::ERROR, "确认删除？");
                                            if ui.small_button("是").clicked() {
                                                delete_id = Some(pid.clone());
                                                self.ssh.confirm_delete_profile = None;
                                            }
                                            if ui.small_button("否").clicked() {
                                                self.ssh.confirm_delete_profile = None;
                                            }
                                        });
                                    }
                                });
                            }
                        });
                }
            });

        if let Some(pid) = connect_id {
            self.ssh_open_tab(tx, json!({"profile_id": pid}));
        }
        if let Some(prof) = edit_profile {
            self.ssh.profile_draft = ProfileDraft::from_profile(&prof);
        }
        if let Some(pid) = delete_id {
            let path = format!("/api/ssh/profiles/{}/delete", segment(&pid));
            self.post(tx, "ssh_profile_delete", &path, vec![], json!({}));
        }
    }

    fn render_profile_editor(&mut self, ui: &mut egui::Ui, tx: &Sender<CommandMessage>) {
        egui::ScrollArea::vertical()
            .id_salt("ssh-profile-editor")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let is_new = self.ssh.profile_draft.id.is_empty();
                ui.label(
                    egui::RichText::new(if is_new { "新建 SSH 服务器" } else { "编辑 SSH 服务器" })
                        .strong(),
                );
                ui.add_space(4.0);
                let d = &mut self.ssh.profile_draft;
                ui.small("显示名称");
                ui.text_edit_singleline(&mut d.name);
                ui.small("分组");
                ui.text_edit_singleline(&mut d.group);
                ui.small("主机地址 (IP 或域名)");
                ui.text_edit_singleline(&mut d.host);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.small("端口");
                        ui.add(egui::TextEdit::singleline(&mut d.port).desired_width(68.0));
                    });
                    ui.vertical(|ui| {
                        ui.small("用户名");
                        ui.add(egui::TextEdit::singleline(&mut d.username).desired_width(110.0));
                    });
                });

                ui.small("认证方式");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut d.auth_type, "password".into(), "密码");
                    ui.selectable_value(&mut d.auth_type, "key".into(), "私钥");
                    ui.selectable_value(&mut d.auth_type, "agent".into(), "Agent");
                });

                if d.auth_type == "password" {
                    ui.small(if d.has_saved_password {
                        "密码（留空保留系统凭据中已保存密码）"
                    } else {
                        "SSH 密码"
                    });
                    ui.add(egui::TextEdit::singleline(&mut d.password).password(true));
                    ui.checkbox(&mut d.remember_secret, "记住密码到 Windows 凭据管理器");
                } else if d.auth_type == "key" {
                    ui.small("私钥文件路径");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut d.key_path)
                                .desired_width((ui.available_width() - 56.0).max(80.0)),
                        );
                        if ui.small_button("浏览").clicked() {
                            let _ = tx.send(CommandMessage::PickSshKey);
                        }
                    });
                    ui.small(if d.has_saved_passphrase {
                        "私钥口令（留空保留已保存口令）"
                    } else {
                        "私钥口令（无口令可留空）"
                    });
                    ui.add(egui::TextEdit::singleline(&mut d.passphrase).password(true));
                    ui.checkbox(&mut d.remember_secret, "记住口令到 Windows 凭据管理器");
                }

                ui.small("跳板机（可选）");
                let cur_id = d.id.clone();
                let current_jump_label = self
                    .ssh
                    .profiles
                    .iter()
                    .find(|p| p["id"].as_str() == Some(d.jump_profile_id.as_str()))
                    .and_then(|p| p["name"].as_str())
                    .unwrap_or("直连（不使用跳板机）")
                    .to_owned();
                egui::ComboBox::from_id_salt("ssh-jump-combo")
                    .selected_text(current_jump_label)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut d.jump_profile_id,
                            String::new(),
                            "直连（不使用跳板机）",
                        );
                        for p in &self.ssh.profiles {
                            if let (Some(pid), Some(pname)) = (p["id"].as_str(), p["name"].as_str())
                                && pid != cur_id
                            {
                                ui.selectable_value(&mut d.jump_profile_id, pid.to_owned(), pname);
                            }
                        }
                    });

                ui.small("登录后自动执行命令（可选）");
                ui.text_edit_singleline(&mut d.startup_command);
                ui.small("默认 SFTP 远程目录（可选）");
                ui.text_edit_singleline(&mut d.default_remote_dir);

                ui.add_space(6.0);
                let mut save_payload: Option<Value> = None;
                ui.horizontal(|ui| {
                    if ui.add(theme::primary_button("保存")).clicked() {
                        let port = d.port.trim().parse::<u64>().unwrap_or(22);
                        let keepalive = d.keepalive_interval.trim().parse::<u64>().unwrap_or(30);
                        let mut payload = json!({
                            "name": d.name.trim(),
                            "group": d.group.trim(),
                            "host": d.host.trim(),
                            "port": port,
                            "username": d.username.trim(),
                            "auth_type": d.auth_type,
                            "key_path": d.key_path.trim(),
                            "remember_secret": d.remember_secret,
                            "startup_command": d.startup_command.trim(),
                            "default_remote_dir": d.default_remote_dir.trim(),
                            "keepalive_interval": keepalive,
                            "jump_profile_id": d.jump_profile_id,
                        });
                        if !d.id.is_empty() {
                            payload["id"] = json!(d.id);
                        }
                        if !d.password.is_empty() {
                            payload["password"] = json!(d.password);
                        }
                        if !d.passphrase.is_empty() {
                            payload["passphrase"] = json!(d.passphrase);
                        }
                        save_payload = Some(payload);
                        d.editing = false;
                    }
                    if ui.button("取消").clicked() {
                        d.editing = false;
                    }
                });
                if let Some(payload) = save_payload {
                    self.post(tx, "ssh_profile_save", "/api/ssh/profiles", vec![], payload);
                }
            });
    }

    fn render_snippet_list(&mut self, ui: &mut egui::Ui, tx: &Sender<CommandMessage>) {
        if self.ssh.snippet_draft.editing {
            ui.label(egui::RichText::new("编辑命令片段").strong());
            let s = &mut self.ssh.snippet_draft;
            ui.small("名称");
            ui.text_edit_singleline(&mut s.name);
            ui.small("分组");
            ui.text_edit_singleline(&mut s.group);
            ui.small("命令内容");
            ui.add(egui::TextEdit::multiline(&mut s.command).desired_rows(3));
            ui.checkbox(&mut s.auto_enter, "发送后自动回车执行");
            let mut save_payload: Option<Value> = None;
            ui.horizontal(|ui| {
                if ui.add(theme::primary_button("保存")).clicked() {
                    let mut payload = json!({
                        "name": s.name.trim(),
                        "group": s.group.trim(),
                        "command": s.command,
                        "auto_enter": s.auto_enter,
                    });
                    if !s.id.is_empty() {
                        payload["id"] = json!(s.id);
                    }
                    save_payload = Some(payload);
                    s.editing = false;
                }
                if ui.button("取消").clicked() {
                    s.editing = false;
                }
            });
            if let Some(payload) = save_payload {
                self.post(tx, "ssh_snippet_save", "/api/ssh/snippets", vec![], payload);
            }
            return;
        }

        if ui.small_button("＋ 新建命令片段").clicked() {
            self.ssh.snippet_draft = SnippetDraft {
                editing: true,
                id: String::new(),
                group: "常用".into(),
                name: String::new(),
                command: String::new(),
                auto_enter: true,
            };
        }
        ui.add_space(4.0);

        let active_connected = self
            .ssh
            .active_tab
            .as_ref()
            .and_then(|id| self.ssh.tabs.get(id))
            .is_some_and(|t| t.status() == "connected");
        let active_tid = self.ssh.active_tab.clone();
        let mut send_cmd: Option<String> = None;
        let mut del_sid: Option<String> = None;
        let mut edit_snip: Option<Value> = None;

        egui::ScrollArea::vertical()
            .id_salt("ssh-snippets-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for s in &self.ssh.snippets {
                    let sid = s["id"].as_str().unwrap_or("");
                    let name = s["name"].as_str().unwrap_or("");
                    let cmd = s["command"].as_str().unwrap_or("");
                    let auto_enter = s["auto_enter"].as_bool().unwrap_or(true);
                    ui.group(|ui| {
                        ui.label(egui::RichText::new(name).strong());
                        ui.label(egui::RichText::new(cmd).monospace().small().color(theme::MUTED));
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(active_connected, theme::primary_button("执行").small())
                                .clicked()
                            {
                                send_cmd = Some(if auto_enter {
                                    format!("{}\r", cmd.trim_end_matches(['\r', '\n']))
                                } else {
                                    cmd.to_owned()
                                });
                            }
                            if ui.small_button("编辑").clicked() {
                                edit_snip = Some(s.clone());
                            }
                            if ui.small_button("删除").clicked() {
                                del_sid = Some(sid.to_owned());
                            }
                        });
                    });
                }
            });

        if let (Some(tid), Some(data)) = (active_tid, send_cmd) {
            let _ = tx.send(CommandMessage::SshInput { tab_id: tid, data });
        }
        if let Some(s) = edit_snip {
            self.ssh.snippet_draft = SnippetDraft {
                editing: true,
                id: s["id"].as_str().unwrap_or("").to_owned(),
                group: s["group"].as_str().unwrap_or("常用").to_owned(),
                name: s["name"].as_str().unwrap_or("").to_owned(),
                command: s["command"].as_str().unwrap_or("").to_owned(),
                auto_enter: s["auto_enter"].as_bool().unwrap_or(true),
            };
        }
        if let Some(sid) = del_sid {
            let path = format!("/api/ssh/snippets/{}/delete", segment(&sid));
            self.post(tx, "ssh_snippet_delete", &path, vec![], json!({}));
        }
    }

    fn render_ssh_center(&mut self, ui: &mut egui::Ui, tx: &Sender<CommandMessage>) {
        // Tab bar
        let mut switch_to: Option<String> = None;
        let mut close_id: Option<String> = None;
        let mut reconnect_id: Option<String> = None;

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for tid in &self.ssh.tab_order {
                let Some(tab) = self.ssh.tabs.get(tid) else {
                    continue;
                };
                let selected = self.ssh.active_tab.as_deref() == Some(tid);
                let dot_color = match tab.status() {
                    "connected" => CONNECTED_DOT,
                    "connecting" | "host_key_confirm" | "auth_required" => theme::WARNING,
                    "error" => theme::ERROR,
                    _ => theme::MUTED,
                };
                egui::Frame::new()
                    .fill(if selected { theme::SURFACE } else { theme::SUBTLE })
                    .stroke(egui::Stroke::new(
                        1.0,
                        if selected { theme::ACCENT_BORDER } else { theme::BORDER },
                    ))
                    .corner_radius(egui::CornerRadius::same(7))
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.colored_label(dot_color, "●");
                            if ui
                                .add(egui::Button::selectable(selected, tab.title()).frame(false))
                                .clicked()
                            {
                                switch_to = Some(tid.clone());
                            }
                            if tab.status() != "connected"
                                && tab.status() != "connecting"
                                && ui.small_button("↻").on_hover_text("重新连接").clicked()
                            {
                                reconnect_id = Some(tid.clone());
                            }
                            if ui.small_button("×").on_hover_text("关闭终端").clicked() {
                                close_id = Some(tid.clone());
                            }
                        });
                    });
            }
        });

        if let Some(tid) = switch_to {
            self.ssh.active_tab = Some(tid);
        }
        if let Some(tid) = reconnect_id {
            let path = format!("/api/ssh/tabs/{}/reconnect", segment(&tid));
            self.post(tx, "ssh_tab_reconnect", &path, vec![], json!({}));
        }
        if let Some(tid) = close_id {
            let _ = tx.send(CommandMessage::SshDisconnectWs { tab_id: tid.clone() });
            let path = format!("/api/ssh/tabs/{}/close", segment(&tid));
            self.post(tx, "ssh_tab_close", &path, vec![], json!({}));
            self.ssh.tab_order.retain(|x| x != &tid);
            self.ssh.tabs.remove(&tid);
            if self.ssh.active_tab.as_deref() == Some(&tid) {
                self.ssh.active_tab = self.ssh.tab_order.first().cloned();
            }
        }

        ui.add_space(4.0);

        if self.ssh.find_open {
            theme::banner(ui, theme::SURFACE, theme::BORDER, |ui| {
                ui.horizontal(|ui| {
                    ui.label("查找：");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.ssh.find_query)
                            .desired_width(180.0)
                            .hint_text("关键字"),
                    );
                    if let Some(tab) = self
                        .ssh
                        .active_tab
                        .as_ref()
                        .and_then(|id| self.ssh.tabs.get_mut(id))
                    {
                        let hits = tab.term.find_all(&self.ssh.find_query);
                        ui.small(format!("{} 处", hits.len()));
                        if !hits.is_empty() && ui.small_button("↑").clicked() {
                            self.ssh.find_index = if self.ssh.find_index == 0 {
                                hits.len() - 1
                            } else {
                                self.ssh.find_index - 1
                            };
                            tab.term.jump_to_line(hits[self.ssh.find_index % hits.len()]);
                        }
                        if !hits.is_empty() && ui.small_button("↓").clicked() {
                            self.ssh.find_index = (self.ssh.find_index + 1) % hits.len();
                            tab.term.jump_to_line(hits[self.ssh.find_index]);
                        }
                    }
                    if ui.small_button("关闭").clicked() {
                        self.ssh.find_open = false;
                        self.ssh.find_query.clear();
                    }
                });
            });
            ui.add_space(4.0);
        }

        let Some(active_tid) = self.ssh.active_tab.clone() else {
            self.render_ssh_welcome(ui, tx);
            return;
        };
        let Some(tab) = self.ssh.tabs.get_mut(&active_tid) else {
            self.render_ssh_welcome(ui, tx);
            return;
        };

        // Security Host Key TOFU Confirmation / Auth Prompt overlay banner
        let status = tab.status().to_owned();
        if status == "host_key_confirm" {
            let hk = tab.info["pending_host_key"].clone();
            let mismatch = hk["status"].as_str() == Some("mismatch");
            theme::banner(
                ui,
                if mismatch { theme::ERROR_SOFT } else { theme::WARNING_SOFT },
                if mismatch { theme::ERROR } else { theme::WARNING },
                |ui| {
                    ui.label(
                        egui::RichText::new(if mismatch {
                            "! 警告：远程服务器主机密钥发生变更（可能存在重装或中间人攻击）"
                        } else {
                            "首次连接主机指纹核验"
                        })
                        .strong(),
                    );
                    ui.label(format!(
                        "主机：{}  |  算法：{}",
                        hk["host_label"].as_str().unwrap_or(""),
                        hk["algorithm"].as_str().unwrap_or("")
                    ));
                    ui.label(
                        egui::RichText::new(format!(
                            "当前指纹：{}",
                            hk["fingerprint"].as_str().unwrap_or("")
                        ))
                        .monospace(),
                    );
                    if mismatch {
                        ui.label(
                            egui::RichText::new(format!(
                                "历史指纹：{}",
                                hk["expected_fingerprint"].as_str().unwrap_or("")
                            ))
                            .monospace(),
                        );
                    }
                    ui.horizontal(|ui| {
                        if ui.add(theme::primary_button("信任并连接")).clicked() {
                            let path = format!("/api/ssh/tabs/{}/trust-host", segment(&active_tid));
                            self.post(tx, "ssh_trust_host", &path, vec![], json!({}));
                        }
                        if ui.button("取消").clicked() {
                            let _ = tx.send(CommandMessage::SshDisconnectWs {
                                tab_id: active_tid.clone(),
                            });
                            let path = format!("/api/ssh/tabs/{}/close", segment(&active_tid));
                            self.post(tx, "ssh_tab_close", &path, vec![], json!({}));
                            self.ssh.tab_order.retain(|x| x != &active_tid);
                            self.ssh.tabs.remove(&active_tid);
                            self.ssh.active_tab = self.ssh.tab_order.first().cloned();
                        }
                    });
                },
            );
            return;
        }

        if status == "auth_required" {
            let prompt = tab.info["auth_prompt"].clone();
            let is_passphrase = prompt["kind"].as_str() == Some("passphrase");
            let has_profile = !tab.info["profile_id"].as_str().unwrap_or("").is_empty();
            let mut auth_body: Option<Value> = None;
            theme::card(ui, |ui| {
                ui.label(
                    egui::RichText::new(
                        prompt["message"]
                            .as_str()
                            .unwrap_or("请输入 SSH 认证凭据"),
                    )
                    .strong(),
                );
                let input_resp = ui.add(
                    egui::TextEdit::singleline(&mut tab.auth_secret)
                        .password(true)
                        .desired_width(260.0)
                        .hint_text(if is_passphrase { "私钥口令" } else { "登录密码" }),
                );
                if has_profile {
                    ui.checkbox(&mut tab.auth_remember, "保存到 Windows 凭据管理器");
                }
                let enter_submit = input_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.add(theme::primary_button("登录连接")).clicked() || enter_submit)
                    && !tab.auth_secret.is_empty()
                {
                    let mut body = json!({"remember": tab.auth_remember});
                    if is_passphrase {
                        body["passphrase"] = json!(tab.auth_secret);
                    } else {
                        body["password"] = json!(tab.auth_secret);
                    }
                    auth_body = Some(body);
                }
            });
            if let Some(body) = auth_body {
                let path = format!("/api/ssh/tabs/{}/reconnect", segment(&active_tid));
                self.post(tx, "ssh_tab_reconnect", &path, vec![], body);
            }
            return;
        }

        let mut do_reconnect = false;
        if status == "error" || status == "disconnected" {
            let err_text = tab.info["error"].as_str().unwrap_or("").to_owned();
            if !err_text.is_empty() {
                theme::banner(ui, theme::ERROR_SOFT, theme::ERROR, |ui| {
                    ui.horizontal(|ui| {
                        ui.colored_label(theme::ERROR, &err_text);
                        if ui.small_button("重新连接").clicked() {
                            do_reconnect = true;
                        }
                    });
                });
                ui.add_space(4.0);
            }
        }
        if do_reconnect {
            let path = format!("/api/ssh/tabs/{}/reconnect", segment(&active_tid));
            self.post(tx, "ssh_tab_reconnect", &path, vec![], json!({}));
            return;
        }

        // Sync OSC 7 CWD if changed
        let term_cwd = tab.term.remote_cwd.clone();
        let should_init_sftp_candidate = status == "connected"
            && self.ssh.show_sftp
            && tab.sftp_entries.is_empty()
            && !tab.sftp_loading
            && tab.sftp_error.is_empty();

        let term_res = terminal::render_terminal(
            ui,
            &mut tab.term,
            &active_tid,
            self.ssh.font_size,
            &self.ssh.find_query,
            status == "connected",
        );
        if !term_cwd.is_empty() && tab.sftp_last_synced_cwd != term_cwd {
            tab.sftp_last_synced_cwd = term_cwd;
        }
        let should_init_sftp = should_init_sftp_candidate
            && !self.loading(&format!("ssh_sftp_list:{active_tid}"));

        if !term_res.input_to_send.is_empty() {
            let _ = tx.send(CommandMessage::SshInput {
                tab_id: active_tid.clone(),
                data: term_res.input_to_send,
            });
        }
        if let Some((cols, rows)) = term_res.resized {
            let _ = tx.send(CommandMessage::SshResize {
                tab_id: active_tid.clone(),
                cols,
                rows,
            });
        }
        if term_res.toggle_find {
            self.ssh.find_open = !self.ssh.find_open;
        }
        if term_res.copied_notice {
            self.notice = "已复制终端选中内容".into();
        }
        if let Some(txt) = term_res.send_to_ai {
            self.ssh.send_to_ai_pending = Some(format!(
                "以下是远程服务器终端输出，请帮我分析：\n```\n{}\n```\n",
                txt
            ));
            self.page = crate::panels::Page::Conversation;
        }
        if should_init_sftp {
            self.load_sftp_dir(tx, &active_tid, "");
        }
    }

    fn render_ssh_welcome(&mut self, ui: &mut egui::Ui, tx: &Sender<CommandMessage>) {
        let mut connect_id: Option<String> = None;
        let profiles = self.ssh.profiles.clone();
        egui::ScrollArea::vertical()
            .id_salt("ssh-welcome-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| {
                    theme::card(ui, |ui| {
                        ui.set_max_width(560.0);
                        ui.heading(">_  WindTerm 风格远程工作台");
                        ui.add_space(6.0);
                        ui.label("支持多标签交互式 SSH 终端、主机指纹核验、Windows 凭据管理、常用命令片段与 SFTP 文件管理。");
                        ui.add_space(8.0);
                        ui.small("• 终端支持 vim / htop / tmux 全屏与 256/真彩色、中文宽字符与鼠标划词复制");
                        ui.small("• 左侧可保存服务器（支持密码 / 私钥 / SSH Agent / 跳板机）并管理常用命令片段");
                        ui.small("• 右侧 SFTP 分栏支持远程目录浏览、文件上传下载与小文本文件在线编辑");
                        ui.small("• 遇到报错可点上方「输出发给 AI」直接把终端上下文发给当前对话诊断");
                        ui.add_space(10.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui.add(theme::primary_button("＋ 新建服务器")).clicked() {
                                self.ssh.show_left = true;
                                self.ssh.left_tab = LeftTab::Servers;
                                self.ssh.profile_draft = ProfileDraft::new_empty();
                            }
                            if ui.button("导入 ~/.ssh/config").clicked() {
                                self.post(tx, "ssh_import", "/api/ssh/profiles/import-config", vec![], json!({}));
                            }
                        });

                        if !profiles.is_empty() {
                            ui.add_space(10.0);
                            ui.separator();
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new(format!("已保存服务器（{} 台）— 点击连接", profiles.len()))
                                    .strong(),
                            );
                            ui.add_space(4.0);
                            for p in &profiles {
                                let pid = p["id"].as_str().unwrap_or("");
                                let pname = p["name"].as_str().unwrap_or(pid);
                                let host = p["host"].as_str().unwrap_or("");
                                let port = p["port"].as_u64().unwrap_or(22);
                                let user = p["username"].as_str().unwrap_or("");
                                let group = p["group"].as_str().unwrap_or("");
                                ui.group(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.label(egui::RichText::new(pname).strong());
                                            ui.small(format!("{user}@{host}:{port}  ·  {group}"));
                                        });
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if ui.add(theme::primary_button("连接").small()).clicked() {
                                                connect_id = Some(pid.to_owned());
                                            }
                                        });
                                    });
                                });
                            }
                        }
                    });
                });
            });
        if let Some(pid) = connect_id {
            self.ssh_open_tab(tx, json!({"profile_id": pid}));
        }
    }

    fn load_sftp_dir(&mut self, tx: &Sender<CommandMessage>, tab_id: &str, path: &str) {
        if let Some(tab) = self.ssh.tabs.get_mut(tab_id) {
            tab.sftp_loading = true;
            tab.sftp_error.clear();
        }
        let key = format!("ssh_sftp_list:{tab_id}");
        let url = format!("/api/ssh/tabs/{}/sftp/list", segment(tab_id));
        let query = if path.is_empty() {
            vec![]
        } else {
            vec![("path".into(), path.to_owned())]
        };
        self.get(tx, &key, &url, query);
    }

    fn render_sftp_pane(&mut self, ui: &mut egui::Ui, tx: &Sender<CommandMessage>) {
        let Some(active_tid) = self.ssh.active_tab.clone() else {
            return;
        };
        theme::card(ui, |ui| {
            ui.set_width(ui.available_width().max(1.0));
            ui.set_height((ui.available_height() - 4.0).max(120.0));
            if self.ssh.sftp_editor.open && self.ssh.sftp_editor.tab_id == active_tid {
                self.render_sftp_editor(ui, tx);
                return;
            }

            let Some(tab) = self.ssh.tabs.get_mut(&active_tid) else {
                return;
            };
            let connected = tab.status() == "connected";
            let cur_sftp_cwd = tab.sftp_cwd.clone();
            let mut start_upload = false;
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("SFTP 文件").strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(connected, egui::Button::new("↑ 上传").small())
                        .clicked()
                    {
                        start_upload = true;
                    }
                    if ui
                        .add_enabled(connected, egui::Button::new("＋ 目录").small())
                        .clicked()
                    {
                        self.ssh.sftp_mkdir_open = !self.ssh.sftp_mkdir_open;
                        self.ssh.sftp_mkdir_name.clear();
                    }
                });
            });
            if start_upload {
                let key = format!("ssh_sftp_upload:{active_tid}");
                let id = self.next_request_id(&key);
                let _ = tx.send(CommandMessage::SftpUploadDialog {
                    id,
                    tab_id: active_tid.clone(),
                    remote_dir: cur_sftp_cwd,
                });
                return;
            }
            let Some(tab) = self.ssh.tabs.get_mut(&active_tid) else {
                return;
            };

            if !connected {
                ui.label(
                    egui::RichText::new("连接建立后自动加载远程文件目录。")
                        .small()
                        .color(theme::MUTED),
                );
                return;
            }

            // Path bar
            let mut nav_target: Option<String> = None;
            let parent = tab.sftp_parent.clone();
            let term_cwd = tab.term.remote_cwd.clone();
            ui.horizontal(|ui| {
                if ui.small_button("↑").on_hover_text("上级目录").clicked() && !parent.is_empty() {
                    nav_target = Some(parent);
                }
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut tab.sftp_path_input)
                        .desired_width((ui.available_width() - 62.0).max(80.0)),
                );
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    nav_target = Some(tab.sftp_path_input.trim().to_owned());
                }
                if ui.small_button("↻").on_hover_text("刷新目录").clicked() {
                    nav_target = Some(tab.sftp_cwd.clone());
                }
                if !term_cwd.is_empty()
                    && ui
                        .small_button("同步")
                        .on_hover_text(format!("跟随终端路径：{term_cwd}"))
                        .clicked()
                {
                    nav_target = Some(term_cwd);
                }
            });

            if self.ssh.sftp_mkdir_open {
                let mut mkdir_path: Option<String> = None;
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.ssh.sftp_mkdir_name)
                            .desired_width(130.0)
                            .hint_text("新文件夹名"),
                    );
                    if ui.small_button("创建").clicked() && !self.ssh.sftp_mkdir_name.trim().is_empty() {
                        let base = tab.sftp_cwd.trim_end_matches('/');
                        let name = self.ssh.sftp_mkdir_name.trim().trim_start_matches('/');
                        mkdir_path = Some(if base.is_empty() {
                            format!("/{name}")
                        } else {
                            format!("{base}/{name}")
                        });
                        self.ssh.sftp_mkdir_open = false;
                    }
                    if ui.small_button("取消").clicked() {
                        self.ssh.sftp_mkdir_open = false;
                    }
                });
                if let Some(p) = mkdir_path {
                    let key = format!("ssh_sftp_mut:{active_tid}");
                    let url = format!("/api/ssh/tabs/{}/sftp/mkdir", segment(&active_tid));
                    self.post(tx, &key, &url, vec![], json!({"path": p}));
                    return;
                }
            }

            if !tab.sftp_error.is_empty() {
                ui.colored_label(theme::ERROR, &tab.sftp_error);
            }

            let selected_path = tab.sftp_selected.clone();
            let entries = tab.sftp_entries.clone();
            let mut open_preview: Option<String> = None;

            egui::ScrollArea::vertical()
                .id_salt(("sftp-entries", &active_tid))
                .auto_shrink([false, false])
                .max_height((ui.available_height() - 52.0).max(80.0))
                .show(ui, |ui| {
                    for entry in &entries {
                        let name = entry["name"].as_str().unwrap_or("");
                        let path = entry["path"].as_str().unwrap_or("");
                        let is_dir = entry["is_dir"].as_bool().unwrap_or(false);
                        let size = entry["size"].as_u64().unwrap_or(0);
                        let mode = entry["mode"].as_str().unwrap_or("");
                        let selected = selected_path.as_deref() == Some(path);
                        let icon = if is_dir { "[目录]" } else { "[文件]" };
                        let row = ui
                            .add_sized(
                                [ui.available_width(), 24.0],
                                theme::row_button(
                                    format!(
                                        "{icon} {name}   {}",
                                        if is_dir {
                                            mode.to_owned()
                                        } else {
                                            format_size(size)
                                        }
                                    ),
                                    selected,
                                ),
                            )
                            .on_hover_text(format!("{path}\n{mode}"));
                        if row.clicked() {
                            if is_dir {
                                nav_target = Some(path.to_owned());
                            } else if let Some(t) = self.ssh.tabs.get_mut(&active_tid) {
                                t.sftp_selected = Some(path.to_owned());
                            }
                        }
                        if row.double_clicked() && !is_dir {
                            open_preview = Some(path.to_owned());
                        }
                    }
                });

            // Selected file action bar
            if let Some(sel) = self
                .ssh
                .tabs
                .get(&active_tid)
                .and_then(|t| t.sftp_selected.clone())
            {
                let fname = sel.rsplit('/').next().unwrap_or("file").to_owned();
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button("预览/编辑").clicked() {
                        open_preview = Some(sel.clone());
                    }
                    if ui.small_button("↓ 下载").clicked() {
                        let key = format!("ssh_sftp_download:{active_tid}");
                        let id = self.next_request_id(&key);
                        let _ = tx.send(CommandMessage::SftpDownloadDialog {
                            id,
                            tab_id: active_tid.clone(),
                            remote_path: sel.clone(),
                            filename: fname,
                        });
                    }
                    if ui.small_button("重命名").clicked() {
                        self.ssh.sftp_rename_from = Some(sel.clone());
                        self.ssh.sftp_rename_to = sel.clone();
                    }
                    if ui.small_button("删除").clicked() {
                        let is_dir = entries
                            .iter()
                            .find(|e| e["path"].as_str() == Some(&sel))
                            .and_then(|e| e["is_dir"].as_bool())
                            .unwrap_or(false);
                        self.ssh.sftp_delete_target = Some((sel.clone(), is_dir));
                    }
                });
            }

            if let Some(old_path) = self.ssh.sftp_rename_from.clone() {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.ssh.sftp_rename_to).desired_width(160.0));
                    if ui.small_button("确定").clicked() {
                        let key = format!("ssh_sftp_mut:{active_tid}");
                        let url = format!("/api/ssh/tabs/{}/sftp/rename", segment(&active_tid));
                        let new_path = self.ssh.sftp_rename_to.trim().to_owned();
                        self.ssh.sftp_rename_from = None;
                        self.post(tx, &key, &url, vec![], json!({"old_path": old_path, "new_path": new_path}));
                    }
                    if ui.small_button("取消").clicked() {
                        self.ssh.sftp_rename_from = None;
                    }
                });
            }

            if let Some((del_path, is_dir)) = self.ssh.sftp_delete_target.clone() {
                ui.horizontal(|ui| {
                    ui.colored_label(theme::ERROR, format!("删除 {}？", del_path.rsplit('/').next().unwrap_or(&del_path)));
                    if ui.small_button("确认删除").clicked() {
                        self.ssh.sftp_delete_target = None;
                        let key = format!("ssh_sftp_mut:{active_tid}");
                        let url = format!("/api/ssh/tabs/{}/sftp/delete", segment(&active_tid));
                        self.post(tx, &key, &url, vec![], json!({"path": del_path, "is_dir": is_dir}));
                    }
                    if ui.small_button("取消").clicked() {
                        self.ssh.sftp_delete_target = None;
                    }
                });
            }

            if let Some(path) = nav_target {
                self.load_sftp_dir(tx, &active_tid, &path);
            }
            if let Some(path) = open_preview {
                let key = format!("ssh_sftp_preview:{active_tid}");
                let url = format!("/api/ssh/tabs/{}/sftp/preview", segment(&active_tid));
                self.get(tx, &key, &url, vec![("path".into(), path)]);
            }
        });
    }

    fn render_sftp_editor(&mut self, ui: &mut egui::Ui, tx: &Sender<CommandMessage>) {
        let ed = &mut self.ssh.sftp_editor;
        let path = ed.path.clone();
        let tab_id = ed.tab_id.clone();
        let mut save_content: Option<String> = None;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("远程文件").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("关闭").clicked() {
                    ed.open = false;
                }
                if !ed.is_binary
                    && !ed.truncated
                    && ui
                        .add_enabled(ed.dirty, theme::primary_button("保存").small())
                        .clicked()
                {
                    save_content = Some(ed.text.clone());
                    ed.dirty = false;
                }
            });
        });
        if let Some(content) = save_content {
            let key = format!("ssh_sftp_write:{tab_id}");
            let url = format!("/api/ssh/tabs/{}/sftp/write", segment(&tab_id));
            self.post(tx, &key, &url, vec![], json!({"path": path, "content": content}));
            return;
        }
        let ed = &mut self.ssh.sftp_editor;
        ui.small(format!("{}  ({})", ed.path, format_size(ed.size)));
        if ed.is_binary {
            ui.label("此文件为二进制文件，不支持文本预览。请使用「↓ 下载」保存到本地查看。");
            return;
        }
        if ed.truncated {
            ui.colored_label(theme::WARNING, "文件超过 256 KiB，仅显示只读前段内容，不能直接在线保存。");
        }
        egui::ScrollArea::both()
            .id_salt("sftp-file-editor")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let resp = ui.add_sized(
                    [ui.available_width(), ui.available_height().max(200.0)],
                    egui::TextEdit::multiline(&mut ed.text)
                        .font(egui::FontId::monospace(12.5))
                        .interactive(!ed.truncated),
                );
                if resp.changed() {
                    ed.dirty = true;
                }
            });
    }

    pub fn handle_ssh_api_result(
        &mut self,
        key: &str,
        result: &Result<Value, String>,
        tx: &Sender<CommandMessage>,
    ) -> bool {
        if key == "ssh_state" {
            if let Ok(val) = result {
                self.ssh.apply_state(val, tx);
            }
            return true;
        }
        if matches!(
            key,
            "ssh_profile_save" | "ssh_profile_delete" | "ssh_snippet_save" | "ssh_snippet_delete"
        ) {
            if let Ok(val) = result {
                if let Some(state) = val.get("state") {
                    self.ssh.apply_state(state, tx);
                }
                self.notice = "SSH 配置已更新".into();
            }
            return true;
        }
        if key == "ssh_import" {
            if let Ok(val) = result {
                if let Some(state) = val.get("state") {
                    self.ssh.apply_state(state, tx);
                }
                self.ssh.show_left = true;
                self.ssh.left_tab = LeftTab::Servers;
                self.ssh.profile_draft.editing = false;
                self.ssh.server_filter.clear();
                let added = val["added"].as_u64().unwrap_or(0);
                let skipped = val["skipped"].as_u64().unwrap_or(0);
                let total = self.ssh.profiles.len();
                self.notice = format!(
                    "SSH Config 导入完成：新增 {added} 台，跳过 {skipped} 台（当前共 {total} 台；可在左侧或下方「选择服务器」直接连接）"
                );
            }
            return true;
        }
        if key == "ssh_tab_open" {
            if let Ok(val) = result
                && let Some(tab) = val.get("tab")
                && let Some(tid) = tab["tab_id"].as_str().map(str::to_owned)
            {
                self.ssh.upsert_tab(tab.clone(), tx);
                self.ssh.active_tab = Some(tid);
                self.ssh.quick_target.clear();
            }
            return true;
        }
        if matches!(key, "ssh_tab_reconnect" | "ssh_trust_host") {
            if let Ok(val) = result
                && let Some(tab) = val.get("tab")
            {
                self.ssh.upsert_tab(tab.clone(), tx);
            }
            return true;
        }
        if key == "ssh_tab_close" {
            return true;
        }
        if let Some(tid) = key.strip_prefix("ssh_sftp_list:") {
            if let Some(tab) = self.ssh.tabs.get_mut(tid) {
                tab.sftp_loading = false;
                match result {
                    Ok(val) => {
                        tab.sftp_cwd = val["cwd"].as_str().unwrap_or("").to_owned();
                        tab.sftp_parent = val["parent"].as_str().unwrap_or("").to_owned();
                        tab.sftp_path_input = tab.sftp_cwd.clone();
                        tab.sftp_entries = val["entries"].as_array().cloned().unwrap_or_default();
                        tab.sftp_error.clear();
                    }
                    Err(err) => tab.sftp_error = err.clone(),
                }
            }
            return true;
        }
        if let Some(tid) = key.strip_prefix("ssh_sftp_preview:") {
            if let Ok(val) = result {
                self.ssh.sftp_editor = SftpEditor {
                    open: true,
                    tab_id: tid.to_owned(),
                    path: val["path"].as_str().unwrap_or("").to_owned(),
                    text: val["text"].as_str().unwrap_or("").to_owned(),
                    truncated: val["truncated"].as_bool().unwrap_or(false),
                    is_binary: val["is_binary"].as_bool().unwrap_or(false),
                    size: val["size"].as_u64().unwrap_or(0),
                    dirty: false,
                };
            }
            return true;
        }
        if let Some(tid) = key.strip_prefix("ssh_sftp_write:") {
            if result.is_ok() {
                self.notice = "远程文件已保存".into();
                let cwd = self
                    .ssh
                    .tabs
                    .get(tid)
                    .map(|t| t.sftp_cwd.clone())
                    .unwrap_or_default();
                self.load_sftp_dir(tx, tid, &cwd);
            }
            return true;
        }
        if let Some(tid) = key.strip_prefix("ssh_sftp_mut:") {
            if result.is_ok() {
                let cwd = self
                    .ssh
                    .tabs
                    .get(tid)
                    .map(|t| t.sftp_cwd.clone())
                    .unwrap_or_default();
                self.load_sftp_dir(tx, tid, &cwd);
            }
            return true;
        }
        if let Some(tid) = key.strip_prefix("ssh_sftp_upload:") {
            if let Ok(val) = result
                && val["cancelled"].as_bool() != Some(true)
            {
                let count = val["count"].as_u64().unwrap_or(0);
                self.notice = format!("已上传 {count} 个文件到远程服务器");
                let cwd = self
                    .ssh
                    .tabs
                    .get(tid)
                    .map(|t| t.sftp_cwd.clone())
                    .unwrap_or_default();
                self.load_sftp_dir(tx, tid, &cwd);
            }
            return true;
        }
        if key.starts_with("ssh_sftp_download:") {
            if let Ok(val) = result
                && val["cancelled"].as_bool() != Some(true)
            {
                let local_path = val["local_path"].as_str().unwrap_or("");
                self.notice = format!("已下载到 {local_path}");
            }
            return true;
        }
        false
    }
}

fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1}G", b / GB)
    } else if b >= MB {
        format!("{:.1}M", b / MB)
    } else if b >= KB {
        format!("{:.1}K", b / KB)
    } else {
        format!("{bytes}B")
    }
}
