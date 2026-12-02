use eframe::egui;
use serde_json::{Value, json};

use crate::theme;

pub const MODE_CARDS: [(&str, &str, &str); 4] = [
    (
        "agent",
        "Agent · 通用全能模式",
        "适合综合科研与日常任务：可读写项目文件、运行命令（高危操作需审批）、检索 arXiv/ADS 文献、查询 SIMBAD 天体数据，并支持直接拖拽 PDF/图片/表格分析。",
    ),
    (
        "chat",
        "Chat · 文献与问答模式",
        "适合概念问答、公式推导与论文解读：轻量只读，不修改本地文件也不执行 Shell 命令；支持从右侧文件栏附加工作区文档，并自动结合文献与天体工具核实。",
    ),
    (
        "research",
        "Research · 科研构思模式",
        "适合开题调研、查新评估与方案论证：侧重提出创新假设、多角度检索前沿文献、检验物理量级与选择效应，不执行本地命令或改写源码。",
    ),
    (
        "code",
        "Code · 代码工程模式",
        "适合脚本开发、重构与调试：优先使用精确文件读写与编辑工具修改代码，并执行测试/编译验证结果；覆盖写入与敏感命令均受审批保护。",
    ),
];

struct Preset {
    name: &'static str,
    provider: &'static str,
    model: &'static str,
    base_url: &'static str,
    no_key: bool,
}

const PRESETS: [Preset; 4] = [
    Preset {
        name: "DeepSeek",
        provider: "DeepSeek",
        model: "deepseek-chat",
        base_url: "https://api.deepseek.com/v1",
        no_key: false,
    },
    Preset {
        name: "OpenAI 官方",
        provider: "OpenAI",
        model: "gpt-4o-mini",
        base_url: "",
        no_key: false,
    },
    Preset {
        name: "智谱 GLM",
        provider: "智谱 GLM",
        model: "glm-4-plus",
        base_url: "https://open.bigmodel.cn/api/paas/v4",
        no_key: false,
    },
    Preset {
        name: "本地 / 自定义",
        provider: "本地模型",
        model: "",
        base_url: "http://127.0.0.1:8088/v1",
        no_key: true,
    },
];

pub enum OnboardingAction {
    None,
    SaveAndStart,
    Skip,
    ReloadSettings,
}

pub struct OnboardingState {
    pub open: bool,
    pub preferred_mode: String,
    pub preset: usize,
    pub provider: String,
    pub model: String,
    pub base_url: String,
    pub api_type: String,
    pub api_key: String,
    pub no_key: bool,
    pub saving: bool,
    pub error: String,
    pub settings_snapshot: Option<Value>,
    pub target_profile_id: Option<String>,
    pub request_seq: u64,
}

impl Default for OnboardingState {
    fn default() -> Self {
        Self::new(false, "agent")
    }
}

impl OnboardingState {
    pub fn new(open: bool, preferred_mode: &str) -> Self {
        let mode = match preferred_mode {
            "chat" | "research" | "code" | "agent" => preferred_mode,
            _ => "agent",
        };
        let mut state = Self {
            open,
            preferred_mode: mode.to_owned(),
            preset: 0,
            provider: String::new(),
            model: String::new(),
            base_url: String::new(),
            api_type: "chat_completions".to_owned(),
            api_key: String::new(),
            no_key: false,
            saving: false,
            error: String::new(),
            settings_snapshot: None,
            target_profile_id: None,
            request_seq: 0,
        };
        state.apply_preset(0);
        state
    }

    pub fn apply_preset(&mut self, index: usize) {
        let preset = &PRESETS[index.min(PRESETS.len() - 1)];
        self.preset = index.min(PRESETS.len() - 1);
        self.provider = preset.provider.to_owned();
        self.model = preset.model.to_owned();
        self.base_url = preset.base_url.to_owned();
        self.api_type = "chat_completions".to_owned();
        self.no_key = preset.no_key;
        self.error.clear();
    }

    pub fn next_request_id(&mut self) -> u64 {
        self.request_seq = self.request_seq.wrapping_add(1);
        0x8000_0000_0000_0000 | self.request_seq
    }

