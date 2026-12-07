use eframe::egui::{self, Color32, FontId, Label, RichText, TextFormat, Ui, text::LayoutJob};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
mod icons;
pub(super) use icons::{WorkbenchIcon, glyph};

// About 90 average-width characters at the conversation font size.
pub(super) const PROSE_WIDTH: f32 = 660.0;

pub const BASE: Color32 = Color32::from_rgb(23, 23, 23);
pub const SIDEBAR: Color32 = Color32::from_rgb(28, 28, 28);
pub const CARD: Color32 = Color32::from_rgb(38, 38, 38);
pub const LINE: Color32 = Color32::from_rgb(136, 136, 136);
pub const TEXT: Color32 = Color32::from_rgb(234, 234, 234);
pub const MUTED: Color32 = Color32::from_rgb(169, 169, 169);
pub const ACCENT: Color32 = Color32::from_rgb(148, 187, 243);
pub const GREEN: Color32 = Color32::from_rgb(149, 219, 178);
pub const RED: Color32 = Color32::from_rgb(255, 155, 163);

pub(super) trait AccessibleDisclosure {
    fn show_accessible<R>(
        self,
        ui: &mut Ui,
        body: impl FnOnce(&mut Ui) -> R,
    ) -> egui::collapsing_header::CollapsingResponse<R>;
}

impl AccessibleDisclosure for egui::CollapsingHeader {
    fn show_accessible<R>(
        self,
        ui: &mut Ui,
        body: impl FnOnce(&mut Ui) -> R,
    ) -> egui::collapsing_header::CollapsingResponse<R> {
        use egui::accesskit::Action;
        use egui::collapsing_header::CollapsingState;

        let response = self.show(ui, body);
        let id = response.header_response.id;
        if response.header_response.enabled() {
            // egui advertises ExpandCollapse but handles only Click on the header.
            let mut requested = None;
            ui.input_mut(|input| {
                input.consume_accesskit_action_requests(id, |request| {
                    match request.action {
                        Action::Expand => requested = Some(true),
                        Action::Collapse => requested = Some(false),
                        _ => return false,
                    }
                    true
                });
            });
            if let Some(open) = requested
                && let Some(mut state) = CollapsingState::load(ui.ctx(), id)
                && state.is_open() != open
            {
                state.set_open(open);
                state.store(ui.ctx());
                ui.request_repaint();
            }
        }
        response
    }
}

fn light(color: Color32) -> Color32 {
    match color {
        BASE => Color32::from_rgb(255, 255, 255),
        SIDEBAR => Color32::from_rgb(248, 248, 248),
        CARD => Color32::from_rgb(242, 242, 242),
        LINE => Color32::from_rgb(119, 119, 119),
        TEXT => Color32::from_rgb(35, 35, 35),
        MUTED => Color32::from_rgb(96, 96, 96),
        ACCENT => Color32::from_rgb(40, 82, 151),
        GREEN => Color32::from_rgb(20, 104, 66),
        RED => Color32::from_rgb(151, 34, 55),
        _ => color,
    }
}

