use crate::tui::commands::{self, MAX_VISIBLE_SUGGESTIONS};
use crate::tui::highlight;
use crate::tui::state::{AppState, FilterTarget, Overlay, PromptAction};
use crate::tui::util::centered;
use ratatui::backend::Backend;
use ratatui::layout::Rect;
use ratatui::text::{Span, Spans};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph};
use ratatui::Frame;

pub fn draw<B: Backend>(f: &mut Frame<B>, size: Rect, status: Rect, app: &AppState) {
    match &app.overlay {
        None => draw_completion(f, size, app),
        Some(Overlay::Palette { input, selected }) => draw_palette(f, size, app, input, *selected),
        Some(Overlay::Prompt { action, input }) => draw_prompt(f, size, app, action, input),
        Some(Overlay::Confirm { message, .. }) => draw_confirm(f, size, app, message),
        Some(Overlay::Picker { input, selected }) => draw_picker(f, size, app, input, *selected),
        Some(Overlay::Filter { target }) => draw_filter(f, status, app, target),
    }
}

fn frame<'a>(app: &AppState, title: String) -> Block<'a> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(app.theme.token(highlight::TokenKind::Name))
        .style(app.theme.text())
        .title(Span::styled(title, app.theme.text()))
}

fn input_line(f_area: Rect, prefix: &str, input: &str) -> (u16, u16) {
    let x = f_area.x + (prefix.chars().count() + input.chars().count()) as u16;
    (x.min(f_area.right().saturating_sub(1)), f_area.y)
}

fn popup_y(below: bool, cursor_y: u16, height: u16) -> u16 {
    if below {
        return cursor_y + 1;
    }
    cursor_y.saturating_sub(height)
}

fn draw_completion<B: Backend>(f: &mut Frame<B>, size: Rect, app: &AppState) {
    let Some(c) = &app.completion else {
        return;
    };
    let Some(buf) = app.buffer(app.tab) else {
        return;
    };
    let digits = buf.lines().len().to_string().len() as u16;
    let word = buf.before_cursor().chars().count() as u16;
    let x = 1 + digits + 3 + (buf.col as u16).saturating_sub(word);
    let cursor_y = 2 + (buf.row - buf.scroll) as u16;
    let width = c
        .items
        .iter()
        .map(|s| s.name.len() + s.label.len() + 4)
        .max()
        .unwrap_or(10) as u16
        + 2;
    let height = c.items.len() as u16 + 2;
    let below = cursor_y + 1 + height <= size.bottom().saturating_sub(1);
    let y = popup_y(below, cursor_y, height);
    let area = Rect {
        x: x.min(size.width.saturating_sub(width)),
        y,
        width: width.min(size.width),
        height: height.min(size.height),
    };
    let name_width = c.items.iter().map(|s| s.name.len()).max().unwrap_or(0);
    let items: Vec<ListItem> = c
        .items
        .iter()
        .map(|s| {
            ListItem::new(Spans::from(vec![
                Span::raw(format!("{:<name_width$}  ", s.name)),
                Span::styled(s.label.clone(), app.theme.dim_text()),
            ]))
        })
        .collect();
    let mut state = ListState::default();
    state.select(Some(c.selected));
    let list = List::new(items)
        .block(frame(app, " Tab accepts ".to_string()))
        .highlight_style(app.theme.list_highlight());
    f.render_widget(Clear, area);
    f.render_stateful_widget(list, area, &mut state);
}

fn draw_palette<B: Backend>(
    f: &mut Frame<B>,
    size: Rect,
    app: &AppState,
    input: &str,
    selected: usize,
) {
    let list = commands::suggestions(app, input);
    let rows = list.len().min(MAX_VISIBLE_SUGGESTIONS) as u16;
    let width = 78.min(size.width.saturating_sub(2));
    let area = Rect {
        x: size.x + (size.width - width) / 2,
        y: size.y + 2.min(size.height),
        width,
        height: (rows + 3).min(size.height.saturating_sub(2)),
    };
    f.render_widget(Clear, area);
    let outer = frame(app, " commands ".to_string());
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    if inner.height == 0 {
        return;
    }
    let mut prompt = highlight::spans(
        highlight::command_tokens(input, commands::is_command, |c, a| {
            commands::is_known_argument(app, c, a)
        }),
        &app.theme,
    );
    prompt.0.insert(0, Span::styled("> ", app.theme.dim_text()));
    let prompt_area = Rect { height: 1, ..inner };
    f.render_widget(Paragraph::new(prompt), prompt_area);
    let (x, y) = input_line(prompt_area, "> ", input);
    f.set_cursor(x, y);
    let list_area = Rect {
        y: inner.y + 1,
        height: inner.height - 1,
        ..inner
    };
    let (start, row) = commands::suggestion_window(selected, list.len(), list_area.height as usize);
    let items: Vec<ListItem> = list
        .iter()
        .skip(start)
        .take(list_area.height as usize)
        .map(|s| {
            ListItem::new(Spans::from(vec![
                Span::raw(format!("{:<14}", s.text)),
                Span::styled(s.help.clone(), app.theme.dim_text()),
            ]))
        })
        .collect();
    let mut state = ListState::default();
    if !items.is_empty() {
        state.select(Some(row));
    }
    let widget = List::new(items).highlight_style(app.theme.list_highlight());
    f.render_stateful_widget(widget, list_area, &mut state);
}

