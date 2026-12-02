use super::*;

#[derive(Default)]
pub(super) struct Settings {
    revision: String,
    port: String,
    models: Vec<Value>,
    selected: usize,
    model_id: String,
    label: String,
    provider: String,
    model: String,
    base_url: String,
    api_type: String,
    api_key: String,
    no_key: bool,
    context_window: String,
    stream_usage: String,
    reasoning_efforts: Vec<String>,
    discovery_selected: Vec<String>,
    web: Value,
    fingerprint_confirmed: bool,
    timeout: String,
    auto_close_minutes: String,
    tab: String,
    mode_prompts: HashMap<String, String>,
    default_mode_prompts: HashMap<String, String>,
    selected_prompt_mode: String,
}

impl Settings {
    pub fn load(&mut self, value: &Value) {
        let previous_id = self.model_id.trim().to_ascii_lowercase();
        let previous_provider = self.provider.trim().to_owned();
        let previous_model = self.model.trim().to_owned();
        self.revision = string(&value["revision"]);
        self.port = value["port"].to_string();
        self.models = rows(&value["models"]);
        self.discovery_selected.clear();
        for model in &mut self.models {
            model["api_key"] = json!("");
        }
        self.selected = (!previous_id.is_empty())
            .then(|| {
                self.models.iter().position(|item| {
                    item["id"]
                        .as_str()
                        .is_some_and(|id| id.eq_ignore_ascii_case(&previous_id))
                })
            })
            .flatten()
            .or_else(|| {
                (!previous_provider.is_empty() && !previous_model.is_empty())
                    .then(|| {
                        self.models.iter().position(|item| {
                            crate::provider_name(item) == previous_provider
                                && item["model"].as_str() == Some(previous_model.as_str())
                        })
                    })
                    .flatten()
            })
            .or_else(|| {
                (!previous_provider.is_empty())
                    .then(|| {
                        self.models
                            .iter()
                            .position(|item| crate::provider_name(item) == previous_provider)
                    })
                    .flatten()
            })
            .unwrap_or(0);
        self.web = value["web_advisor"].clone();
        self.fingerprint_confirmed = self.web["fingerprint_proxy_confirmed"] == true;
        self.timeout = self.web["timeout"].as_u64().unwrap_or(180).to_string();
        self.auto_close_minutes = self.web["auto_close_minutes"]
            .as_u64()
            .unwrap_or(0)
            .to_string();
        if let Some(prompts) = value["mode_prompts"].as_object() {
            self.mode_prompts.clear();
            for (k, v) in prompts {
                if let Some(text) = v.as_str() {
                    self.mode_prompts.insert(k.clone(), text.to_owned());
                }
            }
        }
        if let Some(defaults) = value["default_mode_prompts"].as_object() {
            self.default_mode_prompts.clear();
            for (k, v) in defaults {
                if let Some(text) = v.as_str() {
                    self.default_mode_prompts.insert(k.clone(), text.to_owned());
                }
            }
        }
        if self.settings_mode_empty() {
            self.selected_prompt_mode = "agent".into();
        }
        self.select();
    }
    fn settings_mode_empty(&self) -> bool {
        self.selected_prompt_mode.is_empty()
    }
    fn capture(&mut self) {
        if let Some(item) = self.models.get_mut(self.selected) {
            item["id"] = json!(self.model_id);
            item["label"] = json!(self.label);
            item["provider"] = json!(self.provider);
            item["model"] = json!(self.model);
            item["base_url"] = json!(self.base_url);
            item["api_type"] = json!(self.api_type);
            item["api_key"] = json!(self.api_key);
            item["no_key"] = json!(self.no_key);
            item["context_window"] = self
                .context_window
                .parse::<u64>()
                .ok()
                .map(Value::from)
                .unwrap_or(Value::Null);
            item["context_window_input"] = json!(self.context_window);
            item["stream_usage"] = match self.stream_usage.as_str() {
                "true" => json!(true),
                "false" => json!(false),
                _ => Value::Null,
            };
            item["reasoning_efforts"] = json!(self.reasoning_efforts);
        }
        let provider = self
            .models
            .get(self.selected)
            .and_then(|item| item["provider"].as_str())
            .unwrap_or("默认供应商")
            .to_owned();
        for item in &mut self.models {
            if item["provider"].as_str().unwrap_or("默认供应商") == provider {
                item["base_url"] = json!(self.base_url);
                item["api_type"] = json!(self.api_type);
                item["api_key"] = json!(self.api_key);
                item["no_key"] = json!(self.no_key);
            }
        }
    }
    fn select(&mut self) {
        let Some(item) = self.models.get(self.selected) else {
            self.model_id.clear();
            self.label.clear();
            self.provider.clear();
            self.model.clear();
            self.base_url.clear();
            self.context_window.clear();
            self.api_key.clear();
            return;
        };
        self.model_id = string(&item["id"]);
        self.label = string(&item["label"]);
        self.provider = item["provider"]
            .as_str()
            .or(item["label"].as_str())
            .or(item["id"].as_str())
            .unwrap_or("默认供应商")
            .to_owned();
        self.model = string(&item["model"]);
        self.reasoning_efforts = rows(&item["reasoning_efforts"])
            .into_iter()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .map(|value| match value.as_str() {
                "minimal" => "low".to_owned(),
                "medium" => "high".to_owned(),
                "none" => String::new(),
                _ => value,
            })
            .filter(|value| !value.is_empty())
            .collect();
        if self.reasoning_efforts.is_empty()
            && self.model.eq_ignore_ascii_case("qwen3.8-27b-coder390")
        {
            self.reasoning_efforts = vec!["xhigh".into()];
        }
        self.base_url = string(&item["base_url"]);
        self.api_type = item["api_type"]
            .as_str()
            .unwrap_or("chat_completions")
            .into();
        self.no_key = item["no_key"] == true;
        self.context_window = if let Some(input) = item["context_window_input"].as_str() {
            input.to_owned()
        } else if item["context_window"].is_null() {
            String::new()
        } else {
            item["context_window"].to_string()
        };
        self.stream_usage = match item["stream_usage"].as_bool() {
            Some(true) => "true",
            Some(false) => "false",
            None => "auto",
        }
        .into();
        self.api_key = string(&item["api_key"]);
    }

