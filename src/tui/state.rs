use crate::catalog::Catalog;
use crate::config::{CatalogItem, CustomVarDef, EnvProfile, VarKind};
use crate::db;
use crate::envfile::{self, Parsed};
use crate::export::{generate_full_export, OperationMode};
use crate::listfiles;
use crate::tui::buffer::TextBuffer;
use crate::tui::theme::{BathConfig, Theme};
use crate::tui::view::Tab;
use anyhow::Result;
use ratatui::widgets::ListState;
use rusqlite::Connection;

/// Outcome of [`AppState::update_profile`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameOutcome {
    Renamed,
    Unchanged,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved(String),
    Unchanged,
    Invalid { line: usize, message: String },
    Blocked(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptAction {
    Add,
    Rename(usize),
    Duplicate(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmAction {
    DeleteProfile(usize),
    UseProfile(usize),
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterTarget {
    Profiles,
    Known,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Overlay {
    Palette {
        input: String,
        selected: usize,
    },
    Prompt {
        action: PromptAction,
        input: String,
    },
    Confirm {
        message: String,
        action: ConfirmAction,
    },
    Picker {
        input: String,
        selected: usize,
    },
    Filter {
        target: FilterTarget,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub name: String,
    pub label: String,
    pub def: CustomVarDef,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub items: Vec<Suggestion>,
    pub selected: usize,
}

pub const MAX_SUGGESTIONS: usize = 6;

pub fn builtin_defs() -> Vec<CustomVarDef> {
    let lists = [
        ("PATH", ":"),
        ("CPATH", ":"),
        ("C_INCLUDE_PATH", ":"),
        ("CPLUS_INCLUDE_PATH", ":"),
        ("OBJC_INCLUDE_PATH", ":"),
        ("LIBRARY_PATH", ":"),
        ("LD_LIBRARY_PATH", ":"),
        ("LD_RUN_PATH", ":"),
        ("CPPFLAGS", " "),
        ("CFLAGS", " "),
        ("CXXFLAGS", " "),
        ("LDFLAGS", " "),
    ];
    let scalars = [
        "RANLIB",
        "CC",
        "CXX",
        "AR",
        "STRIP",
        "GCC_EXEC_PREFIX",
        "COLLECT_GCC_OPTIONS",
        "LANG",
    ];
    let lists = lists.iter().map(|(name, sep)| CustomVarDef {
        name: name.to_string(),
        kind: VarKind::List,
        separator: sep.to_string(),
    });
    let scalars = scalars.iter().map(|name| CustomVarDef {
        name: name.to_string(),
        kind: VarKind::Scalar,
        separator: String::new(),
    });
    lists.chain(scalars).collect()
}

pub struct AppState {
    pub conn: Connection,
    pub profiles: Vec<EnvProfile>,
    pub active_profile_index: usize,
    pub custom_var_defs: Vec<CustomVarDef>,
    pub var_defs: Vec<CustomVarDef>,
    pub catalog: Catalog,
    pub items: Vec<CatalogItem>,

    pub theme_preset: String,
    pub theme: Theme,
    pub config: BathConfig,

    pub tab: Tab,
    pub env: TextBuffer,
    pub library: TextBuffer,
    pub defs: TextBuffer,
    pub profile_list: ListState,
    pub profiles_filter: String,
    pub known_filter: String,
    pub export_mode: OperationMode,
    pub scroll: u16,

    pub overlay: Option<Overlay>,
    pub completion: Option<Completion>,
    pub discard_armed: bool,
    pub status: String,
}

impl AppState {
    pub fn new() -> Result<Self> {
        let conn = db::establish_connection()?;
        let config = crate::tui::theme::load_config().unwrap_or_default();
        let (catalog, catalog_warning) = Catalog::load();
        let mut app = AppState::open(conn, config, catalog)?;
        app.status = catalog_warning.unwrap_or_default();
        Ok(app)
    }

    pub fn open(conn: Connection, config: BathConfig, catalog: Catalog) -> Result<Self> {
        let default_preset = crate::tui::theme::default_preset();
        let (theme, theme_preset) = match crate::tui::theme::resolve_from_config(&config) {
            Ok(resolved) => resolved,
            Err(_) => (
                crate::tui::theme::resolve_theme(default_preset, None)?,
                default_preset.to_string(),
            ),
        };
        let mut profiles = db::load_all_profiles(&conn)?;
        if profiles.is_empty() {
            let default = EnvProfile::new("default");
            db::save_profile(&conn, &default)?;
            profiles.push(default);
        }
        let mut profile_list = ListState::default();
        profile_list.select(Some(0));
        let mut app = AppState {
            conn,
            profiles,
            active_profile_index: 0,
            custom_var_defs: Vec::new(),
            var_defs: builtin_defs(),
            catalog,
            items: Vec::new(),
            theme_preset,
            theme,
            config,
            tab: Tab::Env,
            env: TextBuffer::default(),
            library: TextBuffer::default(),
            defs: TextBuffer::default(),
            profile_list,
            profiles_filter: String::new(),
            known_filter: String::new(),
            export_mode: OperationMode::Prepend,
            scroll: 0,
            overlay: None,
            completion: None,
            discard_armed: false,
            status: String::new(),
        };
        app.refresh_defs()?;
        app.items = db::load_items(&app.conn)?;
        app.load_env();
        app.load_library();
        app.load_defs();
        Ok(app)
    }

    /// Apply a theme preset. Returns `false` (leaving state, config and the
    /// config file untouched) when the name is not a known preset.
    pub fn set_theme_preset(&mut self, preset: &str, persist: bool) -> Result<bool> {
        let preset = preset.trim();
        if preset.is_empty() || crate::tui::daisyui_themes::get(preset).is_none() {
            return Ok(false);
        }
        self.theme_preset = preset.to_string();
        self.config
            .theme
            .get_or_insert_with(Default::default)
            .preset = Some(self.theme_preset.clone());
        self.theme = crate::tui::theme::resolve_theme(preset, self.config.theme.as_ref())?;
        if persist {
            crate::tui::theme::save_config(&self.config)?;
        }
        Ok(true)
    }

    fn refresh_defs(&mut self) -> Result<()> {
        self.custom_var_defs = db::load_custom_var_defs(&self.conn)?;
        let mut defs = builtin_defs();
        for d in &self.custom_var_defs {
            match defs.iter_mut().find(|o| o.name == d.name) {
                Some(existing) => *existing = d.clone(),
                None => defs.push(d.clone()),
            }
        }
        self.var_defs = defs;
        Ok(())
    }

    pub fn is_builtin(name: &str) -> bool {
        builtin_defs().iter().any(|d| d.name == name)
    }

    pub fn origin(name: &str) -> &'static str {
        if AppState::is_builtin(name) {
            return "builtin";
        }
        "yours"
    }

    /// The definition bath uses for `name`: builtin or yours, then the catalog.
    pub fn resolve(&self, name: &str) -> Option<CustomVarDef> {
        if let Some(d) = self.var_defs.iter().find(|d| d.name == name) {
            return Some(d.clone());
        }
        self.catalog.lookup(name).map(|m| m.def)
    }

    pub fn active_profile(&self) -> &EnvProfile {
        &self.profiles[self.active_profile_index]
    }

    pub fn env_title(&self) -> String {
        format!("{}.env", self.active_profile().name)
    }

    pub fn load_env(&mut self) {
        let lines = envfile::format(&self.active_profile().entries, |n| self.resolve(n));
        self.env.reset(lines);
        self.completion = None;
    }

    pub fn load_library(&mut self) {
        self.library.reset(listfiles::format_library(&self.items));
    }

    pub fn load_defs(&mut self) {
        self.defs
            .reset(listfiles::format_defs(&self.custom_var_defs));
    }

    pub fn parse_env(&self) -> Parsed {
        envfile::parse(self.env.lines(), |n| self.resolve(n))
    }

    pub fn buffer(&self, tab: Tab) -> Option<&TextBuffer> {
        match tab {
            Tab::Env => Some(&self.env),
            Tab::Library => Some(&self.library),
            Tab::Defs => Some(&self.defs),
            _ => None,
        }
    }

    pub fn buffer_mut(&mut self, tab: Tab) -> Option<&mut TextBuffer> {
        match tab {
            Tab::Env => Some(&mut self.env),
            Tab::Library => Some(&mut self.library),
            Tab::Defs => Some(&mut self.defs),
            _ => None,
        }
    }

    pub fn modified_tabs(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.env.is_modified() {
            out.push(self.env_title());
        }
        if self.library.is_modified() {
            out.push("library".to_string());
        }
        if self.defs.is_modified() {
            out.push("defs".to_string());
        }
        out
    }

    pub fn revert(&mut self, tab: Tab) {
        match tab {
            Tab::Env => self.load_env(),
            Tab::Library => self.load_library(),
            Tab::Defs => self.load_defs(),
            _ => {}
        }
    }

    pub fn save(&mut self, tab: Tab) -> Result<SaveOutcome> {
        match tab {
            Tab::Env => self.save_env(),
            Tab::Library => self.save_library(),
            Tab::Defs => self.save_defs(),
            _ => Ok(SaveOutcome::Unchanged),
        }
    }

    pub fn save_env(&mut self) -> Result<SaveOutcome> {
        if !self.env.is_modified() {
            return Ok(SaveOutcome::Unchanged);
        }
        let parsed = self.parse_env();
        if let Some(d) = parsed
            .diagnostics
            .iter()
            .find(|d| d.severity == envfile::Severity::Error)
        {
            return Ok(SaveOutcome::Invalid {
                line: d.line,
                message: d.message.clone(),
            });
        }
        let new_defs: Vec<CustomVarDef> = parsed
            .vars
            .iter()
            .filter(|v| v.spec || !self.var_defs.iter().any(|d| d.name == v.name))
            .filter(|v| v.spec || self.catalog.lookup(&v.name).is_some())
            .filter(|v| !AppState::is_builtin(&v.name))
            .map(|v| v.def.clone())
            .collect();
        for def in &new_defs {
            db::save_custom_var_def(&self.conn, def)?;
        }
        self.refresh_defs()?;
        let entries = envfile::build_entries(&parsed.vars, &self.active_profile().entries);
        let profile = &mut self.profiles[self.active_profile_index];
        profile.entries = entries;
        db::save_profile(&self.conn, profile)?;
        let name = profile.name.clone();
        self.load_env();
        if !self.defs.is_modified() {
            self.load_defs();
        }
        Ok(SaveOutcome::Saved(format!(
            "saved {name}: {} vars",
            parsed.vars.len()
        )))
    }

    pub fn save_library(&mut self) -> Result<SaveOutcome> {
        if !self.library.is_modified() {
            return Ok(SaveOutcome::Unchanged);
        }
        let (lines, diags) = listfiles::parse_library(self.library.lines());
        if let Some(d) = diags.first() {
            return Ok(SaveOutcome::Invalid {
                line: d.line,
                message: d.message.clone(),
            });
        }
        let mut items = listfiles::build_items(&lines, &self.items);
        let kept: Vec<i64> = items.iter().filter_map(|i| i.id).collect();
        for old in &self.items {
            let Some(id) = old.id else { continue };
            if !kept.contains(&id) {
                db::delete_item(&self.conn, id)?;
            }
        }
        for item in &mut items {
            db::save_item(&self.conn, item)?;
        }
        self.items = db::load_items(&self.conn)?;
        self.load_library();
        Ok(SaveOutcome::Saved(format!(
            "saved library: {} values",
            self.items.len()
        )))
    }

    /// The first profile that stores a value for `name`.
    pub fn profile_using(&self, name: &str) -> Option<&str> {
        self.profiles
            .iter()
            .find(|p| p.entries.iter().any(|e| e.var_name() == name))
            .map(|p| p.name.as_str())
    }

    pub fn save_defs(&mut self) -> Result<SaveOutcome> {
        if !self.defs.is_modified() {
            return Ok(SaveOutcome::Unchanged);
        }
        let (defs, diags) = listfiles::parse_defs(self.defs.lines(), AppState::is_builtin);
        if let Some(d) = diags.first() {
            return Ok(SaveOutcome::Invalid {
                line: d.line,
                message: d.message.clone(),
            });
        }
        let removed: Vec<String> = self
            .custom_var_defs
            .iter()
            .filter(|old| !defs.iter().any(|d| d.name == old.name))
            .map(|d| d.name.clone())
            .collect();
        if let Some((name, profile)) = removed
            .iter()
            .find_map(|n| self.profile_using(n).map(|p| (n.clone(), p.to_string())))
        {
            return Ok(SaveOutcome::Blocked(format!(
                "{name} is still used in profile {profile}; remove it there first"
            )));
        }
        for name in &removed {
            db::delete_custom_var_def(&self.conn, name)?;
        }
        for def in &defs {
            db::save_custom_var_def(&self.conn, def)?;
        }
        self.refresh_defs()?;
        self.load_defs();
        if !self.env.is_modified() {
            self.load_env();
        }
        Ok(SaveOutcome::Saved(format!(
            "saved defs: {} yours",
            defs.len()
        )))
    }

    pub fn use_profile(&mut self, index: usize) {
        if index >= self.profiles.len() {
            return;
        }
        self.active_profile_index = index;
        self.load_env();
    }

    /// Indices of profiles shown in the profiles tab (filtered).
    pub fn visible_profiles(&self) -> Vec<usize> {
        let q = self.profiles_filter.to_lowercase();
        (0..self.profiles.len())
            .filter(|i| self.profiles[*i].name.to_lowercase().contains(&q))
            .collect()
    }

    pub fn selected_profile(&self) -> Option<usize> {
        let visible = self.visible_profiles();
        let i = self.profile_list.selected().unwrap_or(0);
        visible.get(i.min(visible.len().saturating_sub(1))).copied()
    }

    /// Add a profile. Returns Ok(false) without touching the DB when the name
    /// is blank or already taken.
    pub fn add_profile(&mut self, profile: EnvProfile) -> Result<bool> {
        if profile.name.trim().is_empty() {
            return Ok(false);
        }
        if self.profiles.iter().any(|p| p.name == profile.name) {
            return Ok(false);
        }
        db::save_profile(&self.conn, &profile)?;
        self.profiles.push(profile);
        Ok(true)
    }

    pub fn duplicate_profile(&mut self, index: usize, name: &str) -> Result<bool> {
        let Some(source) = self.profiles.get(index) else {
            return Ok(false);
        };
        let copy = EnvProfile {
            name: name.trim().to_string(),
            entries: source.entries.clone(),
        };
        self.add_profile(copy)
    }

    /// Delete the profile at `index`. Returns Ok(false) when nothing was
    /// deleted (last remaining profile, or index out of range).
    pub fn delete_profile(&mut self, index: usize) -> Result<bool> {
        if self.profiles.len() <= 1 || index >= self.profiles.len() {
            return Ok(false);
        }
        let active = self.active_profile_index;
        let profile = self.profiles.remove(index);
        db::delete_profile(&self.conn, &profile.name)?;
        self.active_profile_index = match (index < active, active >= self.profiles.len()) {
            (true, _) => active - 1,
            (false, true) => self.profiles.len() - 1,
            (false, false) => active,
        };
        if index == active {
            self.load_env();
        }
        Ok(true)
    }

    /// Rename the profile at `index`, rejecting blank and taken names.
    pub fn update_profile(&mut self, index: usize, new_name: String) -> Result<RenameOutcome> {
        if index >= self.profiles.len() || new_name.trim().is_empty() {
            return Ok(RenameOutcome::Rejected);
        }
        let taken = self
            .profiles
            .iter()
            .enumerate()
            .any(|(i, p)| i != index && p.name == new_name);
        if taken {
            return Ok(RenameOutcome::Rejected);
        }
        let old_name = self.profiles[index].name.clone();
        if old_name == new_name {
            return Ok(RenameOutcome::Unchanged);
        }
        db::rename_profile(&self.conn, &old_name, &new_name)?;
        self.profiles[index].name = new_name;
        Ok(RenameOutcome::Renamed)
    }

    pub fn export_text(&self) -> String {
        generate_full_export(self.active_profile(), self.export_mode)
    }

    /// Export lines removed and added by the unsaved env buffer, when it parses.
    pub fn export_diff(&self) -> Option<(Vec<String>, Vec<String>)> {
        if !self.env.is_modified() {
            return None;
        }
        let parsed = self.parse_env();
        if parsed.has_errors() {
            return None;
        }
        let draft = EnvProfile {
            name: self.active_profile().name.clone(),
            entries: envfile::build_entries(&parsed.vars, &self.active_profile().entries),
        };
        let before = self.export_text();
        let after = generate_full_export(&draft, self.export_mode);
        let before: Vec<String> = before.lines().map(str::to_string).collect();
        let after: Vec<String> = after.lines().map(str::to_string).collect();
        let removed = before
            .iter()
            .filter(|l| !after.contains(l))
            .cloned()
            .collect();
        let added = after
            .iter()
            .filter(|l| !before.contains(l))
            .cloned()
            .collect();
        Some((removed, added))
    }

    pub fn cycle_export_mode(&mut self) {
        self.export_mode = match self.export_mode {
            OperationMode::Prepend => OperationMode::Append,
            OperationMode::Append => OperationMode::Replace,
            OperationMode::Replace => OperationMode::Prepend,
        };
    }

    /// Recompute name completion for the cursor in the env or defs buffer.
    pub fn update_completion(&mut self) {
        self.completion = None;
        let Some(buf) = self.buffer(self.tab) else {
            return;
        };
        if self.tab == Tab::Library {
            return;
        }
        let word = buf.before_cursor();
        let after = &buf.current_line()[word.len()..];
        let at_name = !word.is_empty()
            && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && after.trim().is_empty();
        if !at_name {
            return;
        }
        let items = self.suggestions(word);
        if items.is_empty() {
            return;
        }
        self.completion = Some(Completion { items, selected: 0 });
    }

    pub fn suggestions(&self, word: &str) -> Vec<Suggestion> {
        let q = word.to_lowercase();
        let mut out: Vec<Suggestion> = self
            .var_defs
            .iter()
            .filter(|d| d.name.to_lowercase().starts_with(&q) && d.name != word)
            .map(|d| Suggestion {
                name: d.name.clone(),
                label: describe(d, AppState::origin(&d.name)),
                def: d.clone(),
            })
            .collect();
        let known = self
            .catalog
            .complete(word)
            .into_iter()
            .filter(|v| v.name.to_lowercase().starts_with(&q) && v.name != word)
            .filter(|v| !out.iter().any(|s| s.name == v.name))
            .map(|v| {
                let def = CustomVarDef {
                    name: v.name.clone(),
                    kind: v.kind.clone(),
                    separator: v.separator.clone(),
                };
                Suggestion {
                    name: v.name.clone(),
                    label: describe(&def, &v.group),
                    def,
                }
            })
            .collect::<Vec<_>>();
        out.extend(known);
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out.truncate(MAX_SUGGESTIONS);
        out
    }

    pub fn accept_completion(&mut self) {
        let Some(c) = self.completion.take() else {
            return;
        };
        let Some(s) = c.items.get(c.selected) else {
            return;
        };
        let text = match self.tab {
            Tab::Defs => listfiles::format_defs(std::slice::from_ref(&s.def))
                .pop()
                .unwrap_or_else(|| s.name.clone()),
            _ => format!("{} = ", s.name),
        };
        let Some(buf) = self.buffer_mut(self.tab) else {
            return;
        };
        buf.replace_before_cursor(0, &text);
    }

    /// Indent for a new line after the cursor line in the env buffer: list
    /// vars continue at their value column.
    pub fn env_indent(&self) -> usize {
        let Some(head) = self.env_head() else {
            return 0;
        };
        let head_line = &self.env.lines()[head];
        let envfile::LineKind::Var { name_end, spec, .. } = envfile::classify(head_line) else {
            return 0;
        };
        let kind = match spec {
            Some((start, end)) => envfile::parse_spec(&head_line[start..end])
                .ok()
                .map(|(kind, _)| kind),
            None => self.resolve(&head_line[..name_end]).map(|d| d.kind),
        };
        if kind != Some(VarKind::List) {
            return 0;
        }
        let line = self.env.current_line();
        match envfile::classify(line) {
            envfile::LineKind::Continuation { indent } => line[..indent].chars().count(),
            envfile::LineKind::Var {
                equals: Some(eq), ..
            } => {
                let rest = &line[eq + 1..];
                let pad = rest.len() - rest.trim_start().len();
                line[..eq + 1 + pad].chars().count() + usize::from(pad == 0)
            }
            _ => 0,
        }
    }

    /// Library values matching the picker filter.
    pub fn picker_items(&self, filter: &str) -> Vec<&CatalogItem> {
        let q = filter.to_lowercase();
        self.items
            .iter()
            .filter(|i| {
                i.value.to_lowercase().contains(&q)
                    || i.tags.iter().any(|t| t.to_lowercase().contains(&q))
            })
            .collect()
    }

    /// Profiles and vars that use `value`, e.g. `work (PATH)`.
    pub fn value_users(&self, value: &str) -> Vec<String> {
        self.profiles
            .iter()
            .flat_map(|p| {
                envfile::group_entries(&p.entries)
                    .into_iter()
                    .filter(|(_, list)| list.iter().any(|e| envfile::entry_value(e) == value))
                    .map(|(var, _)| format!("{} ({var})", p.name))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Row of the var line that the cursor line belongs to.
    fn env_head(&self) -> Option<usize> {
        let lines = self.env.lines();
        (0..=self.env.row).rev().find(|i| {
            !matches!(
                envfile::classify(&lines[*i]),
                envfile::LineKind::Continuation { .. }
            )
        })
    }

    /// The var whose line or continuation lines hold the cursor.
    pub fn env_var_at_cursor(&self) -> Option<String> {
        let line = &self.env.lines()[self.env_head()?];
        match envfile::classify(line) {
            envfile::LineKind::Var { name_end, .. } => Some(line[..name_end].to_string()),
            _ => None,
        }
    }

    /// Remove `var` and its continuation lines from the env buffer.
    pub fn remove_env_var(&mut self, var: &str) -> bool {
        let parsed = self.parse_env();
        let Some(pos) = parsed.vars.iter().position(|v| v.name == var) else {
            return false;
        };
        let start = parsed.vars[pos].line;
        let lines = self.env.lines();
        let end = (start + 1..lines.len())
            .find(|i| {
                !matches!(
                    envfile::classify(&lines[*i]),
                    envfile::LineKind::Continuation { .. }
                )
            })
            .unwrap_or(lines.len());
        self.env.delete_lines(start, end);
        true
    }
}

fn describe(def: &CustomVarDef, origin: &str) -> String {
    let kind = match def.kind {
        VarKind::Scalar => "value".to_string(),
        VarKind::List => format!("list {}", envfile::quote(&def.separator)),
    };
    format!("{kind:<10} {origin}")
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::config::Entry;

    pub fn test_app(names: &[&str]) -> AppState {
        let conn = Connection::open_in_memory().unwrap();
        db::initialize_db(&conn).unwrap();
        for name in names {
            db::save_profile(&conn, &EnvProfile::new(name)).unwrap();
        }
        let mut app = AppState::open(conn, BathConfig::default(), Catalog::builtin()).unwrap();
        if names.is_empty() {
            let p = app.profiles.remove(0);
            db::delete_profile(&app.conn, &p.name).unwrap();
        }
        app.profiles.sort_by_key(|p| {
            names
                .iter()
                .position(|n| *n == p.name)
                .unwrap_or(usize::MAX)
        });
        app
    }

    fn profile_count(app: &AppState) -> i64 {
        app.conn
            .query_row("SELECT COUNT(*) FROM profiles", [], |row| row.get(0))
            .unwrap()
    }

    fn type_text(app: &mut AppState, text: &str) {
        app.env.insert_str(text);
    }

    #[test]
    fn env_save_stores_entries_and_catalog_defs() -> Result<()> {
        let mut app = test_app(&["work"]);
        type_text(
            &mut app,
            "PATH = /a:/b\nGOPATH = /go\nPGHOST = localhost\nX [list ','] = a,b",
        );
        assert!(matches!(app.save_env()?, SaveOutcome::Saved(_)));
        let saved = db::load_profile(&app.conn, "work")?;
        assert_eq!(saved.entries.len(), 6);
        let defs = db::load_custom_var_defs(&app.conn)?;
        let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, vec!["GOPATH", "PGHOST", "X"]);
        assert!(!app.env.lines().iter().any(|l| l.contains('[')));
        assert!(!app.env.is_modified());
        Ok(())
    }

    #[test]
    fn env_save_with_error_reports_line_and_keeps_db() -> Result<()> {
        let mut app = test_app(&["work"]);
        type_text(&mut app, "PATH = /a\nPGP");
        let out = app.save_env()?;
        assert!(matches!(out, SaveOutcome::Invalid { line: 1, .. }));
        assert!(db::load_profile(&app.conn, "work")?.entries.is_empty());
        Ok(())
    }

    #[test]
    fn library_save_adds_and_deletes_items() -> Result<()> {
        let mut app = test_app(&["work"]);
        app.library.insert_str("/opt/llvm/bin  # llvm\n-g");
        app.save_library()?;
        assert_eq!(app.items.len(), 2);
        app.library.goto(1);
        app.library.delete_line();
        app.save_library()?;
        let items = db::load_items(&app.conn)?;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].tags, vec!["llvm".to_string()]);
        Ok(())
    }

    #[test]
    fn defs_save_blocks_deleting_a_def_in_use() -> Result<()> {
        let mut app = test_app(&["work"]);
        app.defs.insert_str("ACME  list  ','");
        app.save_defs()?;
        app.env.insert_str("ACME = a,b");
        app.save_env()?;
        app.defs.goto(0);
        app.defs.delete_line();
        let out = app.save_defs()?;
        assert!(matches!(out, SaveOutcome::Blocked(m) if m.contains("work")));
        assert_eq!(db::load_custom_var_defs(&app.conn)?.len(), 1);
        Ok(())
    }

    #[test]
    fn defs_save_rejects_builtin_names() -> Result<()> {
        let mut app = test_app(&["work"]);
        app.defs.insert_str("PATH  list  ':'");
        assert!(matches!(
            app.save_defs()?,
            SaveOutcome::Invalid { line: 0, .. }
        ));
        Ok(())
    }

    #[test]
    fn completion_offers_catalog_names_at_line_start_only() {
        let mut app = test_app(&["work"]);
        app.env.insert_str("PGHO");
        app.update_completion();
        let names: Vec<String> = app
            .completion
            .as_ref()
            .map(|c| c.items.iter().map(|s| s.name.clone()).collect())
            .unwrap_or_default();
        assert!(names.contains(&"PGHOST".to_string()));
        app.accept_completion();
        assert_eq!(app.env.current_line(), "PGHOST = ");
        app.env.insert_str("PG");
        app.update_completion();
        assert!(app.completion.is_none());
    }

    #[test]
    fn env_indent_continues_lists_only() {
        let mut app = test_app(&["work"]);
        app.env.insert_str("PATH = /a");
        assert_eq!(app.env_indent(), 7);
        app.env.newline(7);
        app.env.insert_str("/b");
        assert_eq!(app.env_indent(), 7);
        app.env.newline(0);
        app.env.insert_str("PGHOST = x");
        assert_eq!(app.env_indent(), 0);
    }

    #[test]
    fn env_indent_handles_empty_and_multibyte_values() {
        let mut app = test_app(&["work"]);
        app.env.insert_str("PATH = /a\nLDFLAGS =");
        assert_eq!(app.env_indent(), 10);
        app.env.insert_str("\nCC =");
        assert_eq!(app.env_indent(), 0);
        app.env.insert_str("\nPATH=ö");
        assert_eq!(app.env_indent(), 6);
        app.env.insert_str("\nNEW [list ','] =");
        assert_eq!(app.env_indent(), 17);
    }

    #[test]
    fn remove_env_var_drops_continuations() {
        let mut app = test_app(&["work"]);
        app.env.insert_str("PATH = /a\n  /b\nCC = clang");
        assert!(app.remove_env_var("PATH"));
        assert_eq!(app.env.lines(), &["CC = clang"]);
        assert!(!app.remove_env_var("NOPE"));
    }

    #[test]
    fn export_diff_shows_unsaved_changes() -> Result<()> {
        let mut app = test_app(&["work"]);
        app.env.insert_str("CC = clang");
        app.save_env()?;
        app.env.goto(0);
        app.env.end();
        app.env.insert_str("-18");
        let (removed, added) = app.export_diff().unwrap_or_default();
        assert_eq!(
            removed,
            vec!["export CC=\"clang${CC:+ }${CC}\";".to_string()]
        );
        assert_eq!(
            added,
            vec!["export CC=\"clang-18${CC:+ }${CC}\";".to_string()]
        );
        Ok(())
    }

    #[test]
    fn duplicate_profile_copies_entries() -> Result<()> {
        let mut app = test_app(&["work"]);
        app.profiles[0].entries.push(Entry::CC("clang".into()));
        db::save_profile(&app.conn, &app.profiles[0])?;
        assert!(app.duplicate_profile(0, "work-copy")?);
        assert!(!app.duplicate_profile(0, "work-copy")?);
        assert_eq!(db::load_profile(&app.conn, "work-copy")?.entries.len(), 1);
        Ok(())
    }

    #[test]
    fn use_profile_reloads_env_buffer() -> Result<()> {
        let mut app = test_app(&["a", "b"]);
        app.profiles[1].entries.push(Entry::CC("clang".into()));
        app.use_profile(1);
        assert_eq!(app.env_title(), "b.env");
        assert!(app.env.lines()[0].starts_with("CC"));
        Ok(())
    }

    #[test]
    fn set_theme_preset_rejects_unknown_preset_without_staging_config() -> Result<()> {
        let mut app = test_app(&["default"]);
        let before = app.theme_preset.clone();
        let applied = app.set_theme_preset("doesnotexist", false)?;
        assert!(!applied);
        assert_eq!(app.theme_preset, before);
        assert!(app
            .config
            .theme
            .as_ref()
            .and_then(|t| t.preset.as_deref())
            .is_none());
        Ok(())
    }

    #[test]
    fn set_theme_preset_applies_known_preset_and_stages_config() -> Result<()> {
        let mut app = test_app(&["default"]);
        assert!(app.set_theme_preset("nord", false)?);
        assert_eq!(app.theme_preset, "nord");
        assert_eq!(
            app.config.theme.as_ref().and_then(|t| t.preset.as_deref()),
            Some("nord")
        );
        Ok(())
    }

    #[test]
    fn add_profile_with_duplicate_name_is_rejected_and_preserves_db() -> Result<()> {
        let mut app = test_app(&[]);
        let mut work = EnvProfile::new("work");
        work.entries.push(Entry::CFlag("-O2".to_string()));
        db::save_profile(&app.conn, &work)?;
        app.profiles.push(work);
        assert!(!app.add_profile(EnvProfile::new("work"))?);
        assert_eq!(app.profiles.len(), 1);
        assert_eq!(db::load_profile(&app.conn, "work")?.entries.len(), 1);
        assert_eq!(profile_count(&app), 1);
        Ok(())
    }

    #[test]
    fn add_profile_rejects_blank_name() -> Result<()> {
        let mut app = test_app(&["default"]);
        assert!(!app.add_profile(EnvProfile::new("   "))?);
        assert_eq!(app.profiles.len(), 1);
        assert_eq!(profile_count(&app), 1);
        Ok(())
    }

    #[test]
    fn delete_profile_below_active_shifts_active_index_down() -> Result<()> {
        let mut app = test_app(&["a", "b", "c"]);
        app.active_profile_index = 1;
        app.delete_profile(0)?;
        assert_eq!(app.profiles.len(), 2);
        assert_eq!(app.active_profile_index, 0);
        assert_eq!(app.profiles[app.active_profile_index].name, "b");
        Ok(())
    }

    #[test]
    fn delete_profile_of_active_lands_on_next_profile() -> Result<()> {
        let mut app = test_app(&["a", "b", "c"]);
        app.active_profile_index = 1;
        app.delete_profile(1)?;
        assert_eq!(app.active_profile_index, 1);
        assert_eq!(app.profiles[app.active_profile_index].name, "c");
        Ok(())
    }

    #[test]
    fn delete_profile_of_active_at_end_clamps_to_last() -> Result<()> {
        let mut app = test_app(&["a", "b", "c"]);
        app.active_profile_index = 2;
        app.delete_profile(2)?;
        assert_eq!(app.active_profile_index, 1);
        assert_eq!(app.profiles[app.active_profile_index].name, "b");
        Ok(())
    }

    #[test]
    fn delete_profile_above_active_leaves_active_alone() -> Result<()> {
        let mut app = test_app(&["a", "b", "c"]);
        app.delete_profile(2)?;
        assert_eq!(app.active_profile_index, 0);
        assert_eq!(app.profiles[app.active_profile_index].name, "a");
        Ok(())
    }

    #[test]
    fn update_profile_to_existing_name_is_rejected_without_error() -> Result<()> {
        let mut app = test_app(&["a", "b"]);
        assert_eq!(
            app.update_profile(0, "b".to_string())?,
            RenameOutcome::Rejected
        );
        assert_eq!(app.profiles[0].name, "a");
        assert_eq!(profile_count(&app), 2);
        assert!(db::load_profile(&app.conn, "a").is_ok());
        assert!(db::load_profile(&app.conn, "b").is_ok());
        Ok(())
    }

    #[test]
    fn update_profile_same_name_is_not_reported_as_a_rename() -> Result<()> {
        let mut app = test_app(&["a", "b"]);
        assert_eq!(
            app.update_profile(0, "a".to_string())?,
            RenameOutcome::Unchanged
        );
        assert_eq!(profile_count(&app), 2);
        Ok(())
    }

    #[test]
    fn update_profile_reports_a_real_rename_as_renamed() -> Result<()> {
        let mut app = test_app(&["a", "b"]);
        assert_eq!(
            app.update_profile(0, "c".to_string())?,
            RenameOutcome::Renamed
        );
        assert_eq!(app.profiles[0].name, "c");
        assert!(db::load_profile(&app.conn, "c").is_ok());
        assert!(db::load_profile(&app.conn, "a").is_err());
        Ok(())
    }

    #[test]
    fn update_profile_rejects_blank_name() -> Result<()> {
        let mut app = test_app(&["a", "b"]);
        assert_eq!(
            app.update_profile(0, "   ".to_string())?,
            RenameOutcome::Rejected
        );
        assert_eq!(app.profiles[0].name, "a");
        Ok(())
    }

    #[test]
    fn delete_profile_signals_whether_it_deleted() -> Result<()> {
        let mut app = test_app(&["a", "b"]);
        assert!(app.delete_profile(1)?);
        assert!(!app.delete_profile(0)?);
        assert!(!app.delete_profile(5)?);
        Ok(())
    }

    #[test]
    fn delete_profile_does_not_remove_last_profile() -> Result<()> {
        let mut app = test_app(&["default"]);
        app.delete_profile(0)?;
        assert_eq!(app.profiles.len(), 1);
        assert_eq!(profile_count(&app), 1);
        Ok(())
    }
}
