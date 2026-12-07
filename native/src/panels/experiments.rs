use super::*;

#[derive(Default)]
pub(super) struct Experiments {
    rows: Vec<Value>,
    pub(super) detail: Value,
    pub(super) scope: String,
    title: String,
    hypothesis: String,
    command: String,
    code_files: String,
    input_files: String,
    seed: String,
    parameters: String,
    units: String,
    hardware: String,
    shared: bool,
    parent: String,
    pub(super) editing: bool,
    pub(super) acknowledged: bool,
    result_status: String,
    exit_code: String,
    artifacts: String,
    notes: String,
    metrics: String,
    pub(super) create_key: Option<String>,
    pub(super) create_payload: Option<String>,
}
impl Experiments {
    pub(super) fn new() -> Self {
        Self {
            scope: "unlinked".into(),
            ..Default::default()
        }
    }

    fn query(&self, mode: &str, sid: &str) -> Vec<(String, String)> {
        vec![
            ("mode".into(), mode.into()),
            (
                "sid".into(),
                if self.scope == "unlinked" {
                    String::new()
                } else {
                    sid.into()
                },
            ),
            (
                "scope".into(),
                if self.scope == "project" {
                    "project"
                } else {
                    "session"
                }
                .into(),
            ),
            ("display".into(), "1".into()),
        ]
    }
    fn reset_from(&mut self, source: Option<&Value>) {
        self.editing = true;
        self.acknowledged = false;
        self.parent = source
            .and_then(|r| r["id"].as_str())
            .unwrap_or_default()
            .into();
        let spec = source.map(|r| &r["spec"]);
        let display = source.map(|r| &r["display"]);
        self.title = spec
            .and_then(|v| v["title"].as_str())
            .unwrap_or_default()
            .into();
        self.hypothesis = spec
            .and_then(|v| v["hypothesis"].as_str())
            .unwrap_or_default()
            .into();
        self.command = spec
            .and_then(|v| v["command"].as_str())
            .unwrap_or_default()
            .into();
        self.code_files = spec
            .map(|v| {
                rows(&v["code_files"])
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        self.input_files = spec
            .map(|v| {
                rows(&v["input_files"])
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        self.seed = display
            .and_then(|v| v["seed"].as_str())
            .filter(|s| *s != "null")
            .unwrap_or_default()
            .into();
        self.parameters = display
            .and_then(|v| v["parameters"].as_str())
            .unwrap_or("{}")
            .into();
        self.units = display
            .and_then(|v| v["units"].as_str())
            .unwrap_or("{}")
            .into();
        self.hardware = spec
            .and_then(|v| v["hardware_notes"].as_str())
            .unwrap_or_default()
            .into();
        self.shared = false;
        self.result_status = "succeeded".into();
        self.exit_code.clear();
        self.artifacts.clear();
        self.notes.clear();
        self.metrics = "{}".into();
    }
}

impl Panels {
    pub(super) fn refresh_experiments(&mut self, tx: &Sender<CommandMessage>) {
        let q = self.experiments.query(&self.mode, &self.sid);
        self.get(tx, "experiment_list", "/api/experiments", q);
    }
    pub(super) fn render_experiments(
        &mut self,
        ui: &mut egui::Ui,
        tx: &Sender<CommandMessage>,
        locked: bool,
    ) {
        let list = self.value("experiment_list");
        if !list.is_null() {
            self.experiments.rows = rows(&list);
        }
        let old_scope = self.experiments.scope.clone();
        ui.horizontal_wrapped(|ui| {
            ui.label("范围");
            egui::ComboBox::from_id_salt("experiment-scope-native")
                .selected_text(scope_label(&self.experiments.scope))
                .show_ui(ui, |ui| {
                    for (id, label) in [
                        ("session", "当前会话"),
                        ("unlinked", "未关联会话"),
                        ("project", "项目共享（只读）"),
                    ] {
                        ui.add_enabled_ui(id != "session" || !self.sid.is_empty(), |ui| {
                            ui.selectable_value(&mut self.experiments.scope, id.into(), label);
                        });
                    }
                });
            if ui.button("刷新列表").clicked() {
                self.data.remove("experiment_list");
                self.refresh_experiments(tx);
            }
            if ui
                .add_enabled(
                    !locked && self.experiments.scope != "project",
                    egui::Button::new("＋ 冻结实验计划"),
                )
                .clicked()
            {
                self.experiments.reset_from(None);
            }
        });
        if self.experiments.scope != old_scope {
            self.experiments.rows.clear();
            self.experiments.detail = Value::Null;
            self.data.remove("experiment_detail");
            self.data.remove("experiment_list");
            self.refresh_experiments(tx);
        }
        let mut selected = None;
        for row in &self.experiments.rows {
            let label = format!(
                "{} · {} · {}",
                string(&row["title"]),
                status(row["status"].as_str().unwrap_or("")),
                string(&row["id"])
            );
            if ui
                .selectable_label(self.experiments.detail["id"] == row["id"], label)
                .clicked()
            {
                selected = row["id"].as_str().map(str::to_owned);
            }
        }
        if let Some(id) = selected {
            let q = self.experiments.query(&self.mode, &self.sid);
            self.get(
                tx,
                "experiment_detail",
                &format!("/api/experiments/{}", segment(&id)),
                q,
            );
        }
        if self.experiments.editing {
            self.render_experiment_editor(ui, tx, locked);
            return;
        }
        let detail = self.experiments.detail.clone();
        if detail.is_null() {
            ui.label("实验计划只冻结选定文件、参数和环境元数据；这里不会执行或停止实验命令。");
            return;
        }
        let spec = &detail["spec"];
        ui.separator();
        ui.heading(string(&spec["title"]));
        ui.label(format!(
            "{} · 修订 {} · ID {} · 冻结时间 {}",
            status(detail["status"].as_str().unwrap_or("")),
            detail["revision"],
            string(&detail["id"]),
            string(&detail["baseline"]["captured_at"])
        ));
        for (label, key) in [
            ("假设 / 目标", "hypothesis"),
            ("运行命令（仅记录，不执行）", "command"),
            ("硬件 / 外部资源", "hardware_notes"),
        ] {
            ui.label(label);
            read_text(ui, &string(&spec[key]));
        }
        ui.collapsing("参数与单位", |ui| {
            read_text(
                ui,
                &format!(
                    "参数：{}\n单位：{}\n随机种子：{}",
                    pretty_json(&detail["display"]["parameters"]),
                    pretty_json(&detail["display"]["units"]),
                    pretty_json(&detail["display"]["seed"])
                ),
            );
        });
        for (title, key) in [("源码快照", "code"), ("输入文件", "inputs")] {
            ui.collapsing(title, |ui| {
                for file in rows(&detail["baseline"][key]) {
                    read_text(
                        ui,
                        &format!(
                            "{} · {} · {} bytes",
                            string(&file["path"]),
                            file["sha256"].as_str().unwrap_or("缺失"),
                            file["bytes"]
                        ),
                    );
                }
            });
        }
        if !self.value("experiment_check").is_null() {
            ui.collapsing("条件检查", |ui| {
                read_text(ui, &pretty_json(&self.value("experiment_check")))
            });
        }
        if !detail["outcome"].is_null() {
            ui.collapsing("已登记结果（用户提供，非独立核验）", |ui| {
                read_text(ui, &pretty_json(&detail["outcome"]))
            });
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("检查源码 / 环境条件").clicked() {
                let q = self.experiments.query(&self.mode, &self.sid);
                self.get(
                    tx,
                    "experiment_check",
                    &format!(
                        "/api/experiments/{}/check",
                        segment(detail["id"].as_str().unwrap_or(""))
                    ),
                    q,
                );
            }
            if self.experiments.scope != "project" && ui.button("分叉为新计划").clicked() {
                self.experiments.reset_from(Some(&detail));
            }
            if ui.button("导出 ZIP…").clicked() {
                let q = self.experiments.query(&self.mode, &self.sid);
                let filename = format!("experiment-{}.zip", string(&detail["id"]));
                self.request(
                    tx,
                    "experiment_export",
                    format!(
                        "/api/experiments/{}/export",
                        segment(detail["id"].as_str().unwrap_or(""))
                    ),
                    q,
                    ApiAction::DownloadZip { filename },
                );
            }
        });
        if self.experiments.scope == "project" {
            ui.label("项目共享范围为只读。");
            return;
        }
        match detail["status"].as_str().unwrap_or("") {
            "planned" => {
                ui.separator();
                ui.checkbox(
                    &mut self.experiments.acknowledged,
                    "我确认这里只登记实验开始，不执行或启动计划中的命令。",
                );
                if ui
                    .add_enabled(
                        !locked && self.experiments.acknowledged,
                        egui::Button::new("登记实验开始"),
                    )
                    .clicked()
                {
                    self.experiment_post(
                        tx,
                        "start",
                        json!({"revision":detail["revision"],"acknowledged":true}),
                    );
                }
            }
            "running" => {
                ui.separator();
                ui.checkbox(
                    &mut self.experiments.acknowledged,
                    "我确认这里只登记已经发生的结果，不执行、停止或验证实验。",
                );
                egui::ComboBox::from_label("用户登记结果")
                    .selected_text(status(&self.experiments.result_status))
                    .show_ui(ui, |ui| {
                        for (id, label) in [
                            ("succeeded", "已登记成功"),
                            ("failed", "已登记失败"),
                            ("cancelled", "已登记取消"),
                        ] {
                            ui.selectable_value(
                                &mut self.experiments.result_status,
                                id.into(),
                                label,
                            );
                        }
                    });
                field(ui, "退出码（可选整数）", &mut self.experiments.exit_code);
                multiline(
                    ui,
                    "结果文件路径（项目内，每行一项）",
                    &mut self.experiments.artifacts,
                    3,
                );
                multiline(ui, "备注", &mut self.experiments.notes, 3);
                multiline(ui, "指标 JSON 对象", &mut self.experiments.metrics, 4);
                if ui
                    .add_enabled(
                        !locked && self.experiments.acknowledged,
                        egui::Button::new("仅登记实验结果"),
                    )
                    .clicked()
                {
                    let metrics = match json_object(&self.experiments.metrics, "指标") {
                        Ok(v) => v,
                        Err(e) => {
                            self.error = e;
                            return;
                        }
                    };
                    let code = self.experiments.exit_code.trim().parse::<i32>().ok();
                    let artifacts: Vec<String> = self
                        .experiments
                        .artifacts
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect();
                    let result = json!({"status":self.experiments.result_status,"exit_code":code,"artifacts":artifacts,"notes":self.experiments.notes,"metrics":metrics});
                    self.experiment_post(
                        tx,
                        "finish",
                        json!({"revision":detail["revision"],"acknowledged":true,"result":result}),
                    );
                }
            }
            _ => {}
        }
    }
    fn render_experiment_editor(
        &mut self,
        ui: &mut egui::Ui,
        tx: &Sender<CommandMessage>,
        locked: bool,
    ) {
        ui.separator();
        ui.heading(if self.experiments.parent.is_empty() {
            "冻结新实验计划"
        } else {
            "分叉实验计划"
        });
        field(ui, "实验名称", &mut self.experiments.title);
        multiline(ui, "假设或目标", &mut self.experiments.hypothesis, 3);
        multiline(
            ui,
            "命令（只记录；不会执行）",
            &mut self.experiments.command,
            3,
        );
        multiline(
            ui,
            "源码文件路径（每行一个；必须至少一个）",
            &mut self.experiments.code_files,
            3,
        );
        multiline(
            ui,
            "输入文件路径（每行一个）",
            &mut self.experiments.input_files,
            3,
        );
        field(ui, "随机种子（可选，uint64）", &mut self.experiments.seed);
        multiline(ui, "参数 JSON 对象", &mut self.experiments.parameters, 4);
        multiline(ui, "单位 JSON 对象", &mut self.experiments.units, 3);
        multiline(
            ui,
            "硬件 / 来源 / 资源说明",
            &mut self.experiments.hardware,
            3,
        );
        ui.checkbox(
            &mut self.experiments.shared,
            "明确同意将该冻结记录共享给项目其他会话",
        );
        ui.label(
            "创建只快照白名单文件、哈希、Git 与环境元数据，不运行代码，不上传数据，不修改依赖。",
        );
        ui.horizontal(|ui|{
            if ui.add_enabled(!locked&&!self.mutating(),egui::Button::new("冻结基线")).clicked(){
                let params=match json_object(&self.experiments.parameters,"参数"){Ok(v)=>v,Err(e)=>{self.error=e;return;}};let units=match json_object(&self.experiments.units,"单位"){Ok(v)=>v,Err(e)=>{self.error=e;return;}};
                let seed=if self.experiments.seed.trim().is_empty(){Value::Null}else{match self.experiments.seed.trim().parse::<u64>(){Ok(v)=>json!(v),Err(_)=>{self.error="随机种子必须为 uint64 整数".into();return;}}};
                let spec=json!({"title":self.experiments.title,"hypothesis":self.experiments.hypothesis,"command":self.experiments.command,"code_files":lines(&self.experiments.code_files),"input_files":lines(&self.experiments.input_files),"parameters":params,"units":units,"seed":seed,"hardware_notes":self.experiments.hardware,"shared":self.experiments.shared});
                let stable_spec=serde_json::to_string(&spec).unwrap_or_default();
                if self.experiments.create_payload.as_deref()!=Some(&stable_spec){self.experiments.create_key=Some(operation_id());self.experiments.create_payload=Some(stable_spec);}
                let id=self.experiments.create_key.clone().unwrap_or_else(operation_id);let payload=json!({"spec":spec,"parent_id":if self.experiments.parent.is_empty(){Value::Null}else{json!(self.experiments.parent)},"request_id":id});self.experiment_post(tx,"",payload);
            }
            if ui.button("取消").clicked(){self.experiments.editing=false;}
        });
    }
    fn experiment_post(&mut self, tx: &Sender<CommandMessage>, suffix: &str, payload: Value) {
        let q = self.experiments.query(&self.mode, &self.sid);
        self.post(
            tx,
            "experiment_save",
            &format!("/api/experiments{suffix}"),
            q,
            payload,
        );
    }
}
fn status(s: &str) -> &str {
    match s {
        "planned" => "已冻结",
        "running" => "已登记开始",
        "succeeded" => "已登记成功",
        "failed" => "已登记失败",
        "cancelled" => "已登记取消",
        _ => s,
    }
}

fn scope_label(s: &str) -> &str {
    match s {
        "session" => "当前会话",
        "unlinked" => "未关联会话",
        "project" => "项目共享（只读）",
        _ => "未关联会话",
    }
}

fn lines(s: &str) -> Vec<String> {
    s.lines()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn experiments_start_in_an_explicit_unlinked_scope() {
        let mut experiments = Experiments::new();
        assert_eq!(scope_label(&experiments.scope), "未关联会话");
        let query = experiments.query("agent", "");
        assert!(
            query
                .iter()
                .any(|(key, value)| key == "sid" && value.is_empty())
        );
        assert!(
            query
                .iter()
                .any(|(key, value)| key == "scope" && value == "session")
        );
        experiments.scope = "session".into();
        assert_eq!(
            experiments
                .query("agent", "session-1")
                .iter()
                .find(|(k, _)| k == "sid")
                .map(|(_, v)| v.as_str()),
            Some("session-1")
        );
    }

    #[test]
    fn experiments_page_requests_list_once_and_stops_spinner() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut panels = Panels {
            page: Page::Experiments,
            ..Panels::default()
        };

        panels.ensure_page(&tx);
        let req = match rx.try_recv().expect("initial experiment_list request") {
            CommandMessage::Api(req) => req,
            _ => panic!("expected api request"),
        };
        assert_eq!(req.key, "experiment_list");

        // Subsequent frames while in-flight or after completion must not re-request every frame.
        panels.ensure_page(&tx);
        assert!(rx.try_recv().is_err());

        panels.receive(req.id, req.key, Ok(json!([])), &tx);
        assert!(!panels.loading("experiment_list"));
        panels.ensure_page(&tx);
        assert!(rx.try_recv().is_err());
    }
}
