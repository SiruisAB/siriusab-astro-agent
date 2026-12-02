use super::*;

#[derive(Default)]
pub(super) struct Files {
    pub(super) selected: String,
    filter: String,
    markdown: bool,
    cache: egui_commonmark::CommonMarkCache,
    pub(super) expanded: std::collections::HashSet<String>,
    pub(super) tree_entries: HashMap<String, Vec<Value>>,
    pub(super) tree_width: Option<f32>,
}
#[derive(Default)]
pub(super) struct Skills {
    pub detail: Value,
    zip_name: String,
    official: String,
}

fn subtree_matches(tree: &HashMap<String, Vec<Value>>, folder: &str, filter: &str) -> bool {
    let Some(children) = tree.get(folder) else {
        return false;
    };
    for child in children {
        let name = child["name"].as_str().unwrap_or_default();
        let path = child["path"].as_str().unwrap_or_default();
        if name.to_lowercase().contains(filter) || path.to_lowercase().contains(filter) {
            return true;
        }
        if child["folder"] == true && subtree_matches(tree, path, filter) {
            return true;
        }
    }
    false
}

impl Panels {
    pub(super) fn load_files(&mut self, tx: &Sender<CommandMessage>) {
        self.load_folder(tx, "");
    }

    fn load_folder(&mut self, tx: &Sender<CommandMessage>, folder: &str) {
        let key = if folder.is_empty() {
            "files".to_owned()
        } else {
            format!("files:{folder}")
        };
        self.get(tx, &key, "/api/files", vec![("path".into(), folder.into())]);
    }

    fn refresh_file_tree(&mut self, tx: &Sender<CommandMessage>) {
        self.files.tree_entries.clear();
        self.load_folder(tx, "");
        let expanded: Vec<String> = self.files.expanded.iter().take(20).cloned().collect();
        for folder in expanded {
            self.load_folder(tx, &folder);
        }
    }