pub(super) fn contrast(dark: bool, color: Color32) -> Color32 {
    match (dark, color) {
        (true, BASE) => Color32::BLACK,
        (true, SIDEBAR) => Color32::from_gray(14),
        (true, CARD) => Color32::from_gray(28),
        (true, LINE | MUTED) => Color32::from_gray(224),
        (true, TEXT) => Color32::WHITE,
        (true, ACCENT) => Color32::from_rgb(255, 229, 106),
        (true, GREEN) => Color32::from_rgb(155, 255, 184),
        (true, RED) => Color32::from_rgb(255, 175, 173),
        (false, BASE) => Color32::WHITE,
        (false, SIDEBAR) => Color32::from_gray(245),
        (false, CARD) => Color32::from_gray(232),
        (false, LINE | MUTED) => Color32::from_gray(40),
        (false, TEXT) => Color32::BLACK,
        (false, ACCENT) => Color32::from_rgb(22, 56, 119),
        (false, GREEN) => Color32::from_rgb(0, 77, 43),
        (false, RED) => Color32::from_rgb(115, 11, 18),
        _ => color,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SystemContrast {
    pub background: Color32,
    pub foreground: Color32,
    pub link: Color32,
    pub highlight: Color32,
}

impl SystemContrast {
    fn color(self, token: Color32) -> Color32 {
        match token {
            BASE | SIDEBAR | CARD => self.background,
            ACCENT if contrast_ratio(self.link, self.background) >= 4.5 => self.link,
            TEXT | MUTED | LINE | GREEN | RED | ACCENT => self.foreground,
            _ => token,
        }
    }

    fn selection(self) -> Color32 {
        // egui retains the original text color inside a selection.
        [1.0, 0.66, 0.33, 0.18, 0.09]
            .into_iter()
            .map(|amount| self.background.lerp_to_gamma(self.highlight, amount))
            .find(|fill| contrast_ratio(*fill, self.foreground) >= 4.5)
            .unwrap_or(self.background)
    }
}

fn luminance(color: Color32) -> f32 {
    let color = egui::Rgba::from(color);
    0.2126 * color.r() + 0.7152 * color.g() + 0.0722 * color.b()
}

pub(super) fn contrast_ratio(one: Color32, two: Color32) -> f32 {
    let (one, two) = (luminance(one), luminance(two));
    (one.max(two) + 0.05) / (one.min(two) + 0.05)
}

fn contrast_id() -> egui::Id {
    egui::Id::unique("desktop-high-contrast")
}

pub(super) fn high_contrast(ctx: &egui::Context) -> bool {
    ctx.data_mut(|data| data.get_temp(contrast_id()))
        .unwrap_or(false)
}

pub(super) fn system_contrast(ctx: &egui::Context) -> Option<SystemContrast> {
    ctx.data_mut(|data| data.get_temp::<Option<SystemContrast>>(contrast_id().with("windows")))
        .flatten()
}

pub(super) fn tint(ui: &Ui, color: Color32) -> Color32 {
    let dark = ui.visuals().dark_mode;
    if let Some(system) = system_contrast(ui.ctx()) {
        system.color(color)
    } else if high_contrast(ui.ctx()) {
        contrast(dark, color)
    } else if dark {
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

fn has_semibold(ui: &Ui) -> bool {
    ui.ctx().data(|data| {
        data.get_temp::<bool>(egui::Id::unique("semibold-font"))
            .unwrap_or(false)
    })
}

pub(super) fn heading(ui: &Ui, title: impl Into<String>, size: f32) -> RichText {
    let text = RichText::new(title).size(size);
    if has_semibold(ui) {
        text.family(egui::FontFamily::Name("Interface Semibold".into()))
    } else {
        text.strong()
    }
}

pub(super) fn desktop_style(
    theme: egui::Theme,
    high_contrast: bool,
    reduced_motion: bool,
    system: Option<SystemContrast>,
) -> egui::Style {
    let dark = system.map_or(theme == egui::Theme::Dark, |scheme| {
        luminance(scheme.background) < luminance(scheme.foreground)
    });
    let mut style = egui::Style::default();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(9.0, 5.0);
    style.spacing.interact_size.y = 28.0;
    for (role, font) in [
        (egui::TextStyle::Body, FontId::proportional(15.0)),
        (egui::TextStyle::Button, FontId::proportional(14.0)),
        (egui::TextStyle::Small, FontId::proportional(13.0)),
        (egui::TextStyle::Monospace, FontId::monospace(14.0)),
    ] {
        style.text_styles.insert(role, font);
    }
    style.spacing.scroll.bar_width = if high_contrast { 10.0 } else { 6.0 };
    let palette = |color| {
        if let Some(system) = system {
            system.color(color)
        } else if high_contrast {
            contrast(dark, color)
        } else if dark {
            color
        } else {
            light(color)
        }
    };
    let v = &mut style.visuals;
    *v = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.override_text_color = Some(palette(TEXT));
    v.weak_text_color = Some(palette(MUTED));
    v.panel_fill = palette(BASE);
    v.extreme_bg_color = palette(BASE);
    v.window_fill = if dark || high_contrast {
        palette(CARD)
    } else {
        palette(BASE)
    };
    v.faint_bg_color = palette(CARD);
    v.hyperlink_color = palette(ACCENT);
    let divider = if high_contrast {
        palette(LINE)
    } else {
        palette(BASE).lerp_to_gamma(palette(TEXT), 0.08)
    };
    v.widgets.noninteractive.bg_stroke.color = divider;
    v.window_stroke = egui::Stroke::new(1.0, divider);
    v.menu_corner_radius = egui::CornerRadius::same(7);
    v.selection.bg_fill = if let Some(system) = system {
        system.selection()
    } else {
        match (dark, high_contrast) {
            (true, true) => Color32::from_rgb(64, 53, 0),
            (false, true) => Color32::from_rgb(204, 219, 255),
            (true, false) => Color32::from_rgb(53, 53, 53),
            (false, false) => Color32::from_rgb(231, 231, 231),
        }
    };
    v.widgets.inactive.bg_fill = palette(CARD);
    v.widgets.inactive.weak_bg_fill = palette(CARD);
    v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, palette(LINE));
    v.widgets.hovered.bg_fill = if high_contrast {
        palette(CARD)
    } else {
        palette(SIDEBAR).lerp_to_gamma(palette(TEXT), 0.08)
    };
    v.widgets.hovered.weak_bg_fill = v.widgets.hovered.bg_fill;
    v.widgets.active.bg_fill = v.selection.bg_fill;
    v.widgets.active.weak_bg_fill = v.widgets.active.bg_fill;
    v.widgets.open.bg_fill = palette(CARD);
    v.widgets.open.weak_bg_fill = palette(CARD);
    let focus = egui::Stroke::new(2.0, palette(ACCENT));
    v.selection.stroke = focus;
    v.widgets.hovered.bg_stroke = focus;
    v.widgets.active.bg_stroke = focus;
    if high_contrast {
        v.widgets.open.bg_stroke.color = palette(LINE);
        v.widgets.noninteractive.fg_stroke.color = palette(TEXT);
        v.widgets.inactive.fg_stroke.color = palette(TEXT);
        v.widgets.hovered.fg_stroke.color = palette(TEXT);
        v.widgets.active.fg_stroke.color = palette(TEXT);
        v.widgets.open.fg_stroke.color = palette(TEXT);
        v.error_fg_color = palette(RED);
        v.warn_fg_color = palette(ACCENT);
        style.spacing.scroll.foreground_color = true;
    }
    if reduced_motion {
        style.animation_time = 0.0;
        style.scroll_animation = egui::style::ScrollAnimation::none();
        style.spacing.scroll.kinetic.decay_time = 0.0;
        style.spacing.scroll.kinetic.rubber_band = false;
        style.visuals.text_cursor.blink = false;
    }
    style
}

pub(super) fn apply_accessibility(
    ctx: &egui::Context,
    settings: super::state::Accessibility,
    system: super::native::SystemAccessibility,
) {
    let high_contrast = settings.high_contrast || system.contrast.is_some();
    let reduced_motion = settings.reduced_motion || system.reduced_motion;
    ctx.data_mut(|data| {
        data.insert_temp(contrast_id(), high_contrast);
        data.insert_temp(contrast_id().with("windows"), system.contrast);
    });
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        ctx.set_style_of(
            theme,
            desktop_style(theme, high_contrast, reduced_motion, system.contrast),
        );
    }
}

pub(super) fn install(ctx: &egui::Context) {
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
        if let Ok(data) = std::fs::read(path.join("seguisb.ttf")) {
            let family = "Interface Semibold";
            fonts
                .font_data
                .insert(family.into(), egui::FontData::from_owned(data).into());
            let mut faces = vec![family.into()];
            faces.extend(
                fonts.families[&egui::FontFamily::Proportional]
                    .iter()
                    .cloned(),
            );
            fonts
                .families
                .insert(egui::FontFamily::Name(family.into()), faces);
            ctx.data_mut(|data| data.insert_temp(egui::Id::unique("semibold-font"), true));
        }
        for (name, file) in [
            ("MS Gothic", "msgothic.ttc"),
            ("Malgun Gothic", "malgun.ttf"),
            ("Microsoft YaHei", "msyh.ttc"),
        ] {
            if let Ok(data) = std::fs::read(path.join(file)) {
                fonts
                    .font_data
                    .insert(name.into(), egui::FontData::from_owned(data).into());
                for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                    fonts.families.entry(family).or_default().push(name.into());
                }
            }
        }
        if let Ok(data) = std::fs::read(path.join("consolab.ttf")) {
            let family = "Consolas Bold";
            fonts
                .font_data
                .insert(family.into(), egui::FontData::from_owned(data).into());
            let mut faces = vec![family.into()];
            faces.extend(fonts.families[&egui::FontFamily::Monospace].iter().cloned());
            fonts
                .families
                .insert(egui::FontFamily::Name(family.into()), faces);
            ctx.data_mut(|data| data.insert_temp(egui::Id::unique("monospace-bold"), true));
        }
        ctx.set_fonts(fonts);
    }
}

