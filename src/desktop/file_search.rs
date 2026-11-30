use eframe::egui::{self, Button, Key, ScrollArea, TextEdit, Ui};
use serde::Deserialize;
use serde_json::Value;

use super::{Desktop, Selection, api::Reply};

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
        ui.horizontal(|ui| {
            let response = ui.add(
                TextEdit::singleline(&mut self.file_search.query)
                    .desired_width((ui.available_width() - 90.0).max(80.0))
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
            run = enabled
                && (ui.add(Button::new("Search")).clicked()
                    || (response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter))));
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
