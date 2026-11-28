mod overlay;

use crate::config::{CustomVarDef, VarKind};
use crate::envfile::{self, LineKind, Severity};
use crate::export::OperationMode;
use crate::tui::commands::COMMANDS;
use crate::tui::highlight::{self, TokenKind};
use crate::tui::state::{AppState, Overlay};
use crate::tui::view::{Tab, TABS};
use ratatui::backend::Backend;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Span, Spans};
use ratatui::widgets::{Block, Borders, List, ListItem, Paragraph};
use ratatui::Frame;

pub fn draw<B: Backend>(f: &mut Frame<B>, app: &mut AppState) {
    let size = f.size();
    f.render_widget(Block::default().style(app.theme.background()), size);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(size);
    draw_tabs(f, rows[0], app);
    match app.tab {
        Tab::Env => draw_env(f, rows[1], app),
        Tab::Profiles => draw_profiles(f, rows[1], app),
        Tab::Library => draw_library(f, rows[1], app),
        Tab::Defs => draw_defs(f, rows[1], app),
        Tab::Export => draw_export(f, rows[1], app),
        Tab::Help => draw_help(f, rows[1], app),
    }
    draw_status(f, rows[2], app);
    overlay::draw(f, size, rows[2], app);
}

fn tab_label(app: &AppState, tab: Tab) -> String {
    let name = match tab {
        Tab::Env => app.env_title(),
        Tab::Profiles => "profiles".to_string(),
        Tab::Library => "library".to_string(),
        Tab::Defs => "defs".to_string(),
        Tab::Export => "export".to_string(),
        Tab::Help => "help".to_string(),
    };
    let modified = app.buffer(tab).is_some_and(|b| b.is_modified());
    if !modified {
        return name;
    }
    format!("{name} ●")
}

fn tab_style(app: &AppState, active: bool) -> Style {
    if active {
        return app.theme.list_highlight();
    }
    app.theme.dim_text()
}

fn draw_tabs<B: Backend>(f: &mut Frame<B>, area: Rect, app: &AppState) {
    let mut spans = vec![Span::styled(" bath ", app.theme.token(TokenKind::Keyword))];
    for (i, tab) in TABS.iter().enumerate() {
        let style = tab_style(app, *tab == app.tab);
        spans.push(Span::styled(
            format!(" {} {} ", i + 1, tab_label(app, *tab)),
            style,
        ));
        spans.push(Span::styled(" ", app.theme.text()));
    }
    f.render_widget(Paragraph::new(Spans::from(spans)), area);
}

fn block<'a>(app: &AppState, title: String) -> Block<'a> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(app.theme.border())
        .style(app.theme.text())
        .title(Span::styled(title, app.theme.dim_text()))
}

fn split_columns(area: Rect, width: u16) -> (Rect, Rect) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(0), Constraint::Length(width)])
        .split(area);
    (cols[0], cols[1])
}

fn split_right(area: Rect, width: u16) -> (Rect, Rect) {
    if area.width < width + 30 {
        return split_columns(area, 0);
    }
    split_columns(area, width)
}

fn marker_style(app: &AppState, severity: Option<Severity>) -> (char, Style) {
    let colors = &app.theme.colors;
    match severity {
        Some(Severity::Error) => ('✗', app.theme.token(TokenKind::Error)),
        Some(Severity::Warning) => ('!', app.theme.text().fg(colors.warning)),
        None => (' ', app.theme.dim_text()),
    }
}

fn number_style(app: &AppState, current: bool) -> Style {
    if current {
        return app.theme.text();
    }
    app.theme.dim_text()
}

/// Draw a buffer tab: gutter with line numbers and markers, highlighted lines,
/// and the cursor.
fn draw_buffer<B: Backend>(
    f: &mut Frame<B>,
    area: Rect,
    app: &mut AppState,
    title: String,
    lines: Vec<Spans<'static>>,
    markers: Vec<Option<Severity>>,
) {
    let tab = app.tab;
    let outer = block(app, title);
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    let Some(buf) = app.buffer_mut(tab) else {
        return;
    };
    buf.scroll_into_view(inner.height as usize);
    let (scroll, row, col) = (buf.scroll, buf.row, buf.col);
    let total = buf.lines().len();
    let digits = total.to_string().len();
    let gutter = digits as u16 + 3;
    let rendered: Vec<Spans> = lines
        .into_iter()
        .enumerate()
        .skip(scroll)
        .take(inner.height as usize)
        .map(|(i, line)| {
            let (mark, mark_style) = marker_style(app, markers.get(i).copied().flatten());
            let number_style = number_style(app, i == row);
            let mut spans = vec![
                Span::styled(mark.to_string(), mark_style),
                Span::styled(format!("{:>digits$}  ", i + 1), number_style),
            ];
            spans.extend(line.0);
            Spans::from(spans)
        })
        .collect();
    f.render_widget(Paragraph::new(rendered), inner);
    if app.overlay.is_some() {
        return;
    }
    let x = (inner.x + gutter + col as u16).min(inner.right().saturating_sub(1));
    let y = inner.y + (row - scroll) as u16;
    f.set_cursor(x, y);
}