    pub fn build_save_payload(&mut self) -> Result<(String, Value), String> {
        let model = self.model.trim();
        if model.is_empty() {
            return Err("请填写模型 ID（例如 deepseek-chat 或 gpt-4o-mini）。".to_owned());
        }
        let api_key = self.api_key.trim();
        if !self.no_key && api_key.is_empty() {
            return Err(
                "请填写 API Key；若是本地免鉴权服务请勾选「无需 Key」，或点击「暂时跳过」。"
                    .to_owned(),
            );
        }
        let Some(snapshot) = self.settings_snapshot.as_ref() else {
            return Err("正在读取本机配置，请稍候再试。".to_owned());
        };
        let mut models = snapshot["models"].as_array().cloned().unwrap_or_default();
        for existing in &mut models {
            existing["api_key"] = json!("");
        }
        let new_id = if !models.iter().any(|item| item["id"] == "default") {
            "default".to_owned()
        } else {
            let mut index = 1;
            while models
                .iter()
                .any(|item| item["id"] == format!("model-{index}"))
            {
                index += 1;
            }
            format!("model-{index}")
        };
        let provider = if self.provider.trim().is_empty() {
            model
        } else {
            self.provider.trim()
        };
        let mut entry = json!({
            "id": new_id,
            "label": model,
            "provider": provider,
            "model": model,
            "base_url": self.base_url.trim(),
            "api_type": self.api_type,
            "api_key": if self.no_key { "" } else { api_key },
            "no_key": self.no_key,
            "context_window": Value::Null,
            "stream_usage": Value::Null,
        });
        if model.eq_ignore_ascii_case("qwen3.8-27b-coder390") {
            entry["reasoning_efforts"] = json!(["xhigh"]);
        }
        models.push(entry);
        let mut payload = json!({
            "revision": snapshot["revision"],
            "port": snapshot["port"].as_u64().unwrap_or(8765),
            "models": models,
        });
        if snapshot["web_advisor"].is_object() {
            payload["web_advisor"] = snapshot["web_advisor"].clone();
        }
        self.target_profile_id = Some(new_id.clone());
        Ok((new_id, payload))
    }