    pub fn render_files(&mut self, ui: &mut egui::Ui, tx: &Sender<CommandMessage>, locked: bool) {
        if self.value("files").is_null() && !self.loading("files") {
            self.load_files(tx);
        }
        if self.files.selected.is_empty() {
            self.render_file_browser(ui, tx);
        } else {
            let height = ui.available_height();
            let total_width = ui.available_width();
            const SPLITTER_WIDTH: f32 = 10.0;
            let min_tree = 135.0_f32.min((total_width * 0.45).max(80.0));
            let max_tree = (total_width - SPLITTER_WIDTH - 180.0).max(min_tree);
            let browser_width = self
                .files
                .tree_width
                .unwrap_or_else(|| (total_width * 0.40).clamp(145.0, 260.0))
                .clamp(min_tree, max_tree);
            let preview_width = (total_width - browser_width - SPLITTER_WIDTH).max(1.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.allocate_ui_with_layout(
                    egui::vec2(browser_width, height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(browser_width);
                        self.render_file_browser(ui, tx);
                    },
                );
                let (sep_rect, sep_resp) = ui.allocate_exact_size(
                    egui::vec2(SPLITTER_WIDTH, height.max(1.0)),
                    egui::Sense::click_and_drag(),
                );
                if sep_resp.hovered() || sep_resp.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                let line_color = if sep_resp.dragged() {
                    crate::theme::ACCENT
                } else if sep_resp.hovered() {
                    crate::theme::ACCENT_BORDER
                } else {
                    crate::theme::BORDER
                };
                let line_width = if sep_resp.hovered() || sep_resp.dragged() {
                    2.0
                } else {
                    1.0
                };
                ui.painter().vline(
                    sep_rect.center().x,
                    sep_rect.y_range(),
                    egui::Stroke::new(line_width, line_color),
                );
                if sep_resp.dragged() {
                    let next = (browser_width + sep_resp.drag_delta().x).clamp(min_tree, max_tree);
                    self.files.tree_width = Some(next);
                }
                if sep_resp.double_clicked() {
                    self.files.tree_width = None;
                }
                sep_resp.on_hover_text("拖动调整目录树与预览栏宽度；双击还原默认宽度");
                ui.allocate_ui_with_layout(
                    egui::vec2(preview_width, height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(preview_width);
                        self.render_file_preview(ui, locked);
                    },
                );
            });
        }
    }

    fn render_file_browser(&mut self, ui: &mut egui::Ui, tx: &Sender<CommandMessage>) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.spacing_mut().interact_size.y = 26.0;
            ui.spacing_mut().button_padding = egui::vec2(5.0, 4.0);
            if ui.add(crate::theme::quiet_button("根目录")).clicked() {
                self.files.expanded.clear();
                self.load_files(tx);
            }
            if !self.files.expanded.is_empty()
                && ui.add(crate::theme::quiet_button("收起全部")).clicked()
            {
                self.files.expanded.clear();
            }
            if ui.add(crate::theme::quiet_button("刷新")).clicked() {
                self.refresh_file_tree(tx);
            }
        });
        ui.add(
            egui::TextEdit::singleline(&mut self.files.filter)
                .id_salt("file-tree-filter")
                .desired_width(f32::INFINITY)
                .hint_text("⌕  筛选文件或目录"),
        );
        ui.add_space(4.0);
        let root_entries = self
            .files
            .tree_entries
            .get("")
            .cloned()
            .unwrap_or_else(|| rows(&self.value("files")));
        let filter = self.files.filter.trim().to_lowercase();
        let mut toggle_folder: Option<String> = None;
        let mut open_file: Option<String> = None;
        let mut rendered_any = false;
        egui::ScrollArea::vertical()
            .id_salt("file-list")
            .max_height(ui.available_height().max(0.0))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                rendered_any = self.render_tree_entries(
                    ui,
                    &root_entries,
                    0,
                    &filter,
                    &mut toggle_folder,
                    &mut open_file,
                );
                if !rendered_any && !self.loading("files") {
                    ui.label(
                        egui::RichText::new(if filter.is_empty() {
                            "目录为空或尚未读取。"
                        } else {
                            "没有匹配的文件或目录。"
                        })
                        .small()
                        .color(crate::theme::MUTED),
                    );
                }
            });
        if let Some(folder) = toggle_folder {
            if !self.files.expanded.remove(&folder) {
                self.files.expanded.insert(folder.clone());
                if !self.files.tree_entries.contains_key(&folder)
                    && !self.loading(&format!("files:{folder}"))
                {
                    self.load_folder(tx, &folder);
                }
            }
        }
        if let Some(path) = open_file {
            self.files.selected = path.clone();
            self.data.remove("preview");
            self.get(tx, "preview", "/api/preview", vec![("path".into(), path)]);
        }
    }

    fn render_tree_entries(
        &self,
        ui: &mut egui::Ui,
        entries: &[Value],
        depth: usize,
        filter: &str,
        toggle_folder: &mut Option<String>,
        open_file: &mut Option<String>,
    ) -> bool {
        if depth > 16 {
            return false;
        }
        let mut any = false;
        let indent = depth as f32 * 14.0;
        for entry in entries {
            let name = entry["name"].as_str().unwrap_or_default();
            let path = string(&entry["path"]);
            let is_folder = entry["folder"] == true;
            if !filter.is_empty() {
                let matches_self =
                    name.to_lowercase().contains(filter) || path.to_lowercase().contains(filter);
                let matches_child =
                    is_folder && subtree_matches(&self.files.tree_entries, &path, filter);
                if !matches_self && !matches_child {
                    continue;
                }
            }
            any = true;
            let is_expanded = is_folder && self.files.expanded.contains(&path);
            let label = if is_folder {
                format!("{} {}", if is_expanded { "▾" } else { "▸" }, name)
            } else {
                format!("· {name}")
            };
            let selected = !is_folder && self.files.selected == path;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if indent > 0.0 {
                    ui.add_space(indent);
                }
                let row_width = ui.available_width().max(24.0);
                if ui
                    .add_sized([row_width, 26.0], crate::theme::row_button(label, selected))
                    .on_hover_text(&path)
                    .clicked()
                {
                    if is_folder {
                        *toggle_folder = Some(path.clone());
                    } else {
                        *open_file = Some(path.clone());
                    }
                }
            });
            if is_expanded {
                let child_key = format!("files:{path}");
                if let Some(children) = self.files.tree_entries.get(&path) {
                    if children.is_empty() {
                        ui.horizontal(|ui| {
                            ui.add_space(indent + 16.0);
                            ui.label(
                                egui::RichText::new("（空目录）")
                                    .small()
                                    .color(crate::theme::MUTED),
                            );
                        });
                    } else {
                        self.render_tree_entries(
                            ui,
                            children,
                            depth + 1,
                            filter,
                            toggle_folder,
                            open_file,
                        );
                    }
                } else if self.loading(&child_key) {
                    ui.horizontal(|ui| {
                        ui.add_space(indent + 16.0);
                        ui.spinner();
                        ui.label(
                            egui::RichText::new("读取中…")
                                .small()
                                .color(crate::theme::MUTED),
                        );
                    });
                }
            }
        }
        any
    }

    fn render_file_preview(&mut self, ui: &mut egui::Ui, locked: bool) {
        let path = self.files.selected.clone();
        let preview = self.value("preview");
        let name = path.rsplit(['/', '\\']).next().unwrap_or(&path);
        ui.add(egui::Label::new(egui::RichText::new(name).strong()).truncate())
            .on_hover_text(&path);
        ui.add(
            egui::Label::new(egui::RichText::new(&path).small())
                .wrap()
                .selectable(true),
        );
        ui.horizontal_wrapped(|ui| {
            let can_attach = !locked
                && self.mode == "chat"
                && preview["attach"] == true
                && self.attachments.len() < 8
                && !self.attachments.contains(&path);
            if ui
                .add_enabled(can_attach, egui::Button::new("附加到下一条 Chat 消息"))
                .clicked()
            {
                self.attachments.push(path.clone());
            }
            if ui.button("复制路径").clicked() {
                ui.ctx().copy_text(path.clone());
            }
            if ui.button("关闭预览").clicked() {
                self.files.selected.clear();
                self.data.remove("preview");
            }
        });
        ui.small("仅 Chat 可附加文件，每轮最多 8 个；浏览和预览不会发送文件。");
        if preview["truncated"] == true {
            ui.colored_label(
                egui::Color32::from_rgb(151, 97, 20),
                "预览已截断；附件仍由后端按原规则读取。",
            );
        }
        if let Some(text) = preview["text"].as_str() {
            ui.horizontal_wrapped(|ui| {
                if ui.button("复制全文预览").clicked() {
                    ui.ctx().copy_text(text.to_owned());
                }
                if path.ends_with(".md") {
                    ui.checkbox(&mut self.files.markdown, "Markdown 排版");
                }
            });
            egui::ScrollArea::both()
                .id_salt(("file-preview", path.clone()))
                .auto_shrink([false, false])
                .max_height(ui.available_height().max(0.0))
                .show(ui, |ui| {
                    if self.files.markdown && path.ends_with(".md") {
                        egui_commonmark::CommonMarkViewer::new().show(
                            ui,
                            &mut self.files.cache,
                            text,
                        );
                    } else {
                        let lang = path.rsplit('.').next().unwrap_or("txt");
                        let code_theme = egui_extras::syntax_highlighting::CodeTheme::from_memory(
                            ui.ctx(),
                            ui.style(),
                        );
                        let job = egui_extras::syntax_highlighting::highlight(
                            ui.ctx(),
                            ui.style(),
                            &code_theme,
                            text,
                            lang,
                        );
                        ui.add(egui::Label::new(job).selectable(true).extend());
                    }
                });
        } else if !self.loading("preview") {
            ui.label("此格式不支持文本预览；支持的附件仍可添加。");
        } else {
            ui.spinner();
            ui.label("正在读取文件预览…");
        }
    }

    pub(super) fn render_skills(
        &mut self,
        ui: &mut egui::Ui,
        tx: &Sender<CommandMessage>,
        locked: bool,
    ) {
        let catalog = self.value("skills");
        read_text(
            ui,
            catalog["directory"].as_str().unwrap_or("正在读取项目技能…"),
        );
        ui.label("导入只复制说明与资源，不执行脚本；启用前请审阅完整内容。每轮最多 3 个技能。");
        for warning in rows(&catalog["warnings"]) {
            ui.colored_label(crate::theme::WARNING, string(&warning));
        }
        let writing = self.loading("skill_toggle") || self.loading("skill_import");
        ui.add_enabled_ui(!locked && !writing, |ui| {
            ui.collapsing("导入本地 ZIP / 固定官方目录", |ui| {
                field(
                    ui,
                    "可选技能名（用于 ZIP 中包含多个技能时）",
                    &mut self.skills.zip_name,
                );
                if ui.button("选择 ZIP 并导入（最多 32 MiB）").clicked() {
                    let query = if self.skills.zip_name.trim().is_empty() {
                        vec![]
                    } else {
                        vec![("name".into(), self.skills.zip_name.trim().into())]
                    };
                    self.request(
                        tx,
                        "skill_import",
                        "/api/skills/import".into(),
                        query,
                        ApiAction::UploadZip,
                    );
                }
                if ui.button("读取 Anthropic 官方技能目录").clicked() {
                    self.get(tx, "official", "/api/skills/official", vec![]);
                }
                let official = rows(&self.value("official")["skills"]);
                egui::ComboBox::from_id_salt("official-skill")
                    .selected_text(if self.skills.official.is_empty() {
                        "选择官方技能"
                    } else {
                        &self.skills.official
                    })
                    .show_ui(ui, |ui| {
                        for name in &official {
                            let name = string(name);
                            ui.selectable_value(&mut self.skills.official, name.clone(), name);
                        }
                    });
                if ui
                    .add_enabled(
                        !self.skills.official.is_empty(),
                        egui::Button::new("下载并导入所选官方技能"),
                    )
                    .clicked()
                {
                    self.post(
                        tx,
                        "skill_import",
                        "/api/skills/import",
                        vec![],
                        json!({"source":"anthropics","name":self.skills.official}),
                    );
                }
            });
        });
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            for skill in rows(&catalog["skills"]) {
                let name = string(&skill["name"]);
                let label = format!(
                    "{} · {}",
                    name,
                    if skill["changed"] == true {
                        "需重新审阅"
                    } else if skill["enabled"] == true {
                        "已启用"
                    } else {
                        "未启用"
                    }
                );
                if ui
                    .selectable_label(self.skills.detail["name"] == name, label)
                    .clicked()
                {
                    self.skills.detail = Value::Null;
                    self.get(
                        tx,
                        "skill_detail",
                        &format!("/api/skills/{}", segment(&name)),
                        vec![],
                    );
                }
            }
        });
        let detail = self.skills.detail.clone();
        let Some(name) = detail["name"].as_str() else {
            ui.label("选择技能查看说明、许可证和资源。");
            return;
        };
        ui.heading(name);
        read_text(ui, &string(&detail["description"]));
        read_text(
            ui,
            &format!(
                "许可证：{}\n来源：{}\n环境要求：{}\nSHA-256：{}",
                string(&detail["license"]),
                detail["source"],
                string(&detail["compatibility"]),
                string(&detail["checksum"])
            ),
        );
        ui.add_enabled_ui(!locked && !writing, |ui| {
            if ui.button(if detail["enabled"] == true { "禁用后续加载" } else { "已审阅，启用此版本" }).clicked() {
                self.post(tx, "skill_toggle", &format!("/api/skills/{}/enabled", segment(name)), vec![],
                    json!({"enabled": detail["enabled"] != true, "checksum":detail["checksum"], "revision":catalog["revision"]}));
            }
            let mut selected = self.selected_skills.iter().any(|entry| entry["name"] == name && entry["checksum"] == detail["checksum"]);
            if ui.add_enabled(detail["enabled"] == true, egui::Checkbox::new(&mut selected, "本轮主动使用此技能")).changed() {
                if selected {
                    if self.selected_skills.len() >= 3 { self.error = "每轮最多选择 3 个技能".into(); }
                    else { self.selected_skills.push(json!({"name":name,"checksum":detail["checksum"]})); }
                } else { self.selected_skills.retain(|entry| entry["name"] != name); }
            }
        });
        ui.collapsing("包内资源清单", |ui| {
            if let Some(files) = detail["files"].as_object() {
                for (path, meta) in files {
                    read_text(ui, &format!("{path} · {} bytes", meta["bytes"]));
                }
            }
        });
        ui.separator();
        read_text(ui, &string(&detail["text"]));
    }
}
