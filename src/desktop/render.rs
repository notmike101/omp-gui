use eframe::egui::{self, Color32, FontId, Label, RichText, TextFormat, Ui, text::LayoutJob};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

pub const BASE: Color32 = Color32::from_rgb(23, 23, 27);
pub const SIDEBAR: Color32 = Color32::from_rgb(28, 28, 34);
pub const CARD: Color32 = Color32::from_rgb(36, 36, 43);
pub const LINE: Color32 = Color32::from_rgb(48, 48, 58);
pub const TEXT: Color32 = Color32::from_rgb(231, 230, 238);
pub const MUTED: Color32 = Color32::from_rgb(161, 159, 176);
pub const ACCENT: Color32 = Color32::from_rgb(185, 175, 255);
pub const GREEN: Color32 = Color32::from_rgb(149, 219, 178);
pub const RED: Color32 = Color32::from_rgb(255, 155, 163);

fn light(color: Color32) -> Color32 {
    match color {
        BASE => Color32::from_rgb(250, 249, 252),
        SIDEBAR => Color32::from_rgb(242, 241, 247),
        CARD => Color32::from_rgb(235, 233, 244),
        LINE => Color32::from_rgb(210, 207, 222),
        TEXT => Color32::from_rgb(29, 28, 38),
        MUTED => Color32::from_rgb(88, 83, 108),
        ACCENT => Color32::from_rgb(83, 58, 155),
        GREEN => Color32::from_rgb(20, 104, 66),
        RED => Color32::from_rgb(151, 34, 55),
        _ => color,
    }
}

pub(super) fn tint(ui: &Ui, color: Color32) -> Color32 {
    if ui.visuals().dark_mode {
        color
    } else {
        light(color)
    }
}

pub(super) fn frame(ui: &Ui, color: Color32, margin: i8) -> egui::Frame {
    egui::Frame::new()
        .fill(tint(ui, color))
        .inner_margin(margin)
}

pub(super) fn card(ui: &Ui, color: Color32, margin: i8) -> egui::Frame {
    frame(ui, color, margin)
        .corner_radius(8)
        .stroke(egui::Stroke::new(1.0, tint(ui, LINE)))
}

pub(super) fn install(ctx: &egui::Context) {
    let mut styling = egui::Style::default();
    styling.spacing.item_spacing = egui::vec2(8.0, 8.0);
    styling.spacing.button_padding = egui::vec2(9.0, 5.0);
    styling.spacing.interact_size.y = 26.0;
    styling.spacing.scroll.bar_width = 6.0;
    let mut v = egui::Visuals::dark();
    v.override_text_color = Some(TEXT);
    v.panel_fill = BASE;
    v.extreme_bg_color = BASE;
    v.window_fill = SIDEBAR;
    v.faint_bg_color = CARD;
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = Color32::from_rgb(71, 61, 113);
    v.widgets.noninteractive.bg_stroke.color = LINE;
    v.widgets.inactive.bg_fill = CARD;
    v.widgets.inactive.weak_bg_fill = CARD;
    v.widgets.inactive.bg_stroke.color = LINE;
    v.widgets.hovered.bg_fill = Color32::from_rgb(54, 52, 65);
    v.widgets.hovered.weak_bg_fill = v.widgets.hovered.bg_fill;
    v.widgets.active.bg_fill = Color32::from_rgb(66, 61, 88);
    v.widgets.active.weak_bg_fill = v.widgets.active.bg_fill;
    v.widgets.open.bg_fill = CARD;
    v.widgets.open.weak_bg_fill = CARD;
    styling.visuals = v;
    let mut light_style = styling.clone();
    let mut light_visuals = egui::Visuals::light();
    light_visuals.override_text_color = Some(light(TEXT));
    light_visuals.panel_fill = light(BASE);
    light_visuals.window_fill = light(SIDEBAR);
    light_visuals.extreme_bg_color = light(BASE);
    light_visuals.faint_bg_color = light(CARD);
    light_visuals.hyperlink_color = light(ACCENT);
    light_visuals.selection.bg_fill = Color32::from_rgb(220, 208, 251);
    light_visuals.widgets.noninteractive.bg_stroke.color = light(LINE);
    light_style.visuals = light_visuals;
    ctx.set_style_of(egui::Theme::Dark, styling);
    ctx.set_style_of(egui::Theme::Light, light_style);
    ctx.set_theme(egui::ThemePreference::System);

    if let Some(windows) = std::env::var_os("WINDIR") {
        let path = std::path::PathBuf::from(windows).join("Fonts");
        let mut fonts = egui::FontDefinitions::default();
        for (name, file, family) in [
            ("Segoe UI", "segoeui.ttf", egui::FontFamily::Proportional),
            ("Consolas", "consola.ttf", egui::FontFamily::Monospace),
        ] {
            if let Ok(data) = std::fs::read(path.join(file)) {
                fonts
                    .font_data
                    .insert(name.to_owned(), egui::FontData::from_owned(data).into());
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .insert(0, name.to_owned());
            }
        }
        ctx.set_fonts(fonts);
    }
}

pub(super) fn text(ui: &mut Ui, body: &str) {
    ui.add(Label::new(body).wrap().selectable(true));
}