fn tokens(app: &AppState, kind: TokenKind, text: &str) -> Span<'static> {
    Span::styled(text.to_string(), app.theme.token(kind))
}

fn separator_glyph(separator: &str) -> String {
    match separator {
        " " => "␣".to_string(),
        "\t" => "⇥".to_string(),
        other => other.chars().next().map(String::from).unwrap_or_default(),
    }
}

/// The definition each env line belongs to (its var, or the var above a
/// continuation line).
fn line_defs(app: &AppState, parsed: &envfile::Parsed) -> Vec<Option<CustomVarDef>> {
    let lines = app.env.lines();
    let mut current: Option<CustomVarDef> = None;
    lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            if let Some(v) = parsed.vars.iter().find(|v| v.line == i) {
                current = Some(v.def.clone());
                return current.clone();
            }
            if matches!(envfile::classify(line), LineKind::Var { .. }) {
                current = app.resolve(&line[..line.find([' ', '=', '[']).unwrap_or(line.len())]);
            }
            current.clone()
        })
        .collect()
}

fn continuation_lead(indent: usize, pad: usize, glyph: &str) -> String {
    if glyph.is_empty() || indent < 2 {
        return " ".repeat(indent);
    }
    format!("{}{glyph} ", " ".repeat(pad))
}

fn env_line(app: &AppState, line: &str, def: Option<&CustomVarDef>) -> Spans<'static> {
    let separator = match def {
        Some(d) if d.kind == VarKind::List => d.separator.clone(),
        _ => String::new(),
    };
    let value = |text: &str| -> Vec<Span<'static>> {
        highlight::spans(highlight::value_tokens(text, &separator), &app.theme).0
    };
    let mut spans = Vec::new();
    match envfile::classify(line) {
        LineKind::Blank => spans.push(tokens(app, TokenKind::Plain, line)),
        LineKind::Comment => spans.push(Span::styled(line.to_string(), app.theme.dim_text())),
        LineKind::Continuation { indent } => {
            let glyph = separator_glyph(&separator);
            let pad = indent.saturating_sub(2);
            let lead = continuation_lead(indent, pad, &glyph);
            spans.push(Span::styled(lead, app.theme.dim_text()));
            spans.extend(value(&line[indent..]));
        }
        LineKind::Var {
            name_end,
            spec,
            equals,
        } => {
            spans.push(tokens(app, TokenKind::Name, &line[..name_end]));
            let mut at = name_end;
            if let Some((start, end)) = spec {
                spans.push(tokens(app, TokenKind::Plain, &line[at..start]));
                spans.push(tokens(app, TokenKind::Keyword, &line[start..end]));
                at = end;
            }
            let Some(eq) = equals else {
                spans.push(tokens(app, TokenKind::Error, &line[at..]));
                return Spans::from(spans);
            };
            spans.push(tokens(app, TokenKind::Plain, &line[at..eq]));
            spans.push(tokens(app, TokenKind::Operator, "="));
            spans.extend(value(&line[eq + 1..]));
        }
    }
    Spans::from(spans)
}

fn draw_env<B: Backend>(f: &mut Frame<B>, area: Rect, app: &mut AppState) {
    let parsed = app.parse_env();
    let defs = line_defs(app, &parsed);
    let lines: Vec<Spans> = app
        .env
        .lines()
        .iter()
        .zip(defs.iter())
        .map(|(line, def)| env_line(app, line, def.as_ref()))
        .collect();
    let markers = (0..app.env.lines().len())
        .map(|i| parsed.diagnostic(i).map(|d| d.severity))
        .collect();
    let title = format!(" {} ", app.env_title());
    draw_buffer(f, area, app, title, lines, markers);
}

fn flag(on: bool, symbol: &str) -> String {
    if on {
        return symbol.to_string();
    }
    " ".repeat(symbol.chars().count())
}

fn filtered_title(name: &str, filter: &str) -> String {
    if filter.is_empty() {
        return format!(" {name} ");
    }
    format!(" {name} /{filter} ")
}