pub(super) fn text(ui: &mut Ui, body: &str) {
    selectable(ui, Label::new(body).wrap());
}

pub(super) fn code(ui: &mut Ui, body: &str, diff: bool) {
    let mut job = LayoutJob::default();
    for line in body.split_inclusive('\n') {
        let dark = ui.visuals().dark_mode;
        let (color, background) = match line.as_bytes().first() {
            Some(b'+') if diff && !line.starts_with("+++") => diff_colors('+', dark),
            Some(b'-') if diff && !line.starts_with("---") => diff_colors('-', dark),
            Some(b'@') if diff => (ACCENT, tint(ui, CARD)),
            _ => (TEXT, Color32::TRANSPARENT),
        };
        job.append(
            line,
            0.0,
            TextFormat {
                font_id: FontId::monospace(14.0),
                color: tint(ui, color),
                background: if high_contrast(ui.ctx()) {
                    Color32::TRANSPARENT
                } else {
                    background
                },
                line_height: Some(18.0),
                ..Default::default()
            },
        );
    }
    selectable_lines(ui, Label::new(job).extend(), diff);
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
                    let diff = matches!(language.as_str(), "diff" | "patch");
                    frame(ui, SIDEBAR, 0)
                        .inner_margin(egui::Margin::symmetric(9, 6))
                        .corner_radius(6)
                        .show(ui, |ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                                let copy = ui
                                    .add(
                                        egui::Button::new("")
                                            .frame_when_inactive(false)
                                            .min_size(egui::Vec2::splat(22.0)),
                                    )
                                    .accessible_name("Copy code")
                                    .on_hover_text(format!("Copy {language} code"));
                                glyph(
                                    ui,
                                    copy.rect.shrink(5.0),
                                    WorkbenchIcon::Copy,
                                    tint(ui, MUTED),
                                );
                                if copy.clicked() {
                                    ui.ctx().copy_text(content.clone());
                                }
                                ui.scope_builder(
                                    egui::UiBuilder::new()
                                        .layout(egui::Layout::top_down(egui::Align::Min))
                                        .accessibility_label(format!("{language} code")),
                                    |ui| {
                                        egui::ScrollArea::horizontal()
                                            .min_scrolled_width(0.0)
                                            .show(ui, |ui| {
                                                code(
                                                    ui,
                                                    content.strip_suffix('\n').unwrap_or(&content),
                                                    diff,
                                                )
                                            });
                                    },
                                );
                            });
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
                    format_text(15.0, tint(ui, MUTED)),
                );
            }
            Event::End(TagEnd::Paragraph | TagEnd::Item) => {
                flush(ui, &mut job);
                for url in links.drain(..) {
                    ui.hyperlink_to(RichText::new(&url).small(), &url);
                }
            }
            Event::Text(value) | Event::Html(value) | Event::InlineHtml(value) => {
                let size = if heading { 19.0 } else { 15.0 };
                let color = if quotes > 0 { MUTED } else { TEXT };
                job.append(
                    &value,
                    0.0,
                    TextFormat {
                        italics: emphasis > 0,
                        font_id: if (heading || strong > 0) && has_semibold(ui) {
                            FontId::new(size, egui::FontFamily::Name("Interface Semibold".into()))
                        } else {
                            FontId::proportional(size)
                        },
                        ..format_text(size, tint(ui, color))
                    },
                );
            }
            Event::Code(value) => job.append(
                &value,
                0.0,
                TextFormat {
                    font_id: FontId::monospace(14.0),
                    background: tint(ui, SIDEBAR),
                    ..format_text(15.0, tint(ui, TEXT))
                },
            ),
            Event::SoftBreak => job.append(" ", 0.0, format_text(15.0, tint(ui, TEXT))),
            Event::HardBreak => job.append("\n", 0.0, format_text(15.0, tint(ui, TEXT))),
            Event::Rule => {
                flush(ui, &mut job);
                ui.separator();
            }
            Event::TaskListMarker(checked) => {
                job.append(
                    if checked { "☑ " } else { "☐ " },
                    0.0,
                    format_text(15.0, tint(ui, ACCENT)),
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
        ui.scope(|ui| {
            ui.set_max_width(ui.available_width().min(PROSE_WIDTH));
            selectable(ui, Label::new(std::mem::take(job)).wrap());
        });
    }
}

