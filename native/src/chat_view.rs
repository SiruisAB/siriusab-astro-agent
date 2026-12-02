use eframe::egui;
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use serde_json::{Value, json};

use crate::prefs::{local_timestamp, nonnegative_number};
use crate::theme;

pub(crate) fn attachment_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

#[derive(Clone)]
pub(crate) struct ChatMessage {
    pub(crate) role: String,
    pub(crate) text: String,
    pub(crate) details: Value,
}

impl ChatMessage {
    pub(crate) fn now(role: &str, text: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            text: text.into(),
            details: json!({"timestamp": local_timestamp()}),
        }
    }
}

pub(crate) fn render_message_details(ui: &mut egui::Ui, role: &str, details: &Value, streaming: bool) {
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

pub(crate) fn render_chat_bubble(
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

pub(crate) fn message_from_value(value: &Value) -> Option<ChatMessage> {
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
