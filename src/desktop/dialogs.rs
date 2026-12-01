use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use eframe::egui::{self, ComboBox, ScrollArea, TextEdit};
use regress::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::{Map, Value, json};

pub(super) struct DialogForm {
    id: String,
    request: Result<Request, &'static str>,
    error: Option<String>,
}

impl Default for DialogForm {
    fn default() -> Self {
        Self {
            id: String::new(),
            request: Err("Missing extension request."),
            error: None,
        }
    }
}

enum Request {
    Form(Form),
    Ask(Vec<Question>),
}

impl DialogForm {
    /// Keep edits while the same request is at the front of the dialog queue.
    pub(super) fn prepare(&mut self, request: &Value) {
        let id = request["id"].as_str().unwrap_or_default();
        if self.id == id {
            return;
        }
        self.id = id.to_owned();
        self.error = None;
        self.request = match request["method"].as_str() {
            Some("form") => request["html"]
                .as_str()
                .ok_or("Missing extension form.")
                .and_then(Form::parse)
                .map(Request::Form),
            Some("ask") => parse_questions(&request["questions"]).map(Request::Ask),
            _ => Err("Unsupported extension request."),
        };
    }

    /// Draw inside the existing extension dialog window, with its own submit/cancel buttons.
    pub(super) fn render(&mut self, ui: &mut egui::Ui) -> Option<Value> {
        if self.id.is_empty() {
            return None;
        }
        let supported = self.request.is_ok();
        ScrollArea::vertical()
            .max_height(360.0)
            .show(ui, |ui| match &mut self.request {
                Ok(Request::Form(form)) => form.render(ui),
                Ok(Request::Ask(questions)) => {
                    for (index, question) in questions.iter_mut().enumerate() {
                        ui.scope_builder(egui::UiBuilder::new().id_salt(index), |ui| {
                            if let Some(header) = &question.header {
                                ui.strong(header);
                            }
                            ui.label(&question.question);
                            question.choices.render(ui, "");
                        });
                        ui.separator();
                    }
                }
                Err(reason) => {
                    ui.label(*reason);
                }
            });
        if let Some(error) = &self.error {
            ui.label(error);
        }
        ui.horizontal(|ui| {
            if supported && ui.button("Submit").clicked() {
                match self.submission() {
                    Ok(response) => return Some(response),
                    Err(error) => self.error = Some(error),
                }
            }
            ui.button("Cancel").clicked().then(|| self.cancellation())
        })
        .inner
    }

    fn cancellation(&self) -> Value {
        json!({"id": self.id, "cancelled": true})
    }

    fn submission(&self) -> Result<Value, String> {
        match &self.request {
            Ok(Request::Form(form)) => Ok(json!({"id": self.id, "data": form.data()?})),
            Ok(Request::Ask(questions)) => Ok(json!({
                "id": self.id, "answers": questions.iter().map(Question::answer).collect::<Vec<_>>()
            })),
            Err(reason) => Err((*reason).into()),
        }
    }
}

struct Form {
    fields: Vec<Field>,
    captions: Vec<(usize, String)>,
    hidden: Map<String, Value>,
}

struct Field {
    name: String,
    label: String,
    required: bool,
    control: Control,
}

enum Control {
    Text(Text),
    Choices(Choices),
}

struct Text {
    kind: String,
    value: String,
    placeholder: String,
    readonly: bool,
    min: Option<f64>,
    max: Option<f64>,
    min_len: Option<usize>,
    max_len: Option<usize>,
    pattern: Option<(String, Box<Regex>)>,
}

#[derive(Default)]
struct Choices {
    options: Vec<Choice>,
    select: bool,
    multi: bool,
    other: Option<(bool, String)>,
}

struct Choice {
    label: String,
    value: String,
    disabled: bool,
    selected: bool,
    detail: String,
}

