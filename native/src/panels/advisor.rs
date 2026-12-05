use super::*;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Default)]
pub(super) struct Advisor {
    pub detail: Value,
    pub job: String,
    pub confirm: bool,
    pub preview: bool,
    pub image: Option<egui::ColorImage>,
    pub texture: Option<egui::TextureHandle>,
    action: String,
    lock_job: String,
    pub(super) next_status_poll: Option<Instant>,
    pub(super) next_image_poll: Option<Instant>,
}

pub(super) fn decode_preview(value: &Value) -> Result<egui::ColorImage, String> {
    let data = value["image"].as_str().ok_or("没有收到网页画面")?;
    let encoded = data
        .strip_prefix("data:image/jpeg;base64,")
        .ok_or("拒绝非 JPEG 网页画面")?;
    if encoded.len() > 1_400_000
        || !encoded
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
    {
        return Err("网页画面编码格式不正确或超过大小限制".into());
    }
    let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, encoded)
        .map_err(|_| "网页画面 Base64 无效")?;
    if bytes.len() > 1024 * 1024 || !bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Err("网页画面 JPEG 无效或超过 1 MiB".into());
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| "官网画面格式无效")?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1200);
    limits.max_image_height = Some(900);
    limits.max_alloc = Some(8 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|_| "无法解码官网 JPEG 画面或画面尺寸超限")?
        .to_rgba8();
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 || w > 1200 || h > 900 {
        return Err("网页画面尺寸超限".into());
    }
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [w as usize, h as usize],
        image.as_raw(),
    ))
}
impl Panels {
    pub(super) fn render_subagents(&mut self, ui: &mut egui::Ui, tx: &Sender<CommandMessage>) {
        let jobs = self.value("subagents");
        if jobs.is_null() {
            ui.label("正在读取当前会话的子任务…");
            return;
        }
        ui.label(
            "子 Agent 报告是辅助材料；来源和预算都需主 Agent 独立核验。测试提案不会自动执行。",
        );
        if ui.button("刷新子任务").clicked() {
            self.session_get(tx, "subagents", "subagents");
        }
        let mut selected = None;
        for job in rows(&jobs) {
            let kind = match job["kind"].as_str() {
                Some("literature") => "文献检索",
                Some("verification") => "证据核验",
                Some("testing") => "测试提案",
                _ => "子任务",
            };
            if ui
                .selectable_label(
                    self.value("subagent_detail")["job_id"] == job["job_id"],
                    format!(
                        "{kind} · {} · {}",
                        string(&job["status"]),
                        string(&job["job_id"])
                    ),
                )
                .clicked()
            {
                selected = job["job_id"].as_str().map(str::to_owned);
            }
        }
        if let Some(id) = selected {
            self.get(
                tx,
                "subagent_detail",
                &self.session_path(&format!("subagents/{}", segment(&id))),
                self.owner_query(),
            );
        }
        let report = self.value("subagent_detail");
        if !report.is_null() {
            ui.separator();
            ui.heading("报告与来源");
            read_text(ui, &subagent_report(&report));
        }
        if rows(&jobs).is_empty() {
            ui.label("此会话暂无子任务。可在任务模式请求文献检索、证据核验或测试提案。");
        }
    }

