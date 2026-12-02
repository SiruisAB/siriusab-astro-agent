use super::*;

#[derive(Default)]
pub(super) struct Memory {
    pub selected: Option<String>,
    pub summary: String,
    pub edits: HashMap<String, String>,
    offset: usize,
    originals: bool,
    pub(super) confirm: bool,
    block: String,
}
#[derive(Default)]
pub(super) struct Knowledge {
    query: String,
    historical: bool,
    pub(super) hits: Value,
    pub(super) source: Value,
    pub(super) editor: bool,
    entry_id: String,
    revision: String,
    title: String,
    keywords: String,
    reference: String,
    quote: String,
    note: String,
    priority: String,
    shared: bool,
}

impl Panels {
    pub(super) fn load_memory_detail(
        &mut self,
        tx: &Sender<CommandMessage>,
        id: Option<String>,
        offset: usize,
    ) {
        let Some(id) = id else {
            self.memory.selected = None;
            self.memory.originals = true;
            self.get(
                tx,
                "memory_detail",
                &self.session_path("memory/originals"),
                vec![
                    ("mode".into(), self.mode.clone()),
                    ("offset".into(), offset.to_string()),
                    ("limit".into(), "50".into()),
                ],
            );
            return;
        };
        self.memory.selected = Some(id.clone());
        self.memory.originals = false;
        self.memory.offset = offset;
        let path = format!("{}/versions/{}", self.session_path("memory"), segment(&id));
        self.get(
            tx,
            "memory_detail",
            &path,
            vec![
                ("mode".into(), self.mode.clone()),
                ("offset".into(), offset.to_string()),
                ("limit".into(), "50".into()),
            ],
        );
    }
    fn load_knowledge_source(&mut self, tx: &Sender<CommandMessage>, reference: String) {
        if self.sid.is_empty() {
            return;
        }
        self.get(
            tx,
            "knowledge_source",
            &self.session_path("memory/source"),
            vec![
                ("mode".into(), self.mode.clone()),
                ("ref".into(), reference),
            ],
        );
    }
    pub(super) fn render_memory(
        &mut self,
        ui: &mut egui::Ui,
        tx: &Sender<CommandMessage>,
        locked: bool,
    ) {
        let state = self.value("memory");
        if state.is_null() {
            ui.label("正在读取会话记忆…");
            return;
        }
        ui.label(format!(
            "记忆修订 {} · 活跃版本 {} · {} 个检查点；完整消息历史始终保留。",
            string(&state["revision"]),
            state["active_version"].as_str().unwrap_or("完整原文"),
            rows(&state["blocks"]).len()
        ));
        ui.horizontal_wrapped(|ui| {
            for (index, version) in rows(&state["versions"]).iter().enumerate() {
                let id = string(&version["version_id"]);
                let kind = match version["kind"].as_str() {
                    Some("edit") => "手动修订",
                    Some("compact") => "压缩",
                    Some("migration") => "旧版迁移",
                    _ => "版本",
                };
                let active = state["active_version"].as_str() == Some(&id);
                let label = format!(
                    "v{} · {}{} · {} 条原文",
                    state["versions"]
                        .as_array()
                        .map_or(0, |a| a.len().saturating_sub(index)),
                    kind,
                    if active { "（使用中）" } else { "" },
                    version["prefix_count"].as_u64().unwrap_or(0)
                );
                if ui
                    .selectable_label(self.memory.selected.as_deref() == Some(&id), label)
                    .clicked()
                {
                    if let Some(old) = self.memory.selected.as_ref() {
                        self.memory
                            .edits
                            .insert(old.clone(), self.memory.summary.clone());
                    }
                    self.data.remove("memory_detail");
                    self.memory.block.clear();
                    self.load_memory_detail(tx, Some(id), 0);
                }
            }
        });
        if rows(&state["versions"]).is_empty() {
            ui.label("暂无摘要版本，可在聊天中使用 /compact 创建。");
        }
        if ui.button("查看完整原文消息（只读）").clicked() {
            self.memory.block.clear();
            self.data.remove("memory_detail");
            self.load_memory_detail(tx, None, 0);
        }
        if !rows(&state["blocks"]).is_empty() {
            ui.collapsing("检查点（只读）", |ui| {
                for block in rows(&state["blocks"]) {
                    let id = string(&block["block_id"]);
                    if ui
                        .selectable_label(
                            self.memory.block == id,
                            format!("{} · {}", string(&block["kind"]), &id[..id.len().min(12)]),
                        )
                        .clicked()
                    {
                        self.memory.block = id.clone();
                        let path = self.session_path(&format!("memory/blocks/{}", segment(&id)));
                        self.get(
                            tx,
                            "memory_detail",
                            &path,
                            vec![("mode".into(), self.mode.clone())],
                        );
                    }
                }
            });
        }
        ui.separator();
        let detail = self.value("memory_detail");
        if self.memory.block.is_empty() && !self.memory.originals && !detail.is_null() {
            ui.label(format!(
                "{} · 模型 {} · 源文校验 {}",
                string(&detail["version_id"]),
                detail["model"].as_str().unwrap_or("未记录"),
                string(&detail["source_hash"])
            ));
            ui.collapsing("与父版本的差异", |ui| {
                read_text(ui, detail["diff"].as_str().unwrap_or("无差异"))
            });
            if detail["compatible"] == true {
                multiline(
                    ui,
                    "编辑摘要（保存将生成新版本，不修改任何原文）",
                    &mut self.memory.summary,
                    10,
                );
                ui.horizontal_wrapped(|ui|{if ui.add_enabled(!locked&&!self.loading("memory_save"),egui::Button::new("保存为新版本并启用")).clicked(){
                    let Some(id)=self.memory.selected.clone() else{return};
                    let payload=json!({"action":"edit","version_id":id,"summary":self.memory.summary,"token":{"revision":state["revision"],"active_version":state["active_version"]}});
                    self.session_post(tx,"memory_save","memory",payload);
                }});
            } else {
                ui.colored_label(
                    crate::theme::WARNING,
                    "该版本与来源不匹配或校验失败，仅供查看，不能恢复。",
                );
            }
            if detail["source_count"].as_u64().unwrap_or(0) > 0 {
                self.render_memory_page_controls(ui, tx, &detail);
            }
        } else if self.memory.originals && !detail.is_null() {
            ui.heading("完整原文（只读）");
            self.render_memory_page_controls(ui, tx, &detail);
        } else if !self.memory.block.is_empty() && !detail.is_null() {
            ui.heading("检查点记录（只读）");
            read_text(ui, &pretty_json(&detail));
        }
        if !self.memory.block.is_empty() && self.loading("memory_detail") {
            ui.spinner();
        }
        ui.separator();
        ui.heading("切换上下文");
        ui.checkbox(
            &mut self.memory.confirm,
            "我了解使用完整原文上下文可能超过模型窗口；消息与所有摘要版本都不会删除。",
        );
        let can_change = !locked
            && !self.mutating()
            && self.memory.confirm
            && self.memory.selected.is_some()
            && detail["compatible"] == true;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(can_change, egui::Button::new("恢复所选摘要版本"))
                .clicked()
            {
                let token =
                    json!({"revision":state["revision"],"active_version":state["active_version"]});
                self.session_post(
                    tx,
                    "memory_save",
                    "memory",
                    json!({"action":"restore","version_id":self.memory.selected,"token":token}),
                );
            }
            if ui
                .add_enabled(
                    !locked
                        && !self.mutating()
                        && self.memory.confirm
                        && state["active_version"].is_string(),
                    egui::Button::new("切换为完整原文"),
                )
                .clicked()
            {
                let token =
                    json!({"revision":state["revision"],"active_version":state["active_version"]});
                self.session_post(
                    tx,
                    "memory_save",
                    "memory",
                    json!({"action":"restore","version_id":null,"token":token}),
                );
            }
            if ui
                .add_enabled(
                    !locked && !self.mutating(),
                    egui::Button::new("重建科研检索索引"),
                )
                .clicked()
            {
                self.session_post(tx, "memory_reindex", "memory/reindex", json!({}));
            }
        });
    }
    fn render_memory_page_controls(
        &mut self,
        ui: &mut egui::Ui,
        tx: &Sender<CommandMessage>,
        detail: &Value,
    ) {
        ui.horizontal(|ui| {
            let total = detail["source_count"].as_u64().unwrap_or(0) as usize;
            let start = self.memory.offset;
            ui.label(format!(
                "{}–{} / {} 条消息",
                if total == 0 { 0 } else { start + 1 },
                (start + 50).min(total),
                total
            ));
            if ui
                .add_enabled(start > 0, egui::Button::new("上一页"))
                .clicked()
            {
                self.load_memory_detail(tx, self.memory.selected.clone(), start.saturating_sub(50));
            }
            if ui
                .add_enabled(start + 50 < total, egui::Button::new("下一页"))
                .clicked()
            {
                self.load_memory_detail(tx, self.memory.selected.clone(), start + 50);
            }
        });
        ui.collapsing("逐条查看原文消息", |ui| {
            for source in rows(&detail["sources"]) {
                ui.group(|ui| {
                    ui.label(format!(
                        "[{}] {} · 修订 {}",
                        source["idx"].as_u64().unwrap_or(0) + 1,
                        string(&source["role"]),
                        source["revision"]
                    ));
                    read_text(ui, &string(&source["content"]));
                });
            }
        });
    }
    pub(super) fn render_knowledge(
        &mut self,
        ui: &mut egui::Ui,
        tx: &Sender<CommandMessage>,
        locked: bool,
    ) {
        let entries = self.value("knowledge");
        if entries.is_null() {
            ui.label("正在读取科研知识…");
            return;
        }
        ui.label("搜索当前会话原文；引用保持原样，解释与推断写入备注。项目共享需要明确勾选。");
        field(ui, "检索词", &mut self.knowledge.query);
        ui.checkbox(&mut self.knowledge.historical, "包括历史 / 已被修订的原文");
        if ui
            .add_enabled(
                !self.loading("knowledge_search"),
                egui::Button::new("搜索原文"),
            )
            .clicked()
        {
            self.get(
                tx,
                "knowledge_search",
                &self.session_path("knowledge/search"),
                vec![
                    ("mode".into(), self.mode.clone()),
                    ("q".into(), self.knowledge.query.clone()),
                    (
                        "history".into(),
                        if self.knowledge.historical { "1" } else { "0" }.into(),
                    ),
                ],
            );
        }
        if !self.knowledge.hits.is_null() {
            ui.label(format!(
                "{} · {} 条命中{}",
                self.knowledge.hits["engine"].as_str().unwrap_or("检索"),
                rows(&self.knowledge.hits["hits"]).len(),
                if rows(&self.knowledge.hits["warnings"]).is_empty() {
                    String::new()
                } else {
                    format!(" · 提示：{}", pretty_json(&self.knowledge.hits["warnings"]))
                }
            ));
        }
        for hit in rows(&self.knowledge.hits["hits"]) {
            ui.group(|ui| {
                let reference = string(&hit["reference"]);
                ui.label(format!(
                    "{} · {}{}",
                    reference,
                    string(&hit["role"]),
                    if hit["historical"] == true {
                        " · 历史资料"
                    } else {
                        ""
                    }
                ));
                read_text(ui, &string(&hit["snippet"]));
                ui.horizontal(|ui| {
                    if ui.button("查看完整原文").clicked() {
                        self.knowledge.reference = reference.clone();
                        self.knowledge.quote = string(&hit["snippet"]);
                        self.load_knowledge_source(tx, reference.clone());
                    }
                    if ui
                        .add_enabled(
                            !locked && !self.mutating(),
                            egui::Button::new("以此来源新建知识"),
                        )
                        .clicked()
                    {
                        self.knowledge.editor = true;
                        self.knowledge.entry_id.clear();
                        self.knowledge.revision.clear();
                        self.knowledge.reference = reference.clone();
                        self.knowledge.quote = string(&hit["snippet"]);
                        self.knowledge.title = self.knowledge.query.chars().take(120).collect();
                        self.knowledge.keywords = self.knowledge.query.clone();
                        self.knowledge.priority = "50".into();
                        self.knowledge.shared = false;
                    }
                });
            });
        }
        let source = self.value("knowledge_source");
        if !source.is_null() {
            ui.collapsing(
                format!(
                    "原文 · {} · SHA-256 {}",
                    string(&source["reference"]),
                    string(&source["checksum"])
                ),
                |ui| read_text(ui, &string(&source["content"])),
            );
        }
        ui.separator();
        ui.heading("知识条目");
        if ui
            .add_enabled(
                !locked && !self.mutating(),
                egui::Button::new("＋ 手动新增"),
            )
            .clicked()
        {
            self.knowledge = Knowledge {
                editor: true,
                priority: "50".into(),
                ..Default::default()
            };
        }
        for row in rows(&entries) {
            ui.group(|ui|{
            ui.heading(string(&row["title"]));ui.label(format!("{} · {} · 修订 {} · 优先级 {}",if row["enabled"]==true{"已启用"}else{"已停用"},if row["scope"]=="project"{"项目共享"}else{"当前会话"},row["revision"],row["priority"]));
            ui.label(format!("触发词：{}",pretty_json(&row["keywords"])));ui.label(format!("来源：{}:{}:{}",string(&row["source_mode"]),string(&row["source_session"]),string(&row["source_reference"])));
            ui.horizontal(|ui|{
                if ui.add_enabled(!locked&&!self.mutating(),egui::Button::new("编辑")).clicked(){self.knowledge.editor=true;self.knowledge.entry_id=string(&row["entry_id"]);self.knowledge.revision=row["revision"].to_string();self.knowledge.title=string(&row["title"]);self.knowledge.keywords=rows(&row["keywords"]).iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");self.knowledge.reference=string(&row["source_reference"]);self.knowledge.quote=string(&row["quote"]);self.knowledge.note=string(&row["note"]);self.knowledge.priority=row["priority"].to_string();self.knowledge.shared=row["scope"]=="project";self.knowledge.source= row.clone();}
                if ui.add_enabled(!locked&&!self.mutating(),egui::Button::new(if row["enabled"]==true{"停用"}else{"启用"})).clicked(){self.session_post(tx,"knowledge_save","knowledge",json!({"action":"toggle","entry_id":row["entry_id"],"revision":row["revision"],"enabled":row["enabled"]!=true}));}
            });
        });
        }
        if self.knowledge.editor {
            ui.separator();
            ui.heading(if self.knowledge.entry_id.is_empty() {
                "新增科研知识"
            } else {
                "编辑科研知识"
            });
            field(ui, "标题", &mut self.knowledge.title);
            field(
                ui,
                "触发词（逗号 / 分号 / 换行分隔）",
                &mut self.knowledge.keywords,
            );
            field(
                ui,
                "来源引用标识（只使用原文搜索结果）",
                &mut self.knowledge.reference,
            );
            multiline(
                ui,
                "原文摘录（可缩短；不要改写）",
                &mut self.knowledge.quote,
                5,
            );
            multiline(
                ui,
                "说明 / 推断（与原文摘录区分）",
                &mut self.knowledge.note,
                4,
            );
            field(ui, "优先级（0–100）", &mut self.knowledge.priority);
            ui.checkbox(
                &mut self.knowledge.shared,
                "明确设置为项目共享知识（影响其他模式）",
            );
            ui.horizontal(|ui|{
                if ui.add_enabled(!locked&&!self.mutating(),egui::Button::new("保存知识条目")).clicked(){
                    let keywords:Vec<String>=self.knowledge.keywords.split([',','，',';','；','\n']).map(str::trim).filter(|v|!v.is_empty()).map(str::to_owned).collect();
                    let priority=match self.knowledge.priority.parse::<u8>(){Ok(v) if v<=100=>v,_=>{self.error="优先级必须为 0–100".into();return;}};
                    let source=if self.knowledge.source.is_object(){self.knowledge.source.clone()}else{Value::Null};
                    let mut payload=json!({"action":"save","title":self.knowledge.title,"keywords":keywords,"source_reference":self.knowledge.reference,"quote":self.knowledge.quote,"note":self.knowledge.note,"priority":priority,"scope":if self.knowledge.shared{"project"}else{"session"},"enabled":source["enabled"].as_bool().unwrap_or(true),"source_mode":source["source_mode"].as_str().unwrap_or(&self.mode),"source_session":source["source_session"].as_str().unwrap_or(&self.sid)});
                    if !self.knowledge.entry_id.is_empty(){payload["entry_id"]=json!(self.knowledge.entry_id);payload["revision"]=self.knowledge.revision.parse::<u64>().ok().map(Value::from).unwrap_or(Value::Null);}
                    self.session_post(tx,"knowledge_save","knowledge",payload);
                }
                if ui.button("取消编辑").clicked(){self.knowledge.editor=false;}
            });
        }
    }
}