impl Form {
    fn parse(html: &str) -> Result<Self, &'static str> {
        let fragment = Html::parse_fragment(html);
        let forms = Selector::parse("form").expect("static selector");
        let mut forms = fragment.select(&forms);
        let root = forms.next().ok_or("Missing HTML form.")?;
        if forms.next().is_some() {
            return Err("Multiple HTML forms are unsupported.");
        }

        let mut labels = BTreeMap::new();
        for label in root
            .descendent_elements()
            .filter(|element| element.value().name() == "label")
        {
            if let Some(target) = label.attr("for").filter(|_| !inert(label)) {
                labels.entry(target).or_insert_with(|| plain_text(label));
            }
        }

        let mut form = Self {
            fields: Vec::new(),
            captions: Vec::new(),
            hidden: Map::new(),
        };
        let mut by_name: BTreeMap<String, usize> = BTreeMap::new();
        for element in root
            .descendent_elements()
            .filter(|element| !inert(*element))
        {
            let tag = element.value().name();
            match tag {
                "legend" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let text = plain_text(element);
                    if !text.is_empty() {
                        form.captions.push((form.fields.len(), text));
                    }
                    continue;
                }
                "input" | "textarea" | "select" => {}
                "object" | "keygen" | "isindex" => {
                    return Err("Unsupported extension form control.");
                }
                _ => continue,
            }
            if element.attr("form").is_some() {
                return Err("External form associations are unsupported.");
            }
            let kind = element.attr("type").unwrap_or("text").to_ascii_lowercase();
            if tag == "input" && matches!(kind.as_str(), "button" | "submit" | "reset") {
                continue;
            }
            let name = element
                .attr("name")
                .filter(|name| !name.is_empty())
                .ok_or("Extension form controls must have a name.")?;
            let value = element.attr("value").unwrap_or_default();
            let required = element.attr("required").is_some();
            let disabled = element.attr("disabled").is_some()
                || element
                    .ancestors()
                    .filter_map(ElementRef::wrap)
                    .any(|ancestor| {
                        ancestor.value().name() == "fieldset" && ancestor.attr("disabled").is_some()
                    });
            if tag == "input" && kind == "hidden" {
                if disabled {
                    return Err("Disabled hidden extension fields are unsupported.");
                }
                form.hidden.insert(name.into(), json!(value));
                continue;
            }
            let label = element
                .ancestors()
                .filter_map(ElementRef::wrap)
                .find(|parent| {
                    parent.value().name() == "label"
                        && parent
                            .attr("for")
                            .is_none_or(|target| element.attr("id") == Some(target))
                })
                .map(plain_text)
                .filter(|label| !label.is_empty())
                .or_else(|| {
                    element
                        .attr("id")
                        .and_then(|id| labels.get(id))
                        .cloned()
                        .filter(|label| !label.is_empty())
                })
                .or_else(|| {
                    element
                        .attr("aria-label")
                        .or_else(|| element.attr("title"))
                        .map(str::trim)
                        .filter(|label| !label.is_empty())
                        .map(str::to_owned)
                });
            let mut field = Field {
                name: name.into(),
                label: label
                    .clone()
                    .unwrap_or_else(|| name.replace(['_', '-'], " ")),
                required,
                control: if tag == "select" {
                    let options = element
                        .descendent_elements()
                        .filter(|option| option.value().name() == "option" && !inert(*option))
                        .map(|option| {
                            let label = plain_text(option);
                            Choice {
                                value: option.attr("value").unwrap_or(&label).into(),
                                label,
                                disabled: disabled
                                    || option.attr("disabled").is_some()
                                    || option.ancestors().filter_map(ElementRef::wrap).any(
                                        |parent| {
                                            parent.value().name() == "optgroup"
                                                && parent.attr("disabled").is_some()
                                        },
                                    ),
                                selected: option.attr("selected").is_some(),
                                detail: String::new(),
                            }
                        })
                        .collect();
                    Control::Choices(Choices {
                        options,
                        select: true,
                        multi: element.attr("multiple").is_some(),
                        other: None,
                    })
                } else if tag == "input" && matches!(kind.as_str(), "radio" | "checkbox") {
                    let option = Choice {
                        value: element.attr("value").unwrap_or("on").into(),
                        label: label
                            .unwrap_or_else(|| element.attr("value").unwrap_or(name).into()),
                        disabled,
                        selected: element.attr("checked").is_some(),
                        detail: String::new(),
                    };
                    let multi = kind == "checkbox";
                    if let Some(&index) = by_name.get(name) {
                        let field = &mut form.fields[index];
                        if let Control::Choices(choices) = &mut field.control
                            && !choices.select
                            && choices.multi == multi
                        {
                            choices.options.push(option);
                            field.required |= required;
                            continue;
                        }
                        return Err("Conflicting extension form fields share a name.");
                    }
                    Control::Choices(Choices {
                        options: vec![option],
                        select: false,
                        multi,
                        other: None,
                    })
                } else {
                    let text_kind = if tag == "textarea" { "textarea" } else { &kind };
                    Control::Text(Text::parse(element, text_kind, disabled)?)
                },
            };
            if by_name.insert(name.into(), form.fields.len()).is_some() {
                return Err("Conflicting extension form fields share a name.");
            }
            if matches!(&field.control, Control::Choices(choices) if !choices.select) {
                field.label = name.replace(['_', '-'], " ");
            }
            form.fields.push(field);
        }
        if form.fields.is_empty() && form.hidden.is_empty() {
            return Err("No supported extension form fields.");
        }
        for field in &mut form.fields {
            if let Control::Choices(choices) = &mut field.control {
                choices.initialize()?;
            }
        }
        Ok(form)
    }

    fn render(&mut self, ui: &mut egui::Ui) {
        let mut captions = self.captions.iter().peekable();
        for (index, field) in self.fields.iter_mut().enumerate() {
            while let Some((_, caption)) = captions.next_if(|(at, _)| *at == index) {
                ui.label(caption);
            }
            ui.scope_builder(
                egui::UiBuilder::new().id_salt(index),
                |ui| match &mut field.control {
                    Control::Text(text) => text.render(ui, &field.label, field.required),
                    Control::Choices(choices) if field.required => {
                        ui.label(format!("{} (required)", field.label));
                        choices.render(ui, if choices.select { &field.label } else { "" });
                    }
                    Control::Choices(choices) => choices.render(ui, &field.label),
                },
            );
        }
        for (_, caption) in captions {
            ui.label(caption);
        }
    }

    fn data(&self) -> Result<Map<String, Value>, String> {
        let mut data = self.hidden.clone();
        let pattern_deadline = Instant::now() + Duration::from_millis(20);
        for field in &self.fields {
            let value = match &field.control {
                Control::Text(text) => Some(text.value(field.required, pattern_deadline)),
                Control::Choices(choices) => {
                    // OMP restores its hidden value when the same-name visible choice is unanswered.
                    if choices.multi
                        && let Some(other) = choices.custom()
                        && data.get(&field.name).and_then(Value::as_str) == Some(other)
                    {
                        return Err(format!("{} — Enter a different Other answer.", field.label));
                    }
                    data.remove(&field.name);
                    choices.value(field.required)
                }
            };
            if let Some(value) = value {
                data.insert(
                    field.name.clone(),
                    value.map_err(|reason| format!("{} — {reason}", field.label))?,
                );
            }
        }
        Ok(data)
    }
}

