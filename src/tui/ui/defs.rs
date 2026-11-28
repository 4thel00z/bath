//! The defs tab pane: the draft with its export preview, and the history.

use super::{block, diff_lines, used_in_lines};
use crate::config::VarKind;
use crate::envfile::quote;
use crate::history::{self, Change};
use crate::tui::draft::{DefDraft, DefField, DefsFocus};
use crate::tui::highlight::TokenKind;
use crate::tui::state::{AppState, SaveOutcome};
use ratatui::backend::Backend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Span, Spans};
use ratatui::widgets::{List, ListItem, Paragraph, Wrap};
use ratatui::Frame;

pub fn draw_pane<B: Backend>(f: &mut Frame<B>, area: Rect, app: &mut AppState) {
    let (title, lines) = match app.defs_focus {
        DefsFocus::Draft => draft_pane(app),
        DefsFocus::History => {
            draw_history(f, area, app);
            return;
        }
        DefsFocus::List => usage_pane(app),
    };
    let body = Paragraph::new(lines)
        .block(block(app, title))
        .wrap(Wrap { trim: false });
    f.render_widget(body, area);
}

fn heading(app: &AppState, text: &str) -> Spans<'static> {
    Spans::from(Span::styled(
        text.to_string(),
        app.theme.token(TokenKind::Keyword),
    ))
}

fn dim(app: &AppState, text: String) -> Spans<'static> {
    Spans::from(Span::styled(text, app.theme.dim_text()))
}

fn usage_pane(app: &AppState) -> (String, Vec<Spans<'static>>) {
    let Some(index) = app.selected_def() else {
        return (" used in ".to_string(), Vec::new());
    };
    let name = app.custom_var_defs[index].name.clone();
    let users: Vec<String> = app
        .profiles
        .iter()
        .filter(|p| !history::var_entries(&p.entries, &name).is_empty())
        .map(|p| p.name.clone())
        .collect();
    let mut lines = vec![heading(app, "used in")];
    lines.extend(used_in_lines(app, users));
    lines.push(Spans::from(""));
    lines.push(dim(app, "e edit · h history".to_string()));
    (format!(" {name} "), lines)
}

fn field_label(app: &AppState, draft: &DefDraft, field: DefField, label: &str) -> Span<'static> {
    let style = focus_style(app, draft.field == field);
    Span::styled(format!("{label:<11}"), style)
}

fn focus_style(app: &AppState, focused: bool) -> Style {
    if focused {
        return app.theme.list_highlight();
    }
    app.theme.dim_text()
}

fn choice(app: &AppState, on: bool, text: &str) -> Span<'static> {
    if on {
        return Span::styled(text.to_string(), app.theme.token(TokenKind::Keyword));
    }
    Span::styled(text.to_string(), app.theme.dim_text())
}

fn caret(draft: &DefDraft, field: DefField) -> &'static str {
    if draft.field == field {
        return "▏";
    }
    ""
}

fn separator_text(draft: &DefDraft) -> String {
    let now = quote(&draft.separator);
    let Some(old) = draft
        .original
        .as_ref()
        .filter(|o| o.kind == VarKind::List && o.separator != draft.separator)
    else {
        return now;
    };
    format!("{} → {now}", quote(&old.separator))
}

fn field_lines(app: &AppState, draft: &DefDraft) -> Vec<Spans<'static>> {
    let list = draft.kind == VarKind::List;
    let mut lines = vec![
        Spans::from(vec![
            field_label(app, draft, DefField::Name, "name"),
            Span::styled(
                format!("{}{}", draft.name, caret(draft, DefField::Name)),
                app.theme.token(TokenKind::Name),
            ),
        ]),
        Spans::from(vec![
            field_label(app, draft, DefField::Kind, "holds"),
            choice(app, list, "a list"),
            Span::styled(" · ", app.theme.dim_text()),
            choice(app, !list, "single"),
        ]),
    ];
    if list {
        lines.push(Spans::from(vec![
            field_label(app, draft, DefField::Separator, "joined by"),
            Span::styled(
                format!(
                    "{}{}",
                    separator_text(draft),
                    caret(draft, DefField::Separator)
                ),
                app.theme.token(TokenKind::Separator),
            ),
        ]));
    }
    lines
}

fn suggestion_lines(app: &AppState) -> Vec<Spans<'static>> {
    let suggestions = app.draft_suggestions();
    if suggestions.is_empty() {
        return Vec::new();
    }
    let width = suggestions.iter().map(|s| s.name.len()).max().unwrap_or(0) + 2;
    let mut lines = vec![Spans::from(""), heading(app, "Tab takes the first")];
    lines.extend(suggestions.iter().map(|s| {
        Spans::from(vec![
            Span::styled(format!("{:<width$}", s.name), app.theme.text()),
            Span::styled(s.label.clone(), app.theme.dim_text()),
        ])
    }));
    lines
}