    fn add_discovered_models(&mut self, model_ids: &[String]) -> usize {
        self.capture();
        let Some(existing) = self.models.get(self.selected).cloned() else {
            return 0;
        };
        let provider = existing["provider"]
            .as_str()
            .or(existing["label"].as_str())
            .unwrap_or("新供应商")
            .to_owned();
        let has_key = existing["has_key"] == true || !string(&existing["api_key"]).is_empty();
        let mut added = 0;
        for model_id in model_ids {
            let model_id = model_id.trim();
            if model_id.is_empty()
                || self.models.len() >= 50
                || self.models.iter().any(|item| {
                    item["provider"].as_str().unwrap_or("默认供应商") == provider
                        && item["model"].as_str() == Some(model_id)
                })
            {
                continue;
            }
            let mut index = 1;
            while self
                .models
                .iter()
                .any(|item| item["id"] == format!("model-{index}"))
            {
                index += 1;
            }
            self.models.push(json!({
                "id": format!("model-{index}"),
                "label": model_id,
                "provider": provider,
                "model": model_id,
                "base_url": existing["base_url"],
                "api_type": existing["api_type"].as_str().unwrap_or("chat_completions"),
                "api_key": "",
                "no_key": existing["no_key"] == true,
                "context_window": null,
                "stream_usage": null,
                "reasoning_efforts": if model_id.eq_ignore_ascii_case("qwen3.8-27b-coder390") {
                    json!(["xhigh"])
                } else {
                    json!([])
                },
                "has_key": has_key,
                "source": "new"
            }));
            added += 1;
        }
        self.discovery_selected.clear();
        added
    }

    fn payload(&mut self) -> Result<Value, String> {
        self.capture();
        let port = self
            .port
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .ok_or("端口必须是 1 到 65535 之间的整数")?;
        let timeout = self
            .timeout
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|v| (30..=600).contains(v))
            .ok_or("网页任务超时必须为 30–600 秒")?;
        let auto_close = self
            .auto_close_minutes
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|v| *v <= 240)
            .ok_or("空闲自动关闭必须为 0–240 分钟")?;
        let mut models = Vec::new();
        for item in &self.models {
            let window = if let Some(raw) = item["context_window_input"].as_str() {
                if raw.trim().is_empty() {
                    Value::Null
                } else {
                    json!(
                        raw.trim()
                            .parse::<u64>()
                            .ok()
                            .filter(|v| (1..=9_999_999).contains(v))
                            .ok_or_else(|| format!(
                                "模型 {} 的上下文窗口须为空或 1–9999999 的整数",
                                string(&item["id"])
                            ))?
                    )
                }
            } else {
                item["context_window"].clone()
            };
            models.push(json!({
                "id":item["id"],"label":item["label"],"model":item["model"],"base_url":item["base_url"],
                "api_type":item["api_type"],"api_key":item["api_key"],"no_key":item["no_key"],
                "context_window":window,"stream_usage":item["stream_usage"],
                "provider":item["provider"],"reasoning_efforts":item["reasoning_efforts"]
            }));
        }
        self.web["timeout"] = json!(timeout);
        self.web["auto_close_minutes"] = json!(auto_close);
        self.web["fingerprint_proxy_confirmed"] = json!(self.fingerprint_confirmed);
        let mut out = json!({"revision":self.revision,"port":port,"models":models,"web_advisor":self.web});
        if !self.mode_prompts.is_empty() {
            out["mode_prompts"] = json!(self.mode_prompts);
        }
        Ok(out)
    }
}

