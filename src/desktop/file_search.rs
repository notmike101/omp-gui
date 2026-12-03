use eframe::egui::{self, Button, Key, ScrollArea, TextEdit, Ui};
use serde::Deserialize;
use serde_json::Value;

use super::{Desktop, Selection, api::Reply, render};

#[derive(Default)]
pub(super) struct FileSearch {
    pub focus: bool,
    query: String,
    pending: Option<(String, Selection)>,
    result: Option<Result<Matches, String>>,
}

#[derive(Deserialize)]
struct Matches {
    matches: Vec<Match>,
    truncated: bool,
}

#[derive(Deserialize)]
struct Match {
    path: String,
    line: u32,
    text: String,
}

impl Desktop {
    pub(super) fn apply_file_search(&mut self, id: String, result: Result<Value, String>) {
        if self
            .file_search
            .pending
            .as_ref()
            .is_some_and(|(request, root)| *request == id && *root == self.local.view.selected)
        {
            self.file_search.pending = None;
            self.file_search.result = Some(Self::decode(result));
        }
    }

    pub(super) fn file_search(&mut self, ui: &mut Ui) -> Option<(String, u32)> {
        let mut run = false;
        let search_id = ui.make_persistent_id("file-search-input");
        let focused = ui.memory(|mem| mem.has_focus(search_id));
        let mut field = render::frame(ui, render::CARD, 0)
            .corner_radius(8)
            .inner_margin(egui::Margin::symmetric(8, 2));
        if focused || render::high_contrast(ui.ctx()) {
            field = field.stroke(ui.visuals().selection.stroke);
        }
        field.show(ui, |ui| {
            ui.horizontal(|ui| {
                let response = ui.add(
                    TextEdit::singleline(&mut self.file_search.query)
                        .id(search_id)
                        .frame(egui::Frame::NONE)
                        .desired_width((ui.available_width() - 38.0).max(40.0))
                        .char_limit(200)
                        .hint_text("Search workspace files"),
                );
                if std::mem::take(&mut self.file_search.focus) {
                    response.request_focus();
                }
                if response.changed() {
                    self.file_search.result = None;
                    self.file_search.pending = None;
                }
                let enabled =
                    !self.file_search.query.trim().is_empty() && self.file_search.pending.is_none();
                let icon = egui::Atom::paint(egui::Vec2::splat(15.0), |ui, args| {
                    render::glyph(
                        ui,
                        args.rect,
                        render::WorkbenchIcon::Search,
                        args.fallback_text_color,
                    )
                });
                let search = ui
                    .add_enabled(enabled, Button::new(icon).frame_when_inactive(false))
                    .on_hover_text("Search (Enter)");
                search.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, enabled, "Search")
                });
                run = search.clicked()
                    || (enabled
                        && response.lost_focus()
                        && ui.input(|input| input.key_pressed(Key::Enter)));
            })
        });
        if run {
            let request = uuid::Uuid::new_v4().to_string();
            let target = self.local.view.selected.clone();
            let query = self.file_search.query.trim().to_owned();
            if self.http(
                Reply::FileSearch(request.clone()),
                self.root_route("search"),
                Some(("q", query)),
                None,
            ) {
                self.file_search.pending = Some((request, target));
                self.file_search.result = None;
            }
        }
        let mut picked = None;
        if self.file_search.pending.is_some() {
            ui.label("Searching…");
        }
        if let Some(result) = &self.file_search.result {
            match result {
                Ok(matches) => {
                    ui.horizontal(|ui| {
                        ui.label(format!(
                            "{} matches{}",
                            matches.matches.len(),
                            if matches.truncated { " (limited)" } else { "" }
                        ));
                        if ui.small_button("Clear results").clicked() {
                            picked = Some((String::new(), 0));
                        }
                    });
                    ScrollArea::vertical()
                        .max_height(235.0)
                        .id_salt("workspace-search")
                        .show(ui, |ui| {
                            for result in &matches.matches {
                                if ui
                                    .add(
                                        Button::new(format!("{}:{}", result.path, result.line))
                                            .frame_when_inactive(false)
                                            .truncate(),
                                    )
                                    .on_hover_text(&result.text)
                                    .clicked()
                                {
                                    picked = Some((result.path.clone(), result.line));
                                }
                                ui.add(egui::Label::new(&result.text).truncate());
                            }
                        });
                }
                Err(error) => {
                    ui.label(error);
                }
            }
        }
        if let Some((path, line)) = picked {
            self.file_search.result = None;
            if !path.is_empty() {
                return Some((path, line));
            }
        }
        None
    }
}