fn ignored_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script" | "style" | "template" | "noscript" | "svg" | "math" | "iframe"
    )
}

fn inert(element: ElementRef<'_>) -> bool {
    ignored_tag(element.value().name())
        || element
            .ancestors()
            .filter_map(ElementRef::wrap)
            .any(|ancestor| ignored_tag(ancestor.value().name()))
}

fn plain_text(element: ElementRef<'_>) -> String {
    let text: String = element
        .descendants()
        .filter_map(|node| {
            let text = node.value().as_text()?;
            let ignored = node
                .ancestors()
                .filter_map(ElementRef::wrap)
                .take_while(|ancestor| ancestor.id() != element.id())
                .any(|ancestor| {
                    ignored_tag(ancestor.value().name())
                        || matches!(ancestor.value().name(), "select" | "textarea")
                });
            (!ignored).then_some(&**text)
        })
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Text {
    fn parse(element: ElementRef<'_>, kind: &str, disabled: bool) -> Result<Self, &'static str> {
        if !matches!(
            kind,
            "text"
                | "search"
                | "tel"
                | "password"
                | "email"
                | "url"
                | "number"
                | "range"
                | "textarea"
        ) {
            return Err("Unsupported extension input type.");
        }
        // shortcut: decline disabled text fields until their OMP semantics can be matched.
        if disabled || kind == "email" && element.attr("multiple").is_some() {
            return Err("Unsupported extension text field constraint.");
        }
        let source = element
            .attr("pattern")
            .filter(|source| kind != "textarea" && !source.is_empty());
        if source.is_some_and(|source| source.len() > 512) {
            return Err("Extension field pattern exceeds the desktop size limit.");
        }
        // Match OMP's UnicodeSets syntax and its handling of malformed patterns.
        let pattern = source.and_then(|source| {
            Regex::with_flags(&format!("^(?:{source})$"), "v")
                .ok()
                .map(|regex| (source.to_owned(), Box::new(regex)))
        });
        let number = |name| {
            element
                .attr(name)
                .and_then(|value| value.trim().parse::<f64>().ok())
                .filter(|value| value.is_finite())
        };
        let length = |name| {
            element
                .attr(name)
                .and_then(|value| value.trim().parse::<usize>().ok())
        };
        Ok(Self {
            kind: kind.into(),
            value: if kind == "textarea" {
                element.text().collect()
            } else {
                element.attr("value").unwrap_or_default().into()
            },
            placeholder: element.attr("placeholder").unwrap_or_default().into(),
            readonly: element.attr("readonly").is_some(),
            min: number("min"),
            max: number("max"),
            min_len: length("minlength"),
            max_len: length("maxlength"),
            pattern,
        })
    }

    fn render(&mut self, ui: &mut egui::Ui, label: &str, required: bool) {
        let label = ui.label(if required {
            format!("{label} (required)")
        } else {
            label.into()
        });
        let edit = if self.kind == "textarea" {
            TextEdit::multiline(&mut self.value).desired_rows(4)
        } else {
            TextEdit::singleline(&mut self.value).password(self.kind == "password")
        };
        ui.add(
            edit.interactive(!self.readonly)
                .hint_text(&self.placeholder),
        )
        .labelled_by(label.id);
        if let Some((source, _)) = &self.pattern {
            ui.small(format!("Pattern {source}"));
        }
    }

    fn value(&self, required: bool, pattern_deadline: Instant) -> Result<Value, &'static str> {
        let trimmed = self.value.trim();
        if trimmed.is_empty() {
            return if required {
                Err("Enter a value.")
            } else {
                Ok(json!(self.value))
            };
        }
        let value = if matches!(self.kind.as_str(), "number" | "range") {
            let number = trimmed
                .parse::<f64>()
                .ok()
                .filter(|number| number.is_finite())
                .ok_or("Enter a number.")?;
            if self.min.is_some_and(|min| number < min) || self.max.is_some_and(|max| number > max)
            {
                return Err("Enter a number within the field's allowed range.");
            }
            json!(number)
        } else {
            if self.kind == "email"
                && !self.value.split_once('@').is_some_and(|(left, right)| {
                    !left.is_empty()
                        && !right.is_empty()
                        && !right.contains('@')
                        && !self.value.contains(char::is_whitespace)
                })
            {
                return Err("Enter an email address.");
            }
            if self.kind == "url" && url::Url::parse(&self.value).is_err() {
                return Err("Enter a full URL.");
            }
            json!(self.value)
        };
        let number_text = value.as_f64().map(|number| number.to_string());
        let text = number_text.as_deref().unwrap_or(&self.value);
        let length = text.encode_utf16().count();
        if self.min_len.is_some_and(|min| length < min)
            || self.max_len.is_some_and(|max| length > max)
        {
            return Err("Check the field's allowed text length.");
        }
        if let Some((_, pattern)) = &self.pattern {
            const TOO_COMPLEX: &str =
                "This pattern is too complex to validate in the desktop form.";
            let expired = || Instant::now() >= pattern_deadline;
            if expired() {
                return Err(TOO_COMPLEX);
            }
            if pattern
                .find_from_interruptible(text, 0, expired)
                .map_err(|_| TOO_COMPLEX)?
                .is_none()
            {
                return Err("Enter a value matching the displayed pattern.");
            }
        }
        Ok(value)
    }
}

impl Choices {
    fn initialize(&mut self) -> Result<(), &'static str> {
        if self.options.is_empty() {
            return Err("Extension choice field has no options.");
        }
        let mut selected = false;
        let mut values = BTreeSet::new();
        for option in &mut self.options {
            if !values.insert(&option.value) {
                return Err("Extension choice field has duplicate option values.");
            }
            option.selected &= !option.disabled && (self.multi || !selected);
            selected |= option.selected;
        }
        if self.select
            && !self.multi
            && !selected
            && let Some(first) = self.options.iter_mut().find(|option| !option.disabled)
        {
            first.selected = true;
        }
        if !self.select
            && self.options.len() > 1
            && !self.options.iter().any(|option| {
                option
                    .label
                    .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
                    .next()
                    .is_some_and(|word| word.eq_ignore_ascii_case("other"))
            })
        {
            self.other = Some((false, String::new()));
        }
        Ok(())
    }

    fn render(&mut self, ui: &mut egui::Ui, label: &str) {
        if self.select && !self.multi {
            let caption = ui.label(label);
            let selected = self
                .options
                .iter()
                .find(|option| option.selected)
                .map_or("No selection", |option| option.label.as_str());
            let mut choice = None;
            ComboBox::from_id_salt("options")
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    for (index, option) in self.options.iter().enumerate() {
                        if ui
                            .add_enabled(
                                !option.disabled,
                                egui::Button::selectable(option.selected, &option.label),
                            )
                            .clicked()
                        {
                            choice = Some(index);
                        }
                    }
                })
                .response
                .labelled_by(caption.id);
            if let Some(index) = choice {
                self.select_only(Some(index));
            }
            return;
        }
        if self.select || self.options.len() > 1 && !label.is_empty() {
            ui.label(label);
        }
        let mut choice = None;
        for (index, option) in self.options.iter_mut().enumerate() {
            let mut response = ui
                .add_enabled_ui(!option.disabled, |ui| {
                    if self.multi {
                        ui.checkbox(&mut option.selected, &option.label)
                    } else {
                        ui.radio(option.selected, &option.label)
                    }
                })
                .inner;
            if !option.detail.is_empty() {
                response = response.on_hover_text(&option.detail);
            }
            if !self.multi && response.clicked() {
                choice = Some((!option.selected).then_some(index));
            }
        }
        if let Some(index) = choice {
            self.select_only(index);
        }
        if let Some((active, value)) = &mut self.other {
            let response = if self.multi {
                ui.checkbox(active, "Other")
            } else {
                let response = ui.radio(*active, "Other");
                if response.clicked() {
                    *active = !*active;
                    for option in &mut self.options {
                        option.selected = false;
                    }
                }
                response
            };
            if *active {
                ui.text_edit_singleline(value).labelled_by(response.id);
            }
        }
    }

    fn select_only(&mut self, selected: Option<usize>) {
        for (index, option) in self.options.iter_mut().enumerate() {
            option.selected = Some(index) == selected;
        }
        if let Some((active, _)) = &mut self.other {
            *active = false;
        }
    }

    fn selected(&self) -> impl Iterator<Item = &str> {
        self.options
            .iter()
            .filter(|option| option.selected && !option.disabled)
            .map(|option| option.value.as_str())
    }

    fn custom(&self) -> Option<&str> {
        self.other
            .as_ref()
            .filter(|(active, _)| *active)
            .map(|(_, text)| text.trim())
            .filter(|text| !text.is_empty())
    }

    fn value(&self, required: bool) -> Option<Result<Value, &'static str>> {
        let mut selected: Vec<_> = self.selected().collect();
        if let Some(other) = self.custom() {
            if self.options.iter().any(|option| option.value == other) {
                return Some(Err(
                    "Choose the matching option or enter a different Other answer.",
                ));
            }
            selected.push(other);
        }
        if selected.is_empty() && required {
            return Some(Err(
                "Select an option or enter an Other answer when available.",
            ));
        }
        if self.multi && self.options.len() > 1 {
            Some(Ok(json!(selected)))
        } else {
            selected.first().map(|value| Ok(json!(value)))
        }
    }
}