pub(super) fn code(ui: &mut Ui, body: &str, diff: bool) {
    let mut job = LayoutJob::default();
    for line in body.split_inclusive('\n') {
        let dark = ui.visuals().dark_mode;
        let (color, background) = match line.as_bytes().first() {
            Some(b'+') if diff && !line.starts_with("+++") => (
                GREEN,
                if dark {
                    Color32::from_rgb(35, 55, 47)
                } else {
                    Color32::from_rgb(222, 244, 232)
                },
            ),
            Some(b'-') if diff && !line.starts_with("---") => (
                RED,
                if dark {
                    Color32::from_rgb(60, 39, 48)
                } else {
                    Color32::from_rgb(253, 225, 230)
                },
            ),
            Some(b'@') if diff => (ACCENT, tint(ui, CARD)),
            _ => (TEXT, Color32::TRANSPARENT),
        };
        job.append(
            line,
            0.0,
            TextFormat {
                font_id: FontId::monospace(13.0),
                color: tint(ui, color),
                background,
                line_height: Some(18.0),
                ..Default::default()
            },
        );
    }
    ui.add(Label::new(job).extend().selectable(true));
}

pub(super) fn markdown(ui: &mut Ui, body: &str) {
    let mut job = LayoutJob::default();
    let mut code_block: Option<(String, String)> = None;
    let mut lists = Vec::new();
    let mut strong = 0usize;
    let mut emphasis = 0usize;
    let mut quotes = 0usize;
    let mut heading = false;
    let mut links = Vec::new();
    for event in Parser::new_ext(
        body,
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS,
    ) {
        if let Some((_, content)) = &mut code_block
            && let Event::Text(value) = &event
        {
            content.push_str(value);
            continue;
        }
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                flush(ui, &mut job);
                let name = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("Code").to_owned()
                    }
                    CodeBlockKind::Indented => "Code".into(),
                };
                code_block = Some((name, String::new()));
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some((language, content)) = code_block.take() {
                    card(ui, SIDEBAR, 10).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(language).small().color(tint(ui, MUTED)));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("Copy").clicked() {
                                        ui.ctx().copy_text(content.clone());
                                    }
                                },
                            );
                        });
                        egui::ScrollArea::horizontal().show(ui, |ui| code(ui, &content, false));
                    });
                }
            }
            Event::Start(Tag::Heading { .. }) => heading = true,
            Event::End(TagEnd::Heading(_)) => {
                heading = false;
                flush(ui, &mut job);
            }
            Event::Start(Tag::Strong) => strong += 1,
            Event::End(TagEnd::Strong) => strong = strong.saturating_sub(1),
            Event::Start(Tag::Emphasis) => emphasis += 1,
            Event::End(TagEnd::Emphasis) => emphasis = emphasis.saturating_sub(1),
            Event::Start(Tag::BlockQuote(_)) => quotes += 1,
            Event::End(TagEnd::BlockQuote(_)) => quotes = quotes.saturating_sub(1),
            Event::Start(Tag::Link { dest_url, .. }) => {
                if dest_url.starts_with("https://") || dest_url.starts_with("http://") {
                    links.push(dest_url.into_string());
                }
            }
            Event::Start(Tag::List(start)) => lists.push(start),
            Event::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                let marker = match lists.last_mut().and_then(Option::as_mut) {
                    Some(number) => {
                        let marker = format!("{number}. ");
                        *number += 1;
                        marker
                    }
                    None => "• ".to_owned(),
                };
                job.append(
                    &format!("{}{marker}", "  ".repeat(lists.len().saturating_sub(1))),
                    0.0,
                    format_text(14.0, tint(ui, MUTED)),
                );
            }
            Event::End(TagEnd::Paragraph | TagEnd::Item) => {
                flush(ui, &mut job);
                for url in links.drain(..) {
                    ui.hyperlink_to(RichText::new(&url).small(), &url);
                }
            }
            Event::Text(value) | Event::Html(value) | Event::InlineHtml(value) => {
                let color = if heading || strong > 0 {
                    ACCENT
                } else if quotes > 0 {
                    MUTED
                } else {
                    TEXT
                };
                job.append(
                    &value,
                    0.0,
                    TextFormat {
                        italics: emphasis > 0,
                        ..format_text(if heading { 19.0 } else { 14.0 }, tint(ui, color))
                    },
                );
            }
            Event::Code(value) => job.append(
                &value,
                0.0,
                TextFormat {
                    font_id: FontId::monospace(13.0),
                    background: tint(ui, CARD),
                    ..format_text(14.0, tint(ui, ACCENT))
                },
            ),
            Event::SoftBreak => job.append(" ", 0.0, format_text(14.0, tint(ui, TEXT))),
            Event::HardBreak => job.append("\n", 0.0, format_text(14.0, tint(ui, TEXT))),
            Event::Rule => {
                flush(ui, &mut job);
                ui.separator();
            }
            Event::TaskListMarker(checked) => {
                job.append(
                    if checked { "☑ " } else { "☐ " },
                    0.0,
                    format_text(14.0, tint(ui, ACCENT)),
                );
            }
            _ => {}
        }
    }
    flush(ui, &mut job);
}

fn format_text(size: f32, color: Color32) -> TextFormat {
    TextFormat {
        font_id: FontId::proportional(size),
        color,
        line_height: Some(size + 6.0),
        ..Default::default()
    }
}

fn flush(ui: &mut Ui, job: &mut LayoutJob) {
    if !job.text.is_empty() {
        ui.add(Label::new(std::mem::take(job)).wrap().selectable(true));
    }
}