    pub fn render(&mut self, ui: &mut egui::Ui, configured_profiles: usize) -> OnboardingAction {
        let mut action = OnboardingAction::None;
        let card_width = ui.available_width().clamp(1.0, 760.0);
        let scroll_height = (ui.available_height() - 74.0).max(120.0);
        egui::ScrollArea::vertical()
            .id_salt("onboarding-wizard")
            .max_height(scroll_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.vertical_centered(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(card_width, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(card_width);
                            ui.horizontal_wrapped(|ui| {
                                theme::pill_badge(
                                    ui,
                                    "首次启动引导",
                                    theme::ACCENT_SOFT,
                                    theme::ACCENT_BORDER,
                                    theme::ACCENT,
                                );
                                ui.heading("欢迎使用 Astro Agent 工作台");
                            });
                            ui.label(
                                egui::RichText::new(
                                    "配置一个模型 API Key（也可先跳过），并挑选你偏好的默认工作模式。",
                                )
                                .color(theme::MUTED),
                            );
                            ui.add_space(8.0);

                            if !self.error.is_empty() {
                                theme::banner(ui, theme::ERROR_SOFT, theme::ERROR, |ui| {
                                    ui.colored_label(theme::ERROR, &self.error);
                                });
                                ui.add_space(8.0);
                            }

                            theme::section(
                                ui,
                                "1. 配置模型 API Key（可选）",
                                Some("密钥仅保存在本机 .workbench/settings.json，不会上传或回显。"),
                                |ui| {
                                    let existing_count = self
                                        .settings_snapshot
                                        .as_ref()
                                        .and_then(|s| s["models"].as_array())
                                        .map_or(configured_profiles, Vec::len);
                                    if existing_count > 0 {
                                        theme::banner(
                                            ui,
                                            theme::ACCENT_SOFT,
                                            theme::ACCENT_BORDER,
                                            |ui| {
                                                ui.label(format!(
                                                    "检测到当前已有 {existing_count} 个模型档案，你可以直接跳过此步，或继续添加新档案。"
                                                ));
                                            },
                                        );
                                        ui.add_space(6.0);
                                    }

                                    ui.label(egui::RichText::new("常用模板").small().color(theme::MUTED));
                                    ui.horizontal_wrapped(|ui| {
                                        for (index, preset) in PRESETS.iter().enumerate() {
                                            let selected = self.preset == index;
                                            let btn = if selected {
                                                egui::Button::new(
                                                    egui::RichText::new(preset.name)
                                                        .strong()
                                                        .color(theme::ACCENT),
                                                )
                                                .fill(theme::ACCENT_SOFT)
                                                .stroke(egui::Stroke::new(1.0, theme::ACCENT_BORDER))
                                            } else {
                                                egui::Button::new(preset.name)
                                            };
                                            if ui.add_enabled(!self.saving, btn).clicked() {
                                                self.apply_preset(index);
                                            }
                                        }
                                    });
                                    ui.add_space(6.0);

                                    ui.add_enabled_ui(!self.saving, |ui| {
                                        ui.columns(2, |cols| {
                                            cols[0].label("供应商名称");
                                            cols[0].add(
                                                egui::TextEdit::singleline(&mut self.provider)
                                                    .desired_width(f32::INFINITY)
                                                    .hint_text("例如 DeepSeek / OpenAI"),
                                            );
                                            cols[1].label("模型 ID");
                                            cols[1].add(
                                                egui::TextEdit::singleline(&mut self.model)
                                                    .desired_width(f32::INFINITY)
                                                    .hint_text("例如 deepseek-chat / gpt-4o-mini"),
                                            );
                                        });
                                        ui.add_space(4.0);
                                        ui.columns(2, |cols| {
                                            cols[0].label("API 基础地址（留空用 OpenAI 官方）");
                                            cols[0].add(
                                                egui::TextEdit::singleline(&mut self.base_url)
                                                    .desired_width(f32::INFINITY)
                                                    .hint_text("https://api.deepseek.com/v1"),
                                            );
                                            cols[1].label("API Key");
                                            cols[1].add_enabled(
                                                !self.no_key,
                                                egui::TextEdit::singleline(&mut self.api_key)
                                                    .password(true)
                                                    .desired_width(f32::INFINITY)
                                                    .hint_text("输入你的 API Key（如 sk-...）"),
                                            );
                                        });
                                        ui.checkbox(
                                            &mut self.no_key,
                                            "本地免鉴权（无需 Key，适用于本地推理服务）",
                                        );
                                    });
                                },
                            );

                            ui.add_space(8.0);

                            theme::section(
                                ui,
                                "2. 选择你喜欢的默认模式",
                                Some("决定启动后默认进入的工作方式；使用过程中可随时在左侧栏一键切换。"),
                                |ui| {
                                    let narrow = ui.available_width() < 560.0;
                                    if narrow {
                                        for (id, title, desc) in MODE_CARDS {
                                            self.render_mode_card(ui, id, title, desc);
                                            ui.add_space(6.0);
                                        }
                                    } else {
                                        for pair in MODE_CARDS.chunks(2) {
                                            ui.columns(2, |cols| {
                                                for (col, (id, title, desc)) in
                                                    cols.iter_mut().zip(pair.iter())
                                                {
                                                    self.render_mode_card(col, id, title, desc);
                                                }
                                            });
                                            ui.add_space(6.0);
                                        }
                                    }
                                },
                            );
                        },
                    );
                });
            });
        ui.add_space(8.0);
        ui.vertical_centered(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(card_width, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(card_width);
                    theme::card(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if self.settings_snapshot.is_none() {
                                ui.spinner();
                                ui.label(
                                    egui::RichText::new("正在连接本机设置服务…")
                                        .small()
                                        .color(theme::MUTED),
                                );
                                if ui.small_button("重试读取").clicked() {
                                    action = OnboardingAction::ReloadSettings;
                                }
                            } else {
                                ui.label(
                                    egui::RichText::new(
                                        "稍后可在左下角「⚙ 设置」中随时修改模型或默认模式。",
                                    )
                                    .small()
                                    .color(theme::MUTED),
                                );
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let can_save = !self.saving && self.settings_snapshot.is_some();
                                    if ui
                                        .add_enabled(
                                            can_save,
                                            theme::primary_button(if self.saving {
                                                "正在保存…"
                                            } else {
                                                "保存 API Key 并开始"
                                            })
                                            .min_size(egui::vec2(148.0, 38.0)),
                                        )
                                        .clicked()
                                    {
                                        action = OnboardingAction::SaveAndStart;
                                    }
                                    if ui
                                        .add_enabled(
                                            !self.saving,
                                            egui::Button::new("暂时跳过，直接进入")
                                                .min_size(egui::vec2(132.0, 38.0)),
                                        )
                                        .clicked()
                                    {
                                        action = OnboardingAction::Skip;
                                    }
                                },
                            );
                        });
                    });
                },
            );
        });
        action
    }

    fn render_mode_card(&mut self, ui: &mut egui::Ui, id: &str, title: &str, desc: &str) {
        let selected = self.preferred_mode == id;
        let fill = if selected {
            theme::ACCENT_SOFT
        } else {
            theme::CANVAS
        };
        let stroke = if selected {
            egui::Stroke::new(1.5, theme::ACCENT)
        } else {
            egui::Stroke::new(1.0, theme::BORDER)
        };
        let response = egui::Frame::new()
            .fill(fill)
            .stroke(stroke)
            .corner_radius(egui::CornerRadius::same(8))
            .inner_margin(egui::Margin::same(11))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(if selected { "●" } else { "○" }).color(
                        if selected {
                            theme::ACCENT
                        } else {
                            theme::MUTED
                        },
                    ));
                    ui.label(egui::RichText::new(title).strong().color(if selected {
                        theme::ACCENT
                    } else {
                        theme::INK
                    }));
                });
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(egui::RichText::new(desc).small().color(theme::MUTED)).wrap(),
                );
            })
            .response
            .interact(egui::Sense::click());
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if response.clicked() && !self.saving {
            self.preferred_mode = id.to_owned();
        }
    }
}