#[derive(Deserialize)]
struct AskQuestion {
    id: String,
    question: String,
    header: Option<String>,
    options: Vec<AskOption>,
    #[serde(default)]
    multi: bool,
    recommended: Option<usize>,
}

#[derive(Deserialize)]
struct AskOption {
    label: String,
    description: Option<String>,
    preview: Option<String>,
}

struct Question {
    id: String,
    question: String,
    header: Option<String>,
    choices: Choices,
}

fn parse_questions(value: &Value) -> Result<Vec<Question>, &'static str> {
    let questions: Vec<AskQuestion> = serde_json::from_value(value.clone())
        .map_err(|_| "Invalid structured extension questions.")?;
    let mut ids = BTreeSet::new();
    questions
        .into_iter()
        .map(|question| {
            if question.id.is_empty() || !ids.insert(question.id.clone()) {
                return Err("Invalid structured extension question ID.");
            }
            let mut labels = BTreeSet::new();
            let options = question
                .options
                .into_iter()
                .enumerate()
                .map(|(index, option)| {
                    if !labels.insert(option.label.clone()) {
                        return Err("Structured extension question has duplicate options.");
                    }
                    let mut detail = Vec::new();
                    if question.recommended == Some(index) {
                        detail.push("Recommended".to_owned());
                    }
                    detail.extend(option.description);
                    detail.extend(option.preview);
                    Ok(Choice {
                        value: option.label.clone(),
                        label: option.label,
                        selected: false,
                        disabled: false,
                        detail: detail.join("\n"),
                    })
                })
                .collect::<Result<_, _>>()?;
            Ok(Question {
                id: question.id,
                question: question.question,
                header: question.header,
                choices: Choices {
                    options,
                    select: false,
                    multi: question.multi,
                    other: Some((false, String::new())),
                },
            })
        })
        .collect()
}