fn draw_profiles<B: Backend>(f: &mut Frame<B>, area: Rect, app: &mut AppState) {
    let (left, right) = split_right(area, area.width / 2);
    let visible = app.visible_profiles();
    let items: Vec<ListItem> = visible
        .iter()
        .map(|i| {
            let p = &app.profiles[*i];
            let mark = flag(*i == app.active_profile_index, "● ");
            let vars = envfile::group_entries(&p.entries).len();
            ListItem::new(Spans::from(vec![
                Span::styled(mark, app.theme.token(TokenKind::Name)),
                Span::styled(format!("{:<24}", p.name), app.theme.text()),
                Span::styled(format!("{vars} vars"), app.theme.dim_text()),
            ]))
        })
        .collect();
    let title = filtered_title("profiles", &app.profiles_filter);
    let list = List::new(items)
        .block(block(app, title))
        .highlight_style(app.theme.list_highlight());
    f.render_stateful_widget(list, left, &mut app.profile_list);
    let Some(index) = app.selected_profile() else {
        return;
    };
    let profile = &app.profiles[index];
    let lines: Vec<Spans> = envfile::format(&profile.entries, |n| app.resolve(n))
        .iter()
        .map(|l| Spans::from(Span::styled(l.clone(), app.theme.dim_text())))
        .collect();
    let preview = Paragraph::new(lines).block(block(app, format!(" {}.env ", profile.name)));
    f.render_widget(preview, right);
}

fn kind_label(def: &CustomVarDef) -> String {
    match def.kind {
        VarKind::Scalar => "value".to_string(),
        VarKind::List => format!("list {}", envfile::quote(&def.separator)),
    }
}

fn used_in_lines(app: &AppState, users: Vec<String>) -> Vec<Spans<'static>> {
    if users.is_empty() {
        return vec![Spans::from(Span::styled(
            "not used in any profile",
            app.theme.dim_text(),
        ))];
    }
    users
        .into_iter()
        .map(|u| Spans::from(Span::styled(u, app.theme.text())))
        .collect()
}

fn empty_text(filter: &str, what: &str) -> String {
    if filter.is_empty() {
        return format!(" no {what} yet; a adds one");
    }
    format!(" nothing matches /{filter}")
}

fn empty_hint<'a>(app: &AppState, filter: &str, what: &str) -> List<'a> {
    let text = empty_text(filter, what);
    List::new(vec![ListItem::new(Span::styled(
        text,
        app.theme.dim_text(),
    ))])
}

fn draw_library<B: Backend>(f: &mut Frame<B>, area: Rect, app: &mut AppState) {
    let (left, right) = split_right(area, 36);
    let visible = app.visible_items();
    let title = filtered_title("library", &app.library_filter);
    if visible.is_empty() {
        let hint = empty_hint(app, &app.library_filter, "values").block(block(app, title));
        f.render_widget(hint, left);
        f.render_widget(block(app, " used in ".to_string()), right);
        return;
    }
    let width = visible
        .iter()
        .map(|i| app.items[*i].value.chars().count())
        .max()
        .unwrap_or(0)
        .clamp(20, 60)
        + 2;
    let items: Vec<ListItem> = visible
        .iter()
        .map(|i| {
            let item = &app.items[*i];
            ListItem::new(Spans::from(vec![
                tokens(app, TokenKind::Value, &format!(" {:<width$}", item.value)),
                Span::styled(item.tags.join(", "), app.theme.token(TokenKind::Reference)),
            ]))
        })
        .collect();
    let list = List::new(items)
        .block(block(app, title))
        .highlight_style(app.theme.list_highlight());
    f.render_stateful_widget(list, left, &mut app.library_list);
    let Some(index) = app.selected_item() else {
        return;
    };
    let users = app.value_users(&app.items[index].value);
    f.render_widget(
        Paragraph::new(used_in_lines(app, users)).block(block(app, " used in ".to_string())),
        right,
    );
}

fn usage_label(app: &AppState, name: &str) -> String {
    let Some(profile) = app.profile_using(name) else {
        return String::new();
    };
    format!("used in {profile}")
}

fn draw_defs_list<B: Backend>(f: &mut Frame<B>, area: Rect, app: &mut AppState) {
    let visible = app.visible_defs();
    let title = filtered_title("your defs", &app.defs_filter);
    if visible.is_empty() {
        let hint =
            empty_hint(app, &app.defs_filter, "definitions of yours").block(block(app, title));
        f.render_widget(hint, area);
        return;
    }
    let items: Vec<ListItem> = visible
        .iter()
        .map(|i| {
            let d = &app.custom_var_defs[*i];
            ListItem::new(Spans::from(vec![
                tokens(app, TokenKind::Name, &format!(" {:<24}", d.name)),
                tokens(app, TokenKind::Keyword, &format!("{:<12}", kind_label(d))),
                Span::styled(usage_label(app, &d.name), app.theme.dim_text()),
            ]))
        })
        .collect();
    let list = List::new(items)
        .block(block(app, title))
        .highlight_style(app.theme.list_highlight());
    f.render_stateful_widget(list, area, &mut app.defs_list);
}