/// The virtual transcript keeps the selected rows alive even outside the clip.
fn selectable(ui: &mut Ui, label: Label) {
    selectable_lines(ui, label, false);
}

fn selectable_lines(ui: &mut Ui, label: Label, fill_rows: bool) {
    let right = ui.max_rect().right().min(ui.clip_rect().right());
    let (pos, galley, response) = label.selectable(true).layout_in_ui(ui);
    if fill_rows {
        // LayoutJob coalesces adjacent lines with identical formatting.
        let mut sections = galley.job.sections.iter().peekable();
        let mut offset = 0;
        for (row, line) in galley
            .rows
            .iter()
            .zip(galley.job.text.split_inclusive('\n'))
        {
            while sections
                .peek()
                .is_some_and(|s| s.byte_range.end.0 <= offset)
            {
                sections.next();
            }
            offset += line.len();
            if let Some(section) = sections.peek()
                && section.format.background != Color32::TRANSPARENT
            {
                let mut rect = row.rect().translate(pos.to_vec2());
                rect.set_right(right);
                if ui.is_rect_visible(rect) {
                    ui.painter().rect_filled(rect, 0, section.format.background);
                }
            }
        }
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), galley.text())
    });
    egui::text_selection::LabelSelectionState::label_text_selection(
        ui,
        &response,
        pos,
        galley,
        ui.visuals().text_color(),
        egui::Stroke::NONE,
    );
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DiffCell<'a> {
    pub number: usize,
    pub text: &'a str,
    marker: char,
}