impl Question {
    fn answer(&self) -> Value {
        let mut answer =
            json!({"id": self.id, "selectedOptions": self.choices.selected().collect::<Vec<_>>()});
        if let Some(custom) = self.choices.custom() {
            answer["customInput"] = json!(custom);
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepares_the_native_omp_probe_form_and_preserves_edits() {
        // Same synthetic form as tests/fixtures/omp/probe.py and the captured RPC event.
        let request = json!({
            "type": "extension_ui_request", "method": "form", "id": "fixture-ui-id",
            "html": r#"<form><label>Fixture answer<input name="answer"></label></form>"#
        });
        let mut dialog = DialogForm::default();
        dialog.prepare(&request);
        let Ok(Request::Form(form)) = &mut dialog.request else {
            panic!("expected form")
        };
        assert_eq!(form.fields[0].label, "Fixture answer");
        let Control::Text(text) = &mut form.fields[0].control else {
            panic!("expected text")
        };
        text.value = "synthetic".into();
        dialog.prepare(&request);
        assert_eq!(
            dialog.submission().unwrap(),
            json!({
                "id": "fixture-ui-id", "data": {"answer": "synthetic"}
            })
        );
        let mut next = request;
        next["id"] = json!("next");
        dialog.prepare(&next);
        assert_eq!(
            dialog.submission().unwrap(),
            json!({"id": "next", "data": {"answer": ""}})
        );
    }

    #[test]
    fn form_defaults_and_edits_use_omp_value_shapes() {
        let mut dialog = DialogForm::default();
        dialog.prepare(&json!({
            "id": "fixture-controls", "method": "form",
            "html": r#"<form>
                <p>Sample settings <script>ignore this</script><img src="https://example.invalid/pixel"></p>
                <label for="notes">Notes &amp; details</label>
                <textarea name="notes" id="notes">
two lines
of text</textarea>
                <input type="hidden" name="toggle" value="off">
                <label><input type="checkbox" name="toggle"> Enable</label>
                <input type="hidden" name="fixture" value="test">
                <label><input type="radio" name="mode" value="fast" checked> Fast</label>
                <label><input type="radio" name="mode" value="slow"> Slow</label>
                <label><input type="checkbox" name="flags" value="a" checked> A</label>
                <label><input type="checkbox" name="flags" value="b" disabled checked> B</label>
                <select name="region"><option disabled>Unavailable</option><option> North &amp; West </option></select>
                <select name="levels" multiple><option value="1" selected>One</option><option value="2" selected>Two</option></select>
                <select name="single" multiple><option value="one" selected>One</option></select>
                <input type="number" name="count" required min="2" max="5" value="3">
                <template><input type="file" name="ignored"></template>
            </form>"#
        }));
        let Ok(Request::Form(form)) = &mut dialog.request else {
            panic!("expected supported form");
        };
        assert_eq!(form.captions, [(0, "Sample settings".into())]);
        assert_eq!(form.fields[0].label, "Notes & details");
        assert_eq!(
            form.data().unwrap(),
            json!({
                "notes": "two lines\nof text", "fixture": "test",
                "mode": "fast", "flags": ["a"], "region": "North & West",
                "levels": ["1", "2"], "single": "one", "count": 3.0
            })
            .as_object()
            .unwrap()
            .clone()
        );
        let Control::Choices(flags) = &mut form.fields[3].control else {
            panic!("expected checkbox group");
        };
        flags.other = Some((true, "  custom  ".into()));
        assert_eq!(form.data().unwrap()["flags"], json!(["a", "custom"]));
        let Control::Text(count) = &mut form.fields[7].control else {
            panic!("expected number");
        };
        count.value = "9".into();
        assert!(form.data().unwrap_err().contains("allowed range"));

        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            assert!(dialog.render(ui).is_none());
        });
        output.textures_delta.clear();
    }