/// Lines describing what applying `change` does to each profile's export;
/// profiles edited since are left out, as applying skips them.
fn change_lines(app: &AppState, change: &Change) -> Vec<Spans<'static>> {
    if let Some(refused) = app.check_change(change) {
        return vec![Spans::from(Span::styled(
            format!("✗ {}", refused_text(refused)),
            app.theme.token(TokenKind::Error),
        ))];
    }
    let skipped = change.stale(&app.profiles);
    let mut applied = change.clone();
    applied.profiles.retain(|c| !skipped.contains(&c.profile));
    let diffs = applied.export_diffs(&app.profiles, app.export_mode);
    if diffs.is_empty() {
        return vec![dim(app, "no profile export changes".to_string())];
    }
    diffs
        .into_iter()
        .flat_map(|d| {
            let mut lines = vec![Spans::from(Span::styled(d.profile, app.theme.text()))];
            lines.extend(diff_lines(app, &d.removed, &d.added));
            lines
        })
        .collect()
}

fn refused_text(outcome: SaveOutcome) -> String {
    match outcome {
        SaveOutcome::Invalid { message, .. }
        | SaveOutcome::Blocked(message)
        | SaveOutcome::Saved(message) => message,
        SaveOutcome::Unchanged => String::new(),
    }
}

fn draft_title(draft: &DefDraft) -> String {
    let name = draft
        .original
        .as_ref()
        .map(|o| o.name.clone())
        .unwrap_or_else(|| "new def".to_string());
    if !draft.is_modified() {
        return format!(" {name} ");
    }
    format!(" {name} · draft ● ")
}

fn draft_pane(app: &AppState) -> (String, Vec<Spans<'static>>) {
    let Some(draft) = app.draft.as_ref() else {
        return usage_pane(app);
    };
    let mut lines = field_lines(app, draft);
    lines.extend(suggestion_lines(app));
    lines.push(Spans::from(""));
    lines.push(heading(app, "what changes"));
    let Some(change) = app.draft_change() else {
        lines.push(dim(app, "nothing yet".to_string()));
        return (draft_title(draft), lines);
    };
    lines.extend(change_lines(app, &change));
    (draft_title(draft), lines)
}

fn history_row(app: &AppState, change: &Change, now: i64) -> Spans<'static> {
    Spans::from(vec![
        Span::styled(
            format!("{:<4}", history::age(change.at, now)),
            app.theme.dim_text(),
        ),
        Span::styled(change.summary(), app.theme.text()),
    ])
}

fn recorded_lines(app: &AppState, change: &Change) -> Vec<Spans<'static>> {
    if change.profiles.is_empty() {
        return vec![dim(app, "only the def changed".to_string())];
    }
    change
        .profiles
        .iter()
        .flat_map(|c| {
            let before = values(&c.before);
            let after = values(&c.after);
            vec![
                Spans::from(Span::styled(c.profile.clone(), app.theme.text())),
                dim(app, format!("{before} → {after}")),
            ]
        })
        .collect()
}

fn values(entries: &[crate::config::Entry]) -> String {
    let separator = crate::export::join_separator(entries, " ");
    let joined = entries
        .iter()
        .map(crate::envfile::entry_value)
        .collect::<Vec<_>>()
        .join(&separator);
    format!("\"{joined}\"")
}

fn detail_lines(app: &AppState) -> Vec<Spans<'static>> {
    let Some(change) = app.selected_change() else {
        return vec![dim(app, "no def changes recorded yet".to_string())];
    };
    let Some(undo) = app.pending_undo.as_ref() else {
        let mut lines = vec![heading(app, "what it changed")];
        lines.extend(recorded_lines(app, change));
        return lines;
    };
    let mut lines = vec![heading(app, &format!("undo will: {}", undo.summary()))];
    lines.extend(change_lines(app, undo));
    let skipped = undo.stale(&app.profiles);
    if !skipped.is_empty() {
        lines.push(dim(
            app,
            format!("skips {} (edited since)", skipped.join(", ")),
        ));
    }
    lines
}

fn draw_history<B: Backend>(f: &mut Frame<B>, area: Rect, app: &mut AppState) {
    let height = (app.history.len() as u16 + 2).clamp(3, area.height / 2);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(height), Constraint::Min(0)])
        .split(area);
    let now = history::now();
    let items: Vec<ListItem> = app
        .history
        .iter()
        .map(|c| ListItem::new(history_row(app, c, now)))
        .collect();
    let list = List::new(items)
        .block(block(app, " history ".to_string()))
        .highlight_style(app.theme.list_highlight());
    f.render_stateful_widget(list, rows[0], &mut app.history_list);
    let details = Paragraph::new(detail_lines(app))
        .block(block(app, String::new()))
        .wrap(Wrap { trim: false });
    f.render_widget(details, rows[1]);
}