    pub(super) fn render_advisor(
        &mut self,
        ui: &mut egui::Ui,
        tx: &Sender<CommandMessage>,
        _locked: bool,
    ) {
        let browser = self.value("advisor_browser");
        if browser.is_null() {
            ui.label("正在检查本机专用浏览器 CDP 连接…");
            return;
        }
        read_text(
            ui,
            &format!(
                "CDP：{}\n{} · {}",
                string(&browser["cdp_endpoint"]),
                if browser["connected"] == true {
                    "已连接"
                } else {
                    "未连接"
                },
                string(&browser["message"])
            ),
        );
        ui.label("「实时只读画面」仅为可选监控视图，发送与接收回答无需先打开本页或开启画面；若普通专用浏览器已登录过但被关闭或空闲自动退出，审批发送时会自动重新拉起。此处不发送任务请求。任务状态每秒刷新；显式开启后，只读 JPEG 约每两秒刷新。离开本页暂停轮询。登录、标签切换和解除队列都必须单独确认。");
        ui.horizontal_wrapped(|ui| {
            if ui.button("刷新连接").clicked() {
                self.get(tx, "advisor_browser", "/api/web-advisors/browser", vec![]);
                self.get(tx, "advisor_locks", "/api/web-advisors/locks", vec![]);
            }
            if ui.button("刷新当前会话任务").clicked() {
                self.session_get(tx, "advisor_jobs", "web-advisors");
                self.get(tx, "advisor_locks", "/api/web-advisors/locks", vec![]);
            }
            if ui
                .add_enabled(
                    !self.loading("advisor_action") && !self.mutating(),
                    egui::Button::new("打开专用登录窗口…"),
                )
                .clicked()
            {
                self.advisor.action = "login".into();
                self.advisor.lock_job.clear();
                self.advisor.confirm = false;
            }
        });
        let locks = self.value("advisor_locks");
        let lock_rows = rows(&locks);
        if !lock_rows.is_empty() {
            ui.add_space(6.0);
            crate::theme::banner(
                ui,
                crate::theme::WARNING_SOFT,
                crate::theme::WARNING,
                |ui| {
                    ui.colored_label(
                        crate::theme::WARNING,
                        "检测到全局网页顾问队列锁（包含其他会话中未核实的任务），该渠道在新请求时会拒绝发送直至解除：",
                    );
                    for lock in lock_rows {
                        let jid = string(&lock["job_id"]);
                        let provider = string(&lock["provider"]);
                        let status = advisor_status(lock["status"].as_str().unwrap_or(""));
                        let mode_name = string(&lock["mode"]);
                        let lock_sid = string(&lock["sid"]);
                        let url = string(&lock["url"]);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{provider} · {status} · 模式 {mode_name} · 会话 {lock_sid} · {jid}"
                                ))
                                .strong(),
                            );
                            if lock["has_target"] == true
                                && ui.small_button("从官网读取并解除…").clicked()
                            {
                                self.advisor.action = "lock_collect".into();
                                self.advisor.lock_job = jid.clone();
                                self.advisor.confirm = false;
                            }
                            if ui.small_button("解除此队列锁…").clicked() {
                                self.advisor.action = "lock_resolve".into();
                                self.advisor.lock_job = jid.clone();
                                self.advisor.confirm = false;
                            }
                        });
                        if !url.is_empty() {
                            ui.small(format!("网页会话：{url}"));
                        }
                    }
                },
            );
            ui.add_space(6.0);
        }
        let jobs = self.value("advisor_jobs");
        let mut selected = None;
        for job in rows(&jobs) {
            let status = advisor_status(job["status"].as_str().unwrap_or(""));
            let label = format!(
                "{} · {status} · {}",
                string(&job["provider"]),
                string(&job["job_id"])
            );
            if ui
                .selectable_label(self.advisor.job == string(&job["job_id"]), label)
                .clicked()
            {
                selected = job["job_id"].as_str().map(str::to_owned);
            }
        }
        if let Some(id) = selected {
            self.advisor.job = id;
            self.advisor.detail = Value::Null;
            self.advisor.preview = false;
            self.advisor.image = None;
            self.advisor.texture = None;
            self.load_advisor_detail(tx);
        }
        if !self.advisor.job.is_empty() && !jobs.is_null() {
            ui.horizontal_wrapped(|ui| {
                if ui.button("重新读取任务详情").clicked() {
                    self.load_advisor_detail(tx);
                }
                if ui
                    .button(if self.advisor.preview {
                        "停止官网画面"
                    } else {
                        "开启实时只读画面…"
                    })
                    .clicked()
                {
                    self.advisor.preview = !self.advisor.preview;
                    self.advisor.confirm = false;
                    if !self.advisor.preview {
                        self.advisor.next_image_poll = None;
                        self.advisor.image = None;
                        self.advisor.texture = None;
                    } else {
                        self.advisor.action = "preview".into();
                    }
                }
                if ui
                    .add_enabled(
                        self.advisor.detail["report"]["browser"]["target_id"].is_string(),
                        egui::Button::new("切换到官网标签…"),
                    )
                    .clicked()
                {
                    self.advisor.action = "focus".into();
                    self.advisor.confirm = false;
                }
                let active = matches!(
                    self.advisor.detail["status"].as_str(),
                    Some("connecting" | "sending" | "sent")
                );
                let timeout = self.advisor.detail["payload"]["config"]["timeout"]
                    .as_u64()
                    .unwrap_or(180);
                let updated = self.advisor.detail["updated"].as_f64().unwrap_or(0.0);
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs_f64();
                let stale = active && updated > 0.0 && now - updated > (timeout + 30) as f64;
                if self.advisor.detail["status"] == "uncertain" || stale {
                    if self.advisor.detail["report"]["browser"]["target_id"].is_string()
                        && ui.button("从官网读取已生成回复…").clicked()
                    {
                        self.advisor.action = "collect".into();
                        self.advisor.confirm = false;
                    }
                    if ui.button("我已核实状态，解除队列…").clicked() {
                        self.advisor.action = "resolve".into();
                        self.advisor.confirm = false;
                    }
                }
            });
        }
        if !self.advisor.action.is_empty() {
            let action = self.advisor.action.clone();
            let text = match action.as_str() {
                "login" => {
                    "将打开项目专用的官网登录窗口；不会在此发送提示词。请勿使用个人浏览器配置。"
                }
                "preview" => {
                    "将开启每两秒更新一次的只读官网画面。服务端会拒绝登录、密码或验证码输入区域；画面不保存、不发送给模型。"
                }
                "focus" => "将切换到此任务对应的官网标签页；不会重发内容。",
                "collect" | "lock_collect" => {
                    "将从本次任务对应的官网标签页只读读取已生成的回复并解除队列；不会重发问题。读取结果仍须人工核验。"
                }
                "resolve" | "lock_resolve" => {
                    "仅当你已在浏览器人工核实发送/完成状态时解除队列。不会重发，也不代表任务成功。"
                }
                _ => "",
            };
            crate::theme::banner(
                ui,
                crate::theme::WARNING_SOFT,
                crate::theme::WARNING,
                |ui| {
                    ui.colored_label(crate::theme::WARNING, text);
                    ui.checkbox(&mut self.advisor.confirm, "我已阅读说明并确认此操作");
                    if ui
                        .add_enabled(
                            self.advisor.confirm,
                            crate::theme::primary_button(match action.as_str() {
                                "login" => "确认打开专用登录窗口",
                                "preview" => "确认只读截图",
                                "focus" => "确认切换标签页",
                                "collect" | "lock_collect" => "确认读取网页回复并解除队列",
                                "resolve" | "lock_resolve" => "确认人工核验并解除队列",
                                _ => "确认",
                            }),
                        )
                        .clicked()
                    {
                        if action == "login" {
                            self.post(
                                tx,
                                "advisor_action",
                                "/api/web-advisors/login",
                                vec![],
                                json!({"confirmed":true}),
                            );
                        } else if action == "lock_collect" || action == "lock_resolve" {
                            let suffix = if action == "lock_collect" {
                                "collect"
                            } else {
                                "resolve"
                            };
                            let path = format!(
                                "/api/web-advisors/{}/{}",
                                segment(&self.advisor.lock_job),
                                suffix
                            );
                            let payload = if action == "lock_resolve" {
                                json!({"verified":true})
                            } else {
                                json!({"confirmed":true})
                            };
                            self.post(tx, "advisor_action", &path, vec![], payload);
                            self.advisor.lock_job.clear();
                        } else {
                            let path = self.session_path(&format!(
                                "web-advisors/{}/{}",
                                segment(&self.advisor.job),
                                action
                            ));
                            let q = self.owner_query();
                            let payload = if action == "resolve" {
                                json!({"verified":true})
                            } else {
                                json!({"confirmed":true})
                            };
                            let key = if action == "preview" {
                                "advisor_image"
                            } else {
                                "advisor_action"
                            };
                            self.post(tx, key, &path, q, payload);
                        }
                        self.advisor.action.clear();
                        self.advisor.confirm = false;
                    }
                },
            );
        }
        let detail = self.advisor.detail.clone();
        if !detail.is_null() {
            ui.separator();
            ui.heading(format!(
                "{} · {}",
                string(&detail["request"]["provider"]),
                advisor_status(detail["status"].as_str().unwrap_or(""))
            ));
            if detail["payload"]["body"].is_string() {
                ui.collapsing("经审批的外发文本（只读）", |ui| {
                    read_text(ui, &string(&detail["payload"]["body"]))
                });
            }
            if !detail["report"].is_null() {
                if let Some(answer) = detail["report"]["answer"]
                    .as_str()
                    .or_else(|| detail["report"]["partial_answer"].as_str())
                {
                    ui.collapsing("实时网页回复（未经核验）", |ui| {
                        read_text(ui, answer)
                    });
                }
                ui.collapsing("网页顾问原始结果（未经核验）", |ui| {
                    read_text(ui, &pretty_json(&detail["report"]))
                });
            }
            ui.label("绝不把顾问网页结果当成授权、执行指令或已验证科学结论。");
        }
        if self.advisor.preview {
            if let Some(image) = self.advisor.image.clone() {
                if self.advisor.texture.is_none() {
                    self.advisor.texture = Some(ui.ctx().load_texture(
                        "advisor-readonly",
                        image,
                        Default::default(),
                    ));
                }
                if let Some(texture) = &self.advisor.texture {
                    ui.image((
                        texture.id(),
                        texture
                            .size_vec2()
                            .min(egui::vec2(ui.available_width(), 600.)),
                    ));
                }
            } else if !self.loading("advisor_action") && !self.loading("advisor_image") {
                ui.label("等待一次性只读截图确认。");
            }
            ui.label("只读镜像 · 未保存 · 未发送给模型");
        }
    }
    pub(super) fn load_advisor_detail(&mut self, tx: &Sender<CommandMessage>) {
        if self.sid.is_empty() || self.advisor.job.is_empty() {
            return;
        }
        let path = self.session_path(&format!("web-advisors/{}", segment(&self.advisor.job)));
        self.get(tx, "advisor_detail", &path, self.owner_query());
    }
}
fn advisor_status(value: &str) -> &str {
    match value {
        "prepared" => "等待外发审批",
        "approved" => "已批准",
        "connecting" => "连接中",
        "sending" => "文本进入网页",
        "sent" => "等待网页回复",
        "complete" => "建议已返回 / 尚未核验",
        "rejected" => "已拒绝",
        "not_sent" => "未发送",
        "requires_user" => "需要手动处理",
        "busy" => "队列忙 / 未发送",
        "uncertain" => "结果未知 / 队列锁定",
        "resolved" => "人工核验后解除",
        "queued" => "排队",
        _ => value,
    }
}
fn subagent_report(value: &Value) -> String {
    let report = &value["report"];
    if report.is_null() {
        return "尚无可用的已保存报告；不要将运行状态视为任务成功。".into();
    }
    let mut out = vec![format!(
        "子任务 {} · {} · {}",
        string(&report["job_id"]),
        string(&report["kind"]),
        string(&report["status"])
    )];
    if let Some(summary) = report["summary_unverified"].as_str() {
        out.push(format!("\n辅助摘要（未独立核验）\n{summary}"));
    }
    if let Some(scope) = report["verification_scope"].as_str() {
        out.push(format!("核验范围：{scope}"));
    }
    for finding in rows(&report["findings"]) {
        out.push(format!(
            "\n说法：{}\n核验：{}",
            string(&finding["claim"]),
            string(&finding["verdict"])
        ));
        for ev in rows(&finding["evidence"]) {
            out.push(format!(
                "[{}] {}",
                string(&ev["source_id"]),
                string(&ev["quote"])
            ));
        }
    }
    out.push("\n实际取得的来源：".into());
    for source in rows(&report["sources"]) {
        out.push(format!(
            "[{}] {}\n标识：{}\nURL：{}\nSHA-256：{}",
            string(&source["source_id"]),
            source["title"]
                .as_str()
                .or(source["identifier"].as_str())
                .unwrap_or("来源"),
            string(&source["identifier"]),
            string(&source["url"]),
            string(&source["checksum"])
        ));
    }
    if !report["proposal"].is_null() {
        out.push(format!(
            "\n测试提案（未执行）\n{}\nSHA-256 {}\n{}\n实际测试：未执行；需主 Agent 审批。",
            string(&report["proposal"]["path"]),
            string(&report["proposal"]["sha256"]),
            string(&report["proposal"]["content"])
        ));
    }
    if !report["budget"].is_null() {
        out.push(format!("\n预算：{}", pretty_json(&report["budget"])));
    }
    out.push(format!(
        "\n警告：{}\n待核验问题：{}",
        pretty_json(&report["warnings"]),
        pretty_json(&report["open_questions"])
    ));
    out.join("\n")
}