fn draw_prompt<B: Backend>(
    f: &mut Frame<B>,
    size: Rect,
    app: &AppState,
    action: &PromptAction,
    input: &str,
) {
    let title = match action {
        PromptAction::Add => " new profile ".to_string(),
        PromptAction::Rename(i) => format!(" rename {} ", app.profiles[*i].name),
        PromptAction::Duplicate(i) => format!(" copy {} as ", app.profiles[*i].name),
        PromptAction::AddItem => " new value: value  # tag, tag ".to_string(),
        PromptAction::EditItem(_) => " edit value: value  # tag, tag ".to_string(),
        PromptAction::AddDef => " new def: NAME list ':' or NAME value ".to_string(),
        PromptAction::EditDef(_) => " edit def: NAME list ':' or NAME value ".to_string(),
    };
    let width = (input.chars().count() as u16 + 4).max(64);
    let area = centered(width.min(size.width), 3, size);
    f.render_widget(Clear, area);
    let outer = frame(app, title);
    let inner = outer.inner(area);
    f.render_widget(Paragraph::new(input.to_string()).block(outer), area);
    let (x, y) = input_line(inner, "", input);
    f.set_cursor(x, y);
}

fn draw_confirm<B: Backend>(f: &mut Frame<B>, size: Rect, app: &AppState, message: &str) {
    let width = (message.chars().count() as u16 + 4).max(30).min(size.width);
    let area = centered(width, 4, size);
    f.render_widget(Clear, area);
    let body = vec![
        Spans::from(Span::raw(message.to_string())),
        Spans::from(Span::styled("y yes · n no", app.theme.dim_text())),
    ];
    f.render_widget(
        Paragraph::new(body).block(frame(app, " confirm ".to_string())),
        area,
    );
}

fn picker_hint(app: &AppState) -> &'static str {
    if app.items.is_empty() {
        return "the library is empty; add values in the library tab";
    }
    "no match"
}

fn draw_picker<B: Backend>(
    f: &mut Frame<B>,
    size: Rect,
    app: &AppState,
    input: &str,
    selected: usize,
) {
    let area = centered(64, 14, size);
    f.render_widget(Clear, area);
    let outer = frame(app, " insert from library ".to_string());
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    if inner.height == 0 {
        return;
    }
    let prompt_area = Rect { height: 1, ..inner };
    f.render_widget(
        Paragraph::new(Spans::from(vec![
            Span::styled("> ", app.theme.dim_text()),
            Span::raw(input.to_string()),
        ])),
        prompt_area,
    );
    let (x, y) = input_line(prompt_area, "> ", input);
    f.set_cursor(x, y);
    let list_area = Rect {
        y: inner.y + 1,
        height: inner.height - 1,
        ..inner
    };
    let found = app.picker_items(input);
    if found.is_empty() {
        let hint = picker_hint(app);
        f.render_widget(
            Paragraph::new(Span::styled(hint, app.theme.dim_text())),
            list_area,
        );
        return;
    }
    let (start, row) =
        commands::suggestion_window(selected, found.len(), list_area.height as usize);
    let items: Vec<ListItem> = found
        .iter()
        .skip(start)
        .take(list_area.height as usize)
        .map(|i| {
            ListItem::new(Spans::from(vec![
                Span::raw(format!("{:<36}", i.value)),
                Span::styled(i.tags.join(", "), app.theme.dim_text()),
            ]))
        })
        .collect();
    let mut state = ListState::default();
    state.select(Some(row));
    let widget = List::new(items).highlight_style(app.theme.list_highlight());
    f.render_stateful_widget(widget, list_area, &mut state);
}

fn draw_filter<B: Backend>(f: &mut Frame<B>, area: Rect, app: &AppState, target: &FilterTarget) {
    let text = match target {
        FilterTarget::Profiles => &app.profiles_filter,
        FilterTarget::Library => &app.library_filter,
        FilterTarget::Defs => &app.defs_filter,
    };
    let line = Spans::from(vec![
        Span::styled(" /", app.theme.token(highlight::TokenKind::Name)),
        Span::raw(text.clone()),
        Span::styled("   Enter keep · Esc clear", app.theme.dim_text()),
    ]);
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new(line).style(app.theme.text()), area);
    let (x, y) = input_line(area, " /", text);
    f.set_cursor(x, y);
}