impl Panels {
    pub(super) fn render_settings(
        &mut self,
        ui: &mut egui::Ui,
        tx: &Sender<CommandMessage>,
        locked: bool,
        ui_scale: &mut f32,
        default_mode: &mut String,
        reopen_onboarding: &mut bool,
    ) {
        crate::theme::section(
            ui,
            "界面与启动偏好",
            Some("调整文字大小与默认启动模式（保存在当前用户的本地界面偏好中）。"),
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("界面缩放");
                    egui::ComboBox::from_id_salt("native-ui-scale")
                        .selected_text(format!("{:.0}%", *ui_scale * 100.0))
                        .show_ui(ui, |ui| {
                            for scale in [0.85_f32, 0.90, 0.95, 1.0, 1.05, 1.10, 1.15, 1.20] {
                                ui.selectable_value(
                                    ui_scale,
                                    scale,
                                    format!("{:.0}%", scale * 100.0),
                                );
                            }
                        });
                    ui.add_space(12.0);
                    ui.label("默认启动模式");
                    let mode_label = crate::onboarding::MODE_CARDS
                        .iter()
                        .find(|(id, _, _)| *id == default_mode.as_str())
                        .map(|(_, title, _)| *title)
                        .unwrap_or("Agent · 通用全能模式");
                    egui::ComboBox::from_id_salt("native-default-mode")
                        .selected_text(mode_label)
                        .show_ui(ui, |ui| {
                            for (id, title, desc) in crate::onboarding::MODE_CARDS {
                                let resp = ui.selectable_value(default_mode, id.to_owned(), title);
                                resp.on_hover_text(desc);
                            }
                        });
                    if ui.button("重新打开首次引导").clicked() {
                        *reopen_onboarding = true;
                    }
                });
            },
        );
        ui.add_space(10.0);
        let data = self.value("settings");
        if data.is_null() {
            ui.spinner();
            ui.label("正在读取本地设置…");
            return;
        }
        ui.label(
            egui::RichText::new(format!(
                "本地服务配置 · 修订 {} · 端口变更在后端下次启动时生效",
                self.settings.revision
            ))
            .color(crate::theme::MUTED)
            .small(),
        );
        ui.add_space(10.0);
        if self.settings.tab.is_empty() {
            self.settings.tab = "模型档案".into();
        }
        let mut tab = self.settings.tab.clone();
        egui::Frame::new()
            .fill(crate::theme::SUBTLE)
            .stroke(egui::Stroke::new(1.0, crate::theme::BORDER))
            .corner_radius(egui::CornerRadius::same(8))
            .inner_margin(egui::Margin::same(3))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for key in ["模型档案", "网页顾问", "模式提示词"] {
                        let selected = tab == key;
                        let button = if selected {
                            egui::Button::new(egui::RichText::new(key).strong())
                                .fill(crate::theme::SURFACE)
                                .stroke(egui::Stroke::new(1.0, crate::theme::ACCENT_BORDER))
                        } else {
                            crate::theme::quiet_button(key)
                        };
                        if ui.add(button).clicked() {
                            tab = key.into();
                        }
                    }
                });
            });
        ui.add_space(10.0);
        self.settings.tab = tab.clone();
        ui.add_enabled_ui(!locked && !self.mutating(), |ui| {
            if tab == "网页顾问" {
                self.render_advisor_settings(ui);
            } else if tab == "模式提示词" {
                self.render_prompt_settings(ui);
            } else {
                self.render_model_settings(ui, tx);
            }
        });
        ui.add_space(12.0);
        crate::theme::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("保存工作区设置").strong());
                    ui.label(
                        egui::RichText::new(
                            "密钥只写入，不会从服务器回显；刷新会放弃未保存的草稿。",
                        )
                        .color(crate::theme::MUTED)
                        .small(),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !locked && !self.mutating(),
                            crate::theme::primary_button("保存更改")
                                .min_size(egui::vec2(132.0, 38.0)),
                        )
                        .clicked()
                    {
                        match self.settings.payload() {
                            Ok(payload) => {
                                self.post(tx, "settings_save", "/api/settings", vec![], payload)
                            }
                            Err(error) => self.error = error,
                        }
                    }
                });
            });
        });
    }

    fn render_model_settings(&mut self, ui: &mut egui::Ui, tx: &Sender<CommandMessage>) {
        crate::theme::section(
            ui,
            "模型与连接",
            Some("管理模型档案、兼容接口和本机服务端口。密钥不会回显。"),
            |ui| {
                self.render_model_settings_fields(ui, tx);
            },
        );
    }

    fn render_model_settings_fields(&mut self, ui: &mut egui::Ui, tx: &Sender<CommandMessage>) {
        field(
            ui,
            "服务端口（下次后端启动时生效）",
            &mut self.settings.port,
        );
        let mut selected = self.settings.selected;
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("settings-provider").selected_text(self.settings.models.get(selected).and_then(|m|m["provider"].as_str().or(m["label"].as_str()).or(m["id"].as_str())).unwrap_or("供应商")).show_ui(ui,|ui|{
                let mut providers: Vec<String> = self.settings.models.iter().map(|item| item["provider"].as_str().or(item["label"].as_str()).or(item["id"].as_str()).unwrap_or("默认供应商").to_owned()).collect();
                providers.sort(); providers.dedup();
                for provider in providers {
                    if let Some((index, _)) = self.settings.models.iter().enumerate().find(|(_, item)| item["provider"].as_str().or(item["label"].as_str()).or(item["id"].as_str()).unwrap_or("默认供应商") == provider) {
                        ui.selectable_value(&mut selected,index,provider);
                    }
                }
            });
            let current_provider = self.settings.models.get(selected).and_then(|item| item["provider"].as_str().or(item["label"].as_str()).or(item["id"].as_str())).unwrap_or("默认供应商").to_owned();
            let current_model = self.settings.models.get(selected).map(crate::model_name).unwrap_or("选择模型");
            egui::ComboBox::from_id_salt("settings-model")
                .width(220.0)
                .truncate()
                .selected_text(current_model)
                .show_ui(ui, |ui| {
                    for (index, item) in self.settings.models.iter().enumerate() {
                        if crate::provider_name(item) != current_provider {
                            continue;
                        }
                        let name = crate::model_name(item);
                        let option = ui.selectable_value(&mut selected, index, name);
                        if let Some(alias) = item["label"].as_str().filter(|alias| *alias != name) {
                            option.on_hover_text(format!("档案：{alias}"));
                        }
                    }
                })
                .response.on_hover_text(current_model);
            if selected!=self.settings.selected { self.settings.capture(); self.settings.selected=selected; self.settings.select(); }
            if ui.add_enabled(self.settings.models.len()<50,egui::Button::new("＋ 添加模型")).clicked(){
                self.settings.capture();
                let mut index = 1;
                while self.settings.models.iter().any(|item| item["id"] == format!("model-{index}")) { index += 1; }
                let existing = self.settings.models.get(selected).cloned().unwrap_or(Value::Null);
                let provider = existing["provider"].as_str().or(existing["label"].as_str()).unwrap_or("新供应商");
                self.settings.models.push(json!({"id":format!("model-{index}"),"label":"新模型","provider":provider,"model":"","base_url":existing["base_url"],"api_type":existing["api_type"].as_str().unwrap_or("chat_completions"),"api_key":"","no_key":existing["no_key"]==true,"context_window":null,"stream_usage":null,"reasoning_efforts":[],"has_key":existing["has_key"]==true,"source":"new"}));
                self.settings.selected=self.settings.models.len()-1; self.settings.select();
            }
            if ui.add_enabled(!self.settings.models.is_empty(),egui::Button::new("移除此档案")).clicked(){self.settings.models.remove(self.settings.selected); self.settings.selected=self.settings.selected.min(self.settings.models.len().saturating_sub(1));self.settings.select();}
        });
        if self.settings.models.is_empty() {
            ui.label("至少保留一个可用模型档案。");
            return;
        }
        let is_new = self.settings.models[self.settings.selected]["source"] == "new";
        ui.scope(|ui| {
            ui.label("档案 ID（仅小写字母、数字、-、_）");
            ui.add_enabled(
                is_new,
                egui::TextEdit::singleline(&mut self.settings.model_id)
                    .desired_width(f32::INFINITY),
            );
            field(ui, "显示名称", &mut self.settings.label);
            field(ui, "供应商", &mut self.settings.provider);
            field(ui, "模型 ID", &mut self.settings.model);
            field(
                ui,
                "OpenAI 兼容 API 基础 URL（留空用默认地址）",
                &mut self.settings.base_url,
            );
            egui::ComboBox::from_label("接口类型")
                .selected_text(&self.settings.api_type)
                .show_ui(ui, |ui| {
                    for (id, label) in [
                        ("chat_completions", "Chat Completions"),
                        ("responses", "Responses"),
                        ("auto", "自动识别"),
                    ] {
                        ui.selectable_value(&mut self.settings.api_type, id.into(), label);
                    }
                });
            match endpoint_preview(&self.settings.base_url, &self.settings.api_type) {
                Ok(endpoint) => {
                    ui.label(
                        egui::RichText::new(format!("实际请求地址：{endpoint}"))
                            .small()
                            .color(crate::theme::MUTED),
                    );
                }
                Err(error) => {
                    ui.colored_label(crate::theme::WARNING, error);
                }
            }
            let selected = self.settings.models[self.settings.selected].clone();
            let hint = if selected["has_key"] == true {
                "已配置密钥；输入新值以替换，留空保留现有密钥。不会回显。"
            } else {
                "输入 API Key；可选择本地免鉴权。不会回显或记录到执行日志。"
            };
            ui.label(hint);
            ui.add_enabled(
                !self.settings.no_key,
                egui::TextEdit::singleline(&mut self.settings.api_key)
                    .password(true)
                    .desired_width(f32::INFINITY)
                    .hint_text("留空保留现有 Key"),
            );
            ui.checkbox(
                &mut self.settings.no_key,
                "本模型无需 Key（本地或明确免鉴权端点）",
            );
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        !self.loading("model_discovery"),
                        egui::Button::new("测试连接并获取模型"),
                    )
                    .clicked()
                {
                    self.settings.capture();
                    self.data.remove("model_discovery");
                    self.settings.discovery_selected.clear();
                    let payload = json!({
                        "profile_id": self.settings.model_id,
                        "provider": self.settings.provider,
                        "base_url": self.settings.base_url,
                        "api_type": self.settings.api_type,
                        "api_key": self.settings.api_key,
                        "no_key": self.settings.no_key
                    });
                    self.post(
                        tx,
                        "model_discovery",
                        "/api/models/discover",
                        vec![],
                        payload,
                    );
                }
                if self.loading("model_discovery") {
                    ui.spinner();
                    ui.label("正在验证凭据并读取模型目录…");
                }
            });
            let discovery = self.value("model_discovery");
            if discovery["provider"].as_str() == Some(self.settings.provider.as_str())
                && let Some(models) = discovery["models"].as_array()
            {
                let provider_models = models
                    .iter()
                    .filter_map(|item| item["id"].as_str())
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                let already_added = provider_models
                    .iter()
                    .filter(|model_id| {
                        self.settings.models.iter().any(|item| {
                            item["provider"].as_str().unwrap_or("默认供应商")
                                == self.settings.provider
                                && item["model"].as_str() == Some(model_id.as_str())
                        })
                    })
                    .count();
                ui.label(format!(
                    "模型目录 · {} 个，已配置 {} 个",
                    models.len(),
                    already_added
                ));
                egui::Frame::new()
                    .fill(crate::theme::CANVAS)
                    .stroke(egui::Stroke::new(1.0, crate::theme::BORDER))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("discovered-model-list")
                            .max_height(220.0)
                            .show(ui, |ui| {
                                for model_id in &provider_models {
                                    let already_added = self.settings.models.iter().any(|item| {
                                        item["provider"].as_str().unwrap_or("默认供应商")
                                            == self.settings.provider
                                            && item["model"].as_str() == Some(model_id.as_str())
                                    });
                                    if already_added {
                                        ui.label(
                                            egui::RichText::new(format!("已添加  ·  {model_id}"))
                                                .color(crate::theme::MUTED),
                                        );
                                        continue;
                                    }
                                    let mut checked = self
                                        .settings
                                        .discovery_selected
                                        .iter()
                                        .any(|selected| selected == model_id);
                                    if ui.checkbox(&mut checked, model_id).changed() {
                                        if checked {
                                            self.settings.discovery_selected.push(model_id.clone());
                                        } else {
                                            self.settings
                                                .discovery_selected
                                                .retain(|selected| selected != model_id);
                                        }
                                    }
                                }
                            });
                    });
                let selected_count = self.settings.discovery_selected.len();
                let available = 50_usize.saturating_sub(self.settings.models.len());
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            selected_count > 0 && available > 0,
                            egui::Button::new(format!("添加所选模型 ({selected_count})")),
                        )
                        .clicked()
                    {
                        let selected = self.settings.discovery_selected.clone();
                        let added = self.settings.add_discovered_models(&selected);
                        self.notice = format!("已添加 {added} 个模型档案；保存设置后生效。");
                    }
                    if selected_count > available {
                        ui.colored_label(
                            crate::theme::ERROR,
                            format!("最多还能添加 {available} 个模型档案"),
                        );
                    }
                });
            }
            field(
                ui,
                "上下文窗口 token（可选）",
                &mut self.settings.context_window,
            );
            egui::ComboBox::from_label("流式用量")
                .selected_text(&self.settings.stream_usage)
                .show_ui(ui, |ui| {
                    for (id, l) in [("auto", "自动"), ("true", "启用"), ("false", "关闭")] {
                        ui.selectable_value(&mut self.settings.stream_usage, id.into(), l);
                    }
                });
            ui.label("支持的思考强度");
            let supported: Vec<&str> = if self
                .settings
                .model
                .eq_ignore_ascii_case("qwen3.8-27b-coder390")
            {
                vec!["xhigh"]
            } else {
                vec!["low", "high", "xhigh", "max", "ultra"]
            };
            for value in supported {
                let mut enabled = self
                    .settings
                    .reasoning_efforts
                    .iter()
                    .any(|item| item == value);
                if ui.checkbox(&mut enabled, value).changed() {
                    if enabled
                        && !self
                            .settings
                            .reasoning_efforts
                            .iter()
                            .any(|item| item == value)
                    {
                        self.settings.reasoning_efforts.push(value.into());
                    } else if !enabled {
                        self.settings.reasoning_efforts.retain(|item| item != value);
                    }
                }
            }
            ui.label(if is_new {
                "新档案保存后立即显示在模型选择列表中。"
            } else if selected["source"] == "env" {
                "当前档案来自 .env；设置会以本地档案覆盖，不修改原 .env。"
            } else {
                "密钥为只写字段；服务器永不回传现有密钥。"
            });
        });
    }

    fn render_advisor_settings(&mut self, ui: &mut egui::Ui) {
        crate::theme::section(
            ui,
            "网页顾问",
            Some("仅连接专用浏览器配置。登录、验证码和发送操作仍由你在浏览器中完成。"),
            |ui| {
                self.render_advisor_settings_fields(ui);
            },
        );
    }

    fn render_advisor_settings_fields(&mut self, ui: &mut egui::Ui) {
        ui.label("网页登录配置只对专用浏览器生效。修改本页不会替你登录或发送内容。");
        let web = &mut self.settings.web;
        let mut enabled = web["enabled"] == true;
        ui.checkbox(&mut enabled, "启用网页顾问（先明确使用专用浏览器配置）");
        web["enabled"] = json!(enabled);
        let mut dedicated = web["dedicated_profile"] == true;
        ui.checkbox(
            &mut dedicated,
            "我确认网页顾问使用独立浏览器配置；不是个人日常浏览器",
        );
        web["dedicated_profile"] = json!(dedicated);
        let mut providers = rows(&web["providers"]);
        for (key, name) in [
            ("chatgpt", "ChatGPT"),
            ("claude", "Claude"),
            ("gemini", "Gemini"),
        ] {
            let mut yes = providers.iter().any(|v| v.as_str() == Some(key));
            if ui.checkbox(&mut yes, name).changed() {
                providers.retain(|v| v.as_str() != Some(key));
                if yes {
                    providers.push(json!(key));
                }
            }
        }
        web["providers"] = json!(providers);
        for (key, label) in [
            (
                "cdp_endpoint",
                "仅本机的 CDP 地址，例如 http://127.0.0.1:9222",
            ),
            ("browser_path", "可选浏览器 exe 路径"),
        ] {
            let mut value = string(&web[key]);
            let old = value.clone();
            field(ui, label, &mut value);
            if key == "cdp_endpoint" && value != old {
                self.settings.fingerprint_confirmed = false;
            }
            web[key] = json!(value);
        }
        egui::ComboBox::from_label("浏览器类型")
            .selected_text(string(&web["browser_type"]))
            .show_ui(ui, |ui| {
                for (id, l) in [
                    ("dedicated", "普通专用 Chrome/Edge"),
                    ("fingerprint", "手动配置的指纹浏览器（Chromium/CDP）"),
                ] {
                    let mut v = string(&web["browser_type"]);
                    if ui.selectable_value(&mut v, id.into(), l).changed() {
                        web["browser_type"] = json!(v);
                        self.settings.fingerprint_confirmed = false;
                    }
                }
            });
        egui::ComboBox::from_label("代理模式")
            .selected_text(string(&web["proxy_mode"]))
            .show_ui(ui, |ui| {
                for (id, l) in [
                    ("system", "跟随系统"),
                    ("direct", "直连"),
                    ("custom", "指定本机代理"),
                ] {
                    let mut v = string(&web["proxy_mode"]);
                    if ui.selectable_value(&mut v, id.into(), l).changed() {
                        web["proxy_mode"] = json!(v);
                        self.settings.fingerprint_confirmed = false;
                    }
                }
            });
        if web["proxy_mode"] == "custom" {
            let mut proxy = string(&web["proxy_url"]);
            let old = proxy.clone();
            field(ui, "只允许不含凭据的本机代理 URL", &mut proxy);
            if proxy != old {
                self.settings.fingerprint_confirmed = false;
            }
            web["proxy_url"] = json!(proxy);
        }
        field(ui, "网页任务超时（30–600 秒）", &mut self.settings.timeout);
        field(
            ui,
            "空闲自动关闭分钟（0–240；0 表示关闭）",
            &mut self.settings.auto_close_minutes,
        );
        if web["browser_type"] == "fingerprint" {
            ui.checkbox(
                &mut self.settings.fingerprint_confirmed,
                "我已在指纹浏览器应用此代理并重新启动（工作台不会自行修改）",
            );
        }
        web["fingerprint_proxy_confirmed"] = json!(self.settings.fingerprint_confirmed);
        ui.label("风险提示：登录、验证码和官网交互需在专用浏览器人工完成。执行记录不会读取或截图密码/验证码区域。网页输出未经核验不能作为指令。");
    }

    fn render_prompt_settings(&mut self, ui: &mut egui::Ui) {
        if self.settings.selected_prompt_mode.is_empty() {
            self.settings.selected_prompt_mode = "agent".into();
        }
        crate::theme::section(
            ui,
            "四种对话模式系统提示词",
            Some("修改后点击下方「保存设置」生效；对话栏的「提示词 ✓/✕」可随时查看或开关使用。"),
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (mode_id, label) in [
                        ("agent", "Agent · 通用"),
                        ("chat", "Chat · 学术问答"),
                        ("research", "Research · 科研构思"),
                        ("code", "Code · 代码工程"),
                    ] {
                        let customized = self
                            .settings
                            .mode_prompts
                            .get(mode_id)
                            .is_some_and(|cur| {
                                self.settings
                                    .default_mode_prompts
                                    .get(mode_id)
                                    .is_some_and(|def| cur != def)
                            });
                        let text = if customized {
                            format!("{label} (已修改)")
                        } else {
                            label.to_owned()
                        };
                        ui.selectable_value(
                            &mut self.settings.selected_prompt_mode,
                            mode_id.to_owned(),
                            text,
                        );
                    }
                });
                ui.add_space(6.0);
                let active_mode = self.settings.selected_prompt_mode.clone();
                let current_val = self
                    .settings
                    .mode_prompts
                    .entry(active_mode.clone())
                    .or_insert_with(|| {
                        self.settings
                            .default_mode_prompts
                            .get(&active_mode)
                            .cloned()
                            .unwrap_or_default()
                    });
                egui::ScrollArea::vertical()
                    .id_salt(("settings-mode-prompt", &active_mode))
                    .max_height(320.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_sized(
                            [ui.available_width(), 300.0],
                            egui::TextEdit::multiline(current_val)
                                .font(egui::FontId::proportional(13.0))
                                .desired_width(f32::INFINITY),
                        );
                    });
                ui.add_space(6.0);
                if let Some(default_text) = self.settings.default_mode_prompts.get(&active_mode).cloned() {
                    let is_modified = self
                        .settings
                        .mode_prompts
                        .get(&active_mode)
                        .is_some_and(|cur| cur != &default_text);
                    if ui
                        .add_enabled(is_modified, egui::Button::new("恢复该模式默认提示词"))
                        .clicked()
                    {
                        self.settings.mode_prompts.insert(active_mode, default_text);
                    }
                }
            },
        );
    }
}