pub(super) enum DiffRow<'a> {
    Header(&'a str),
    Pair(Option<DiffCell<'a>>, Option<DiffCell<'a>>),
}

impl<'a> DiffRow<'a> {
    #[cfg(test)]
    pub fn pair(&self) -> Option<(Option<DiffCell<'a>>, Option<DiffCell<'a>>)> {
        match self {
            Self::Pair(left, right) => Some((*left, *right)),
            Self::Header(_) => None,
        }
    }
}

fn hunk_range(token: &str, prefix: char) -> Option<(usize, usize)> {
    let span = token.strip_prefix(prefix)?;
    if let Some((start, count)) = span.split_once(',') {
        Some((start.parse().ok()?, count.parse().ok()?))
    } else {
        Some((span.parse().ok()?, 1))
    }
}

pub(super) fn split_rows(diff: &str) -> Vec<DiffRow<'_>> {
    let mut rows = Vec::new();
    let mut removed = Vec::new();
    let mut added = Vec::new();
    let flush = |rows: &mut Vec<_>, removed: &mut Vec<_>, added: &mut Vec<_>| {
        for index in 0..removed.len().max(added.len()) {
            rows.push(DiffRow::Pair(
                removed.get(index).copied(),
                added.get(index).copied(),
            ));
        }
        removed.clear();
        added.clear();
    };
    let (mut old, mut new) = ((0usize, 0usize), (0usize, 0usize));
    for line in diff.lines() {
        if (old.1 != 0 || new.1 != 0)
            && let Some(marker @ (' ' | '-' | '+')) = line.chars().next()
        {
            let next = |counter: &mut (usize, usize)| {
                let cell = DiffCell {
                    number: counter.0,
                    text: &line[1..],
                    marker,
                };
                counter.0 += 1;
                counter.1 = counter.1.saturating_sub(1);
                cell
            };
            match marker {
                '-' => removed.push(next(&mut old)),
                '+' => added.push(next(&mut new)),
                _ => {
                    flush(&mut rows, &mut removed, &mut added);
                    rows.push(DiffRow::Pair(Some(next(&mut old)), Some(next(&mut new))));
                }
            }
        } else if line.starts_with('\\') && (old.1 != 0 || new.1 != 0) {
            // The marker describes one side of a pending change; keep the replacement paired.
            continue;
        } else {
            flush(&mut rows, &mut removed, &mut added);
            if let Some(hunk) = line.strip_prefix("@@ ") {
                let mut ranges = hunk.split_whitespace();
                old = ranges
                    .next()
                    .and_then(|part| hunk_range(part, '-'))
                    .unwrap_or_default();
                new = ranges
                    .next()
                    .and_then(|part| hunk_range(part, '+'))
                    .unwrap_or_default();
            } else {
                old = (0, 0);
                new = (0, 0);
            }
            rows.push(DiffRow::Header(line));
        }
    }
    flush(&mut rows, &mut removed, &mut added);
    rows
}