fn draw_defs<B: Backend>(f: &mut Frame<B>, area: Rect, app: &mut AppState) {
    let (left, right) = split_right(area, 44);
    draw_defs_list(f, left, app);
    let q = app.defs_filter.to_lowercase();
    let matching: Vec<&crate::catalog::KnownVar> = app
        .catalog
        .vars
        .iter()
        .filter(|v| v.name.to_lowercase().contains(&q) || v.group.to_lowercase().contains(&q))
        .collect();
    let width = matching.iter().map(|v| v.name.len()).max().unwrap_or(0) + 1;
    let known: Vec<Spans> = matching
        .into_iter()
        .map(|v| {
            let def = CustomVarDef {
                name: v.name.clone(),
                kind: v.kind.clone(),
                separator: v.separator.clone(),
            };
            let defined = flag(app.custom_var_defs.iter().any(|d| d.name == v.name), "✓");
            Spans::from(vec![
                Span::styled(defined, app.theme.token(TokenKind::Name)),
                Span::styled(format!(" {:<width$}", v.name), app.theme.text()),
                Span::styled(
                    format!("{:<9} {}", kind_label(&def), v.group),
                    app.theme.dim_text(),
                ),
            ])
        })
        .collect();
    f.render_widget(
        Paragraph::new(known).block(block(app, " known ".to_string())),
        right,
    );
}

fn mode_name(mode: OperationMode) -> &'static str {
    match mode {
        OperationMode::Prepend => "prepend",
        OperationMode::Append => "append",
        OperationMode::Replace => "replace",
    }
}

fn export_spans(app: &AppState, line: &str) -> Spans<'static> {
    let name = line
        .strip_prefix("export ")
        .and_then(|r| r.split_once('='))
        .map(|(n, _)| n)
        .unwrap_or("");
    let separator = app
        .resolve(name)
        .filter(|d| d.kind == VarKind::List)
        .map(|d| d.separator)
        .unwrap_or_default();
    highlight::spans(highlight::export_tokens(line, &separator), &app.theme)
}

fn draw_export<B: Backend>(f: &mut Frame<B>, area: Rect, app: &mut AppState) {
    let diff = app.export_diff();
    let rows = match &diff {
        Some((removed, added)) => {
            let height = (removed.len() + added.len() + 2).min(area.height as usize / 2) as u16;
            Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(0), Constraint::Length(height)])
                .split(area)
        }
        None => Layout::default()
            .constraints([Constraint::Min(0)])
            .split(area),
    };
    let text = app.export_text();
    let lines: Vec<Spans> = text.lines().map(|l| export_spans(app, l)).collect();
    let title = format!(
        " export {} · {} ",
        app.active_profile().name,
        mode_name(app.export_mode)
    );
    let body = Paragraph::new(lines)
        .block(block(app, title))
        .scroll((app.scroll, 0));
    f.render_widget(body, rows[0]);
    let Some((removed, added)) = diff else {
        return;
    };
    let colors = &app.theme.colors;
    let mut lines: Vec<Spans> = removed
        .iter()
        .map(|l| {
            Spans::from(Span::styled(
                format!("- {l}"),
                app.theme.text().fg(colors.error),
            ))
        })
        .collect();
    lines.extend(added.iter().map(|l| {
        Spans::from(Span::styled(
            format!("+ {l}"),
            app.theme.text().fg(colors.success),
        ))
    }));
    let title = format!(" unsaved changes in {} ", app.env_title());
    f.render_widget(Paragraph::new(lines).block(block(app, title)), rows[1]);
}

