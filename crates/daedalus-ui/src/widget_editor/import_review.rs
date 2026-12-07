use super::WidgetEditor;
use daedalus_proto::workbench::WidgetResult;

#[derive(Clone, Debug, Default)]
pub(super) struct ImportReview {
    pub(super) token: Option<uuid::Uuid>,
    pub(super) lines: Vec<String>,
    pub(super) scope: Option<[String; 2]>,
}

impl WidgetEditor {
    pub(crate) fn start_import_review(&mut self) -> uuid::Uuid {
        self.sharing.begin_review()
    }

    pub fn finish_import_review(&mut self, token: uuid::Uuid) -> bool {
        self.sharing.finish_review(token)
    }

    pub(crate) fn is_reviewing_import(&self) -> bool {
        self.sharing.review.token.is_some()
    }

    pub(crate) fn set_import_review_scope(&mut self, source: String, destination: String) {
        self.sharing.review.scope =
            Some([format!("From · {source}"), format!("To · {destination}")]);
    }

    pub fn set_import_review_destination(&mut self, destination: String) {
        if let Some(scope) = &mut self.sharing.review.scope {
            scope[1] = format!("To · {destination}");
        }
    }

    pub(crate) fn import_review_scope(&self) -> Option<&[String; 2]> {
        self.sharing.review.scope.as_ref()
    }

    pub(crate) fn import_lines(&self) -> &[String] {
        &self.sharing.review.lines
    }

    pub fn show_import_review(&mut self, result: WidgetResult) {
        let lines = &mut self.sharing.review.lines;
        lines.clear();
        for (label, value) in &result.details {
            let rows = wrap_review_row(&format!("{label} · {value}"));
            if rows.len() > 1 {
                let value_rows = wrap_review_row(value);
                if value_rows.len() == 1 {
                    lines.extend(wrap_review_row(label));
                    lines.extend(value_rows);
                    continue;
                }
            }
            lines.extend(rows);
        }
        self.preview = Some(result);
    }

    pub fn clear_import_review(&mut self) {
        self.sharing.reset();
        self.clear_preview();
    }
}

fn wrap_review_row(text: &str) -> Vec<String> {
    // Fit long argument and environment values into readable settings rows.
    const MAX_COLUMNS: usize = 34;
    let mut printable = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_control() {
            printable.extend(character.escape_default());
        } else {
            printable.push(character);
        }
    }
    let mut rows = Vec::new();
    let mut row = String::new();
    let mut columns = 0;
    for character in printable.chars() {
        let width = if character.is_ascii() && !matches!(character, 'M' | 'W' | 'm' | 'w' | '@') {
            1
        } else {
            2
        };
        if columns + width > MAX_COLUMNS {
            rows.push(std::mem::take(&mut row));
            columns = 0;
        }
        row.push(character);
        columns += width;
    }
    rows.push(row);
    rows
}