    #[test]
    fn unsupported_controls_only_allow_cancellation() {
        let mut dialog = DialogForm::default();
        dialog.prepare(&json!({
            "id": "file", "method": "form",
            "html": r#"<form><input type="file" name="upload"></form>"#
        }));
        assert!(dialog.submission().is_err());
        assert_eq!(
            dialog.cancellation(),
            json!({"id": "file", "cancelled": true})
        );
    }

    #[test]
    fn pattern_fields_follow_omp_unicode_set_and_full_value_rules() {
        let mut dialog = DialogForm::default();
        dialog.prepare(&json!({
            "id": "pattern", "method": "form",
            "html": r#"<form><label>Code<input name="code" value="1AZ" pattern="[\p{ASCII}&amp;&amp;\p{Letter}]{2}" required></label>
              <input name="ignored" value="unchanged" pattern="[">
              <input name="optional" pattern="[A-Z]+"></form>"#
        }));
        let Ok(Request::Form(form)) = &mut dialog.request else {
            panic!("expected a native form with ECMAScript patterns");
        };
        assert!(form.data().unwrap_err().starts_with("Code"));
        let Control::Text(code) = &mut form.fields[0].control else {
            panic!("expected a text field");
        };
        code.value = "AZ".into();
        assert_eq!(
            dialog.submission().unwrap(),
            json!({
                "id": "pattern", "data": {"code": "AZ", "ignored": "unchanged", "optional": ""}
            })
        );
    }