pub(super) fn split_diff(ui: &mut Ui, rows: &[DiffRow<'_>]) {
    ui.columns(2, |columns| {
        for (index, ui) in columns.iter_mut().enumerate() {
            let left_side = index == 0;
            ui.strong(if left_side { "Before" } else { "After" });
            egui::ScrollArea::horizontal()
                .id_salt(index)
                .min_scrolled_width(0.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let mut job = LayoutJob::default();
                    let dark = ui.visuals().dark_mode;
                    for row in rows {
                        let (text, color, background) = match row {
                            DiffRow::Header(text) => {
                                (format!("{text}\n"), MUTED, Color32::TRANSPARENT)
                            }
                            DiffRow::Pair(left, right) => {
                                match if left_side { left } else { right } {
                                    Some(cell) => {
                                        let (color, background) = diff_colors(cell.marker, dark);
                                        (
                                            format!(
                                                "{:>4} {}{}\n",
                                                cell.number, cell.marker, cell.text
                                            ),
                                            color,
                                            background,
                                        )
                                    }
                                    None => ("\n".into(), TEXT, Color32::TRANSPARENT),
                                }
                            }
                        };
                        job.append(
                            &text,
                            0.0,
                            TextFormat {
                                font_id: FontId::monospace(14.0),
                                color: tint(ui, color),
                                background: if high_contrast(ui.ctx()) {
                                    Color32::TRANSPARENT
                                } else {
                                    background
                                },
                                line_height: Some(18.0),
                                ..Default::default()
                            },
                        );
                    }
                    selectable_lines(ui, Label::new(job).extend(), true);
                });
        }
    });
}

fn diff_colors(marker: char, dark: bool) -> (Color32, Color32) {
    match marker {
        '+' => (
            GREEN,
            if dark {
                Color32::from_rgb(35, 55, 47)
            } else {
                Color32::from_rgb(222, 244, 232)
            },
        ),
        '-' => (
            RED,
            if dark {
                Color32::from_rgb(60, 39, 48)
            } else {
                Color32::from_rgb(253, 225, 230)
            },
        ),
        _ => (TEXT, Color32::TRANSPARENT),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_row_backgrounds_follow_the_text_after_identical_context_lines() {
        let body = "first\nsecond\nthird\n- before\n+ after";
        let ctx = egui::Context::default();
        let mut frame = ctx.run_ui(Default::default(), |ui| code(ui, body, true));
        frame.textures_delta.clear();
        let text = frame
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == body => Some(text),
                _ => None,
            })
            .unwrap();
        for (index, marker) in [(3, '-'), (4, '+')] {
            let y = text.pos.y + text.galley.rows[index].rect().center().y;
            let fill = diff_colors(marker, ctx.theme() == egui::Theme::Dark).1;
            assert!(frame.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Rect(rect) if rect.fill == fill && rect.rect.contains(egui::pos2(text.pos.x + 150.0, y)))));
        }
    }

    #[test]
    fn wide_transcripts_wrap_prose_but_leave_code_its_full_width() {
        let prose = "Readable paragraphs wrap at a comfortable width. ".repeat(9);
        let source = "sample_identifier ".repeat(10);
        let body = format!("{prose}\n\n```rust\n{source}\n```");
        let ctx = egui::Context::default();
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.set_max_width(1280.0);
            markdown(ui, &body);
        });
        frame.textures_delta.clear();
        let width = |prefix: &str| {
            frame
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::epaint::Shape::Text(text) if text.galley.text().starts_with(prefix) => {
                        Some(text.galley.size().x)
                    }
                    _ => None,
                })
                .expect("text should be visible")
        };
        assert!(width("Readable paragraphs") <= PROSE_WIDTH + 1.0);
        assert!(width("sample_identifier") > PROSE_WIDTH);
    }

    #[test]
    fn standard_themes_keep_text_controls_and_diff_markers_readable() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let dark = theme == egui::Theme::Dark;
            let palette = |color| if dark { color } else { light(color) };
            let visuals = desktop_style(theme, false, false, None).visuals;
            for surface in [
                palette(BASE),
                palette(SIDEBAR),
                palette(CARD),
                visuals.selection.bg_fill,
            ] {
                for ink in [TEXT, MUTED, ACCENT] {
                    assert!(
                        contrast_ratio(palette(ink), surface) >= 4.5,
                        "{theme:?} {ink:?} on {surface:?}"
                    );
                }
                for stroke in [visuals.selection.stroke, visuals.widgets.inactive.bg_stroke] {
                    assert!(stroke.width >= 1.0 && contrast_ratio(stroke.color, surface) >= 3.0);
                }
            }
            for marker in ['+', '-'] {
                let (ink, fill) = diff_colors(marker, dark);
                assert!(contrast_ratio(palette(ink), fill) >= 4.5);
            }
        }
    }
}