fn help_lines(app: &AppState) -> Vec<Spans<'static>> {
    let heading = |s: &str| {
        Spans::from(Span::styled(
            s.to_string(),
            app.theme.token(TokenKind::Keyword),
        ))
    };
    let row = |k: &str, v: &str| {
        Spans::from(vec![
            Span::styled(format!("  {k:<26}"), app.theme.token(TokenKind::Name)),
            Span::styled(v.to_string(), app.theme.text()),
        ])
    };
    let mut out = vec![
        heading("Everywhere"),
        row(
            "Tab / Shift+Tab",
            "next / previous tab (Tab accepts a completion first)",
        ),
        row("Alt+1 … Alt+6", "jump to a tab"),
        row("Ctrl+P", "commands"),
        row("Ctrl+S", "save the env tab"),
        row("Ctrl+Q / Ctrl+C", "quit (asks when something is unsaved)"),
        Spans::from(""),
        heading("Editing env"),
        row("Esc Esc", "discard unsaved changes"),
        row("Ctrl+Z", "undo"),
        row("Ctrl+K / Ctrl+D", "delete / duplicate line"),
        row("Alt+↑ / Alt+↓", "move line"),
        row("Ctrl+L", "insert a library value"),
        Spans::from(""),
        heading("The env file"),
        row("NAME = value", "one var per line"),
        row("  value", "indented lines add list parts"),
        row(
            "NAME [list ','] = a,b",
            "set kind and separator for a new var",
        ),
        Spans::from(""),
        heading("Profiles"),
        row("Enter", "use the profile"),
        row("a / e / y / d", "add / rename / duplicate / delete"),
        row("/", "filter"),
        Spans::from(""),
        heading("Library and defs (saved right away)"),
        row("a / e or Enter / d", "add / edit / delete"),
        row("y", "copy the value (library)"),
        row("/", "filter"),
        row("value  # tag, tag", "a library line"),
        row("NAME list ':' | NAME value", "a definition line"),
        Spans::from(""),
        heading("Export"),
        row("m / y", "cycle mode / copy to clipboard"),
        Spans::from(""),
        heading("Commands (Ctrl+P)"),
    ];
    out.extend(COMMANDS.iter().map(|c| row(&c.names.join(" "), c.help)));
    out.push(Spans::from(""));
    out.push(heading("Theme"));
    out.push(row(
        &format!("theme {}", app.theme_preset),
        "theme <name> in commands to change it",
    ));
    out
}

fn draw_help<B: Backend>(f: &mut Frame<B>, area: Rect, app: &mut AppState) {
    let body = Paragraph::new(help_lines(app))
        .block(block(app, " help ".to_string()))
        .scroll((app.scroll, 0));
    f.render_widget(body, area);
}

fn hints(tab: Tab) -> &'static str {
    match tab {
        Tab::Env => "Ctrl+S save · Esc Esc discard · Ctrl+L library · Ctrl+P commands",
        Tab::Profiles => "Enter use · a add · e rename · y duplicate · d delete · / filter",
        Tab::Library => "a add · e edit · d delete · y copy · / filter",
        Tab::Defs => "a add · e edit · d delete · / filter",
        Tab::Export => "m mode · y copy · j/k scroll",
        Tab::Help => "j/k scroll · Ctrl+P commands",
    }
}

fn describe_var(app: &AppState, name: &str) -> String {
    let kind = |d: &CustomVarDef| match d.kind {
        VarKind::Scalar => "value".to_string(),
        VarKind::List => format!("list {}", envfile::quote(&d.separator)),
    };
    if let Some(d) = app.var_defs.iter().find(|d| d.name == name) {
        let origin = AppState::origin(name);
        return format!("{name} · {} · {origin}", kind(d));
    }
    if let Some(m) = app.catalog.lookup(name) {
        return format!("{name} · {} · {}", kind(&m.def), m.label());
    }
    format!("{name} · value · new")
}

fn line_message(app: &AppState) -> Option<(String, Option<Severity>)> {
    match app.tab {
        Tab::Env => {
            let parsed = app.parse_env();
            if let Some(d) = parsed.diagnostic(app.env.row) {
                return Some((d.message.clone(), Some(d.severity)));
            }
            let name = app.env_var_at_cursor()?;
            Some((describe_var(app, &name), None))
        }
        _ => None,
    }
}

fn draw_status<B: Backend>(f: &mut Frame<B>, area: Rect, app: &AppState) {
    if matches!(app.overlay, Some(Overlay::Filter { .. })) {
        return;
    }
    let (message, style) = match (app.status.is_empty(), line_message(app)) {
        (false, _) => (
            app.status.clone(),
            app.theme.text().add_modifier(Modifier::BOLD),
        ),
        (true, Some((m, severity))) => (m, marker_style(app, severity).1),
        (true, None) => (String::new(), app.theme.text()),
    };
    let hint = hints(app.tab);
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Min(0),
            Constraint::Length(hint.chars().count() as u16 + 1),
        ])
        .split(area);
    f.render_widget(
        Paragraph::new(Span::styled(format!(" {message}"), style)).style(app.theme.text()),
        cols[0],
    );
    f.render_widget(
        Paragraph::new(Span::styled(hint, app.theme.dim_text()))
            .alignment(Alignment::Right)
            .style(app.theme.text()),
        cols[1],
    );
}