    #[test]
    fn an_expensive_pattern_keeps_the_dialog_pending() {
        let mut form =
            Form::parse(r#"<form><input name="answer" pattern="(a+)+"></form>"#).unwrap();
        let Control::Text(text) = &mut form.fields[0].control else {
            panic!("expected a text field");
        };
        text.value = format!("{}c", "a".repeat(64));
        assert!(form.data().unwrap_err().contains("too complex"));
    }

    #[test]
    #[ignore = "run through tests/fixtures/omp/probe.py with the pinned OMP executable"]
    fn probe_pinned_omp_native_pattern() {
        use omp_gui::engine::{Engine, EngineEvent};
        use std::{path::PathBuf, sync::mpsc::channel};

        let executable = PathBuf::from(std::env::var_os("OMP_PROBE_EXE").unwrap());
        let cwd = PathBuf::from(std::env::var_os("OMP_PROBE_ROOT").unwrap()).join("primary");
        let (sender, incoming) = channel();
        let mut engine = Engine::spawn(&executable, &cwd, None, &[], move |event| {
            let _ = sender.send(event);
        })
        .unwrap();
        engine
            .send(&json!({"id": "native-probe", "type": "prompt",
            "message": "Show the native pattern fixture using the ask tool."}))
            .unwrap();
        let mut replied = false;
        let mut tool_succeeded = false;
        loop {
            let EngineEvent::Frame(frame) = incoming.recv_timeout(Duration::from_secs(15)).unwrap()
            else {
                panic!("OMP stopped sending frames before settlement");
            };
            if frame["type"] == "extension_ui_request" && frame["method"] == "form" {
                let mut dialog = DialogForm::default();
                dialog.prepare(&frame);
                let Ok(Request::Form(form)) = &mut dialog.request else {
                    panic!("expected an upstream OMP form: {}", frame["html"]);
                };
                for (input, matches) in [("1AZ", false), ("AZ", true)] {
                    let Control::Text(text) = &mut form.fields[0].control else {
                        panic!("expected a text field");
                    };
                    text.value = input.into();
                    if !matches {
                        let problem = form.data().unwrap_err();
                        assert!(problem.contains("displayed pattern"), "{problem}");
                    }
                }
                let mut reply = dialog.submission().unwrap();
                reply["type"] = json!("extension_ui_response");
                engine.send(&reply).unwrap();
                replied = true;
            } else if frame["type"] == "tool_execution_end" && frame["toolName"] == "ask" {
                tool_succeeded = frame["isError"] == false;
            } else if frame["type"] == "prompt_result" && frame["id"] == "native-probe" {
                assert_eq!(frame["status"], "completed");
                assert!(replied && tool_succeeded);
                break;
            }
        }
        drop(engine);
        while !matches!(
            incoming.recv_timeout(Duration::from_secs(15)).unwrap(),
            EngineEvent::Exited
        ) {}
    }

    #[test]
    fn structured_ask_preserves_order_and_exact_option_labels() {
        let mut dialog = DialogForm::default();
        dialog.prepare(&json!({
            "id": "fixture-ask", "method": "ask",
            "questions": [
                {"id": "db", "question": "Which database?", "options": [{"label": "Postgres"}]},
                {"id": "features", "question": "Which features?", "multi": true,
                 "options": [{"label": "Auth"}, {"label": "Search"}]}
            ]
        }));
        let Ok(Request::Ask(questions)) = &mut dialog.request else {
            panic!("expected structured questions");
        };
        questions[0].choices.other = Some((true, " DuckDB ".into()));
        questions[1].choices.options[1].selected = true;
        assert_eq!(
            dialog.submission().unwrap(),
            json!({"id": "fixture-ask", "answers": [
                {"id": "db", "selectedOptions": [], "customInput": "DuckDB"},
                {"id": "features", "selectedOptions": ["Search"]}
            ]})
        );
    }
}