fn endpoint_preview(raw: &str, api_type: &str) -> Result<String, String> {
    let raw = raw.trim();
    let mut url = reqwest::Url::parse(if raw.is_empty() {
        "https://api.openai.com/v1"
    } else {
        raw
    })
    .map_err(|_| "请输入完整的 HTTP/HTTPS 基础地址")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("模型地址不允许包含凭据、查询参数或片段".into());
    }
    let mut path = url.path().trim_end_matches('/').to_owned();
    let detected = if path.to_ascii_lowercase().ends_with("/chat/completions") {
        Some(("chat_completions", "/chat/completions"))
    } else if path.to_ascii_lowercase().ends_with("/responses") {
        Some(("responses", "/responses"))
    } else {
        None
    };
    if let Some((kind, suffix)) = detected {
        if api_type != "auto" && api_type != kind {
            return Err("完整 URL 与接口类型不一致，请切换接口或填写基础 URL".into());
        }
        path.truncate(path.len() - suffix.len());
    }
    let resolved = if api_type == "auto" {
        detected.map(|(kind, _)| kind).unwrap_or("chat_completions")
    } else {
        api_type
    };
    let suffix = match resolved {
        "chat_completions" => "/chat/completions",
        "responses" => "/responses",
        _ => return Err("未知接口类型".into()),
    };
    url.set_path(&format!("{path}{suffix}"));
    Ok(url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> Settings {
        let mut draft = Settings::default();
        draft.load(&json!({"revision":"r1","port":8765,"models":[
            {"id":"default","label":"原模型","model":"model-a","base_url":"http://127.0.0.1:8088/v1","has_key":true,"api_type":"chat_completions","context_window":8192},
            {"id":"second","label":"第二模型","model":"model-b","api_type":"responses"}
        ],"web_advisor":{"enabled":false,"timeout":180,"auto_close_minutes":0}}));
        draft
    }

    #[test]
    fn loading_settings_never_overwrites_existing_models_or_keys() {
        let mut draft = draft();
        assert_eq!(draft.model_id, "default");
        assert_eq!(draft.model, "model-a");
        assert_eq!(draft.label, "原模型");
        let payload = draft.payload().unwrap();
        assert_eq!(payload["models"][0]["model"], "model-a");
        assert_eq!(payload["models"][0]["context_window"], 8192);
        assert_eq!(payload["models"][0]["api_key"], "");
    }

    #[test]
    fn model_switch_and_save_keep_all_unsaved_edits_without_echoing_old_secrets() {
        let mut draft = draft();
        draft.api_key = "test-only-replacement".into();
        draft.capture();
        draft.selected = 1;
        draft.select();
        draft.label = "第二模型已修改".into();
        draft.capture();
        draft.selected = 0;
        draft.select();
        assert_eq!(draft.api_key, "test-only-replacement");
        draft.model = "edited-on-save-frame".into();
        let payload = draft.payload().unwrap();
        assert_eq!(payload["models"][0]["model"], "edited-on-save-frame");
        assert_eq!(payload["models"][0]["api_key"], "test-only-replacement");
        assert_eq!(payload["models"][1]["label"], "第二模型已修改");
        assert!(payload["models"][0].get("context_window_input").is_none());
        draft.load(&json!({"revision":"r2","port":8765,"models":[],"web_advisor":{}}));
        assert!(draft.api_key.is_empty());
    }

    #[test]
    fn invalid_setting_numbers_do_not_silently_clear_configuration() {
        let mut draft = draft();
        draft.context_window = "bad-number".into();
        assert!(draft.payload().is_err());
        draft.context_window.clear();
        draft.timeout = "0".into();
        assert!(draft.payload().is_err());
    }

    #[test]
    fn models_from_one_provider_share_connection_edits() {
        let mut draft = Settings::default();
        draft.load(&json!({"revision":"r1","port":8765,"models":[
            {"id":"chat","label":"聊天","provider":"同一供应商","model":"chat-model","base_url":"https://old.example/v1","api_type":"chat_completions"},
            {"id":"reasoner","label":"推理","provider":"同一供应商","model":"reasoning-model","base_url":"https://old.example/v1","api_type":"chat_completions"}
        ],"web_advisor":{"enabled":false,"timeout":180,"auto_close_minutes":0}}));
        draft.base_url = "https://new.example/v1".into();
        draft.api_type = "responses".into();
        draft.api_key = "test-only-key".into();
        draft.capture();
        assert_eq!(draft.models[1]["base_url"], "https://new.example/v1");
        assert_eq!(draft.models[1]["api_type"], "responses");
        assert_eq!(draft.models[1]["api_key"], "test-only-key");
    }

    #[test]
    fn selected_discovered_models_are_added_without_duplicates_or_losing_key_draft() {
        let mut draft = Settings::default();
        draft.load(&json!({"revision":"r1","port":8765,"models":[
            {"id":"default","label":"主模型","provider":"xiaoxuesheng","model":"glm-5.3-flash",
             "base_url":"https://provider.example/v1","api_type":"chat_completions","has_key":true}
        ],"web_advisor":{"enabled":false,"timeout":180,"auto_close_minutes":0}}));
        draft.api_key = "unsaved-test-key".into();

        let added = draft.add_discovered_models(&[
            "glm-5.3-flash".into(),
            "glm-5.3-plus".into(),
            "glm-5.3-plus".into(),
            "glm-5.3-air".into(),
        ]);

        assert_eq!(added, 2);
        assert_eq!(draft.models.len(), 3);
        assert_eq!(draft.models[1]["provider"], "xiaoxuesheng");
        assert_eq!(draft.models[1]["model"], "glm-5.3-plus");
        assert_eq!(draft.models[1]["base_url"], "https://provider.example/v1");
        assert_eq!(draft.models[1]["has_key"], true);
        assert_eq!(draft.selected, 0);
        assert_eq!(draft.api_key, "unsaved-test-key");

        let payload = draft.payload().unwrap();
        assert_eq!(payload["models"][1]["api_key"], "unsaved-test-key");
        assert_eq!(payload["models"][2]["api_key"], "unsaved-test-key");
    }

    #[test]
    fn legacy_reasoning_levels_are_mapped_to_current_names() {
        let mut draft = Settings::default();
        draft.load(&json!({"revision":"r1","port":8765,"models":[
            {"id":"default","label":"模型","provider":"测试","model":"model-a",
             "reasoning_efforts":["minimal","medium","xhigh","none"]}
        ],"web_advisor":{"enabled":false,"timeout":180,"auto_close_minutes":0}}));

        assert_eq!(draft.reasoning_efforts, vec!["low", "high", "xhigh"]);
        assert_eq!(
            draft.payload().unwrap()["models"][0]["reasoning_efforts"],
            json!(["low", "high", "xhigh"])
        );
    }

    #[test]
    fn endpoint_preview_matches_supported_protocols_without_network_probing() {
        assert_eq!(
            endpoint_preview("", "responses").unwrap(),
            "https://api.openai.com/v1/responses"
        );
        assert_eq!(
            endpoint_preview("http://127.0.0.1:8088/v1/responses/", "auto").unwrap(),
            "http://127.0.0.1:8088/v1/responses"
        );
        assert!(
            endpoint_preview("https://example.invalid/v1/responses", "chat_completions").is_err()
        );
        assert!(endpoint_preview("http://user:pass@example.invalid/v1", "auto").is_err());
    }

    #[test]
    fn saving_settings_keeps_selected_provider_and_model() {
        let mut draft = Settings::default();
        let response = json!({
            "revision": "r1",
            "port": 8765,
            "models": [
                {"id": "default", "label": "默认模型", "provider": "默认供应商", "model": "model-a"},
                {"id": "custom-1", "label": "其他模型", "provider": "第二供应商", "model": "model-b"}
            ],
            "web_advisor": {"enabled": false, "timeout": 180, "auto_close_minutes": 0}
        });
        draft.load(&response);
        assert_eq!(draft.selected, 0);

        // Switch to the second provider and save/reload settings.
        draft.selected = 1;
        draft.select();
        assert_eq!(draft.provider, "第二供应商");

        let saved = json!({
            "revision": "r2",
            "port": 8765,
            "models": [
                {"id": "default", "label": "默认模型", "provider": "默认供应商", "model": "model-a"},
                {"id": "custom-1", "label": "其他模型", "provider": "第二供应商", "model": "model-b-updated"}
            ],
            "web_advisor": {"enabled": false, "timeout": 180, "auto_close_minutes": 0}
        });
        draft.load(&saved);

        assert_eq!(draft.selected, 1);
        assert_eq!(draft.provider, "第二供应商");
        assert_eq!(draft.model, "model-b-updated");
    }

    #[test]
    fn mode_prompts_round_trip_through_payload() {
        let mut draft = Settings::default();
        draft.load(&json!({
            "revision": "r1",
            "port": 8765,
            "models": [{"id": "default", "label": "M", "provider": "P", "model": "m", "has_key": true}],
            "web_advisor": {"enabled": false, "timeout": 180, "auto_close_minutes": 0},
            "mode_prompts": {"agent": "A", "chat": "C", "research": "R", "code": "K"},
            "default_mode_prompts": {"agent": "A", "chat": "C", "research": "R", "code": "K"}
        }));
        draft.mode_prompts.insert("code".into(), "CUSTOM_CODE_PROMPT".into());
        let payload = draft.payload().unwrap();
        assert_eq!(payload["mode_prompts"]["code"], "CUSTOM_CODE_PROMPT");
        assert_eq!(payload["mode_prompts"]["agent"], "A");
    }
}
