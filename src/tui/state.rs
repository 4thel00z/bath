use crate::catalog;
use crate::catalog::Catalog;
use crate::config::{CatalogItem, CustomVarDef, EnvProfile, VarKind};
use crate::db;
use crate::envfile::{self, Parsed};
use crate::export::{generate_export, OperationMode};
use crate::history::{self, Change};
use crate::listfiles;
use crate::secrets::{self, Secrets};
use crate::tui::buffer::TextBuffer;
use crate::tui::draft::{DefDraft, DefField, DefsFocus};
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
    AddItem,
    EditItem(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmAction {
    DeleteProfile(usize),
    DeleteItem(usize),
    DeleteDef(usize),
    UseProfile(usize),
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterTarget {
    Profiles,
    Library,
    Defs,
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
    pub profile_list: ListState,
    pub library_list: ListState,
    pub defs_list: ListState,
    pub profiles_filter: String,
    pub library_filter: String,
    pub defs_filter: String,
    pub defs_focus: DefsFocus,
    pub draft: Option<DefDraft>,
    pub history: Vec<Change>,
    pub history_list: ListState,
    pub pending_undo: Option<Change>,
    pub export_mode: OperationMode,
    pub scroll: u16,
    /// Decrypted secrets of the named profile while they are shown.
    pub revealed: Option<(String, Secrets)>,
    /// Repaint the whole screen next frame; age plugins may print over it.
    pub redraw: bool,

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
            profile_list: first_row(),
            library_list: first_row(),
            defs_list: first_row(),
            profiles_filter: String::new(),
            library_filter: String::new(),
            defs_filter: String::new(),
            defs_focus: DefsFocus::List,
            draft: None,
            history: Vec::new(),
            history_list: first_row(),
            pending_undo: None,
            export_mode: OperationMode::Prepend,
            scroll: 0,
            revealed: None,
            redraw: false,
            overlay: None,
            completion: None,
            discard_armed: false,
            status: String::new(),
        };
        app.refresh_defs()?;
        app.items = db::load_items(&app.conn)?;
        app.history = db::load_history(&app.conn)?;
        app.load_env();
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
        let name = &self.active_profile().name;
        if self.revealed.as_ref().is_some_and(|(p, _)| p != name) {
            self.revealed = None;
        }
        let secrets = self.revealed_secrets();
        let lines = envfile::format_revealed(&self.active_profile().entries, &secrets, |n| {
            self.resolve(n)
        });
        self.env.reset(lines);
        self.completion = None;
    }

    /// The shown secrets of the active profile; empty while they are hidden.
    pub fn revealed_secrets(&self) -> Secrets {
        self.revealed
            .as_ref()
            .filter(|(p, _)| *p == self.active_profile().name)
            .map(|(_, s)| s.clone())
            .unwrap_or_default()
    }

    fn encryption(&self) -> Result<Box<dyn crate::encryption::Backend>> {
        crate::encryption::require(self.config.encryption.as_ref())
    }

    /// Show or hide the active profile's secrets; decrypting asks the backend (Touch ID).
    pub fn toggle_secrets(&mut self) -> String {
        let profile = self.active_profile().clone();
        if self.env.is_modified() {
            return "save or discard your changes first (Ctrl+S / Esc Esc)".to_string();
        }
        if self.revealed.take().is_some() {
            self.load_env();
            return "secrets hidden".to_string();
        }
        let count = secrets::secret_names(&profile).len();
        if count == 0 {
            return format!("{} has no secrets", profile.name);
        }
        self.redraw = true;
        let secrets = match secrets::unlocked(&self.conn, &profile, || self.encryption()) {
            Ok(secrets) => secrets,
            Err(e) => return format!("could not decrypt: {e:#}"),
        };
        self.revealed = Some((profile.name.clone(), secrets));
        self.load_env();
        format!("{count} secrets shown")
    }

    /// Store the profile with its edited secrets encrypted again.
    fn save_with_secrets(&mut self, profile: EnvProfile, changed: Secrets) -> Result<()> {
        let backend = self.encryption()?;
        self.redraw = true;
        let mut stored = match &self.revealed {
            Some((name, shown)) if *name == profile.name => shown.clone(),
            _ => secrets::load(&self.conn, &profile.name, backend.as_ref())?,
        };
        stored.extend(changed);
        secrets::prune(&mut stored, &profile);
        let ciphertext = secrets::seal(backend.as_ref(), &stored)?;
        let tx = self.conn.unchecked_transaction()?;
        db::save_profile(&tx, &profile)?;
        db::save_secrets(&tx, &profile.name, &ciphertext)?;
        tx.commit()?;
        if self.revealed.is_some() {
            self.revealed = Some((profile.name.clone(), stored));
        }
        self.profiles[self.active_profile_index] = profile;
        Ok(())
    }

    /// Entries of the env buffer, with former secrets kept secret, and their edited values.
    fn env_entries(&self, parsed: &Parsed) -> (Vec<crate::config::Entry>, Secrets) {
        let profile = self.active_profile();
        let entries = envfile::build_entries(&parsed.vars, &profile.entries);
        let (entries, values) = envfile::keep_secrets(entries, &secrets::secret_names(profile));
        let shown = self.revealed_secrets();
        let changed = values
            .into_iter()
            .filter(|(k, v)| shown.get(k) != Some(v))
            .collect();
        (entries, changed)
    }

    pub fn parse_env(&self) -> Parsed {
        envfile::parse(self.env.lines(), |n| self.resolve(n))
    }

    pub fn buffer(&self, tab: Tab) -> Option<&TextBuffer> {
        if tab != Tab::Env {
            return None;
        }
        Some(&self.env)
    }

    pub fn buffer_mut(&mut self, tab: Tab) -> Option<&mut TextBuffer> {
        if tab != Tab::Env {
            return None;
        }
        Some(&mut self.env)
    }

    pub fn modified_tabs(&self) -> Vec<String> {
        let env = self.env.is_modified().then(|| self.env_title());
        let draft = self.draft_modified().then(|| "the def draft".to_string());
        env.into_iter().chain(draft).collect()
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
            .filter(|v| !self.custom_var_defs.iter().any(|d| d.name == v.name))
            .map(|v| v.def.clone())
            .collect();
        for def in &new_defs {
            db::save_custom_var_def(&self.conn, def)?;
        }
        self.refresh_defs()?;
        let (entries, changed) = self.env_entries(&parsed);
        let name = self.active_profile().name.clone();
        let profile = EnvProfile {
            name: name.clone(),
            entries,
        };
        if !changed.is_empty() {
            if let Err(e) = self.save_with_secrets(profile, changed) {
                return Ok(SaveOutcome::Blocked(format!(
                    "not saved, could not encrypt: {e:#}"
                )));
            }
            self.load_env();
            return Ok(SaveOutcome::Saved(format!(
                "saved {name}: {} vars",
                parsed.vars.len()
            )));
        }
        db::save_profile(&self.conn, &profile)?;
        if secrets::secret_names(&profile).is_empty() {
            db::delete_secrets(&self.conn, &name)?;
        }
        self.profiles[self.active_profile_index] = profile;
        self.load_env();
        Ok(SaveOutcome::Saved(format!(
            "saved {name}: {} vars",
            parsed.vars.len()
        )))
    }

    /// Library items shown in the library tab (filtered by value or tag).
    pub fn visible_items(&self) -> Vec<usize> {
        let q = self.library_filter.to_lowercase();
        (0..self.items.len())
            .filter(|i| {
                let item = &self.items[*i];
                item.value.to_lowercase().contains(&q)
                    || item.tags.iter().any(|t| t.to_lowercase().contains(&q))
            })
            .collect()
    }

    pub fn selected_item(&self) -> Option<usize> {
        selected(&self.visible_items(), &self.library_list)
    }

    /// Add a library value (`index` None) or replace the one at `index`,
    /// from a `value  # tag, tag` line.
    pub fn save_item(&mut self, index: Option<usize>, line: &str) -> Result<SaveOutcome> {
        let parsed = listfiles::split_tags(line);
        if parsed.value.is_empty() {
            return Ok(invalid("a library value cannot be empty"));
        }
        let taken = self
            .items
            .iter()
            .enumerate()
            .any(|(i, item)| Some(i) != index && item.value == parsed.value);
        if taken {
            return Ok(invalid(&format!(
                "{} is already in the library",
                parsed.value
            )));
        }
        let existing = index.and_then(|i| self.items.get(i)).cloned();
        let mut item =
            listfiles::build_items(std::slice::from_ref(&parsed), existing.as_slice()).remove(0);
        if let Some(old) = existing {
            item = CatalogItem {
                value: parsed.value.clone(),
                tags: parsed.tags.clone(),
                ..old
            };
        }
        db::save_item(&self.conn, &mut item)?;
        self.items = db::load_items(&self.conn)?;
        self.library_filter.clear();
        let row = self.items.iter().position(|i| i.value == parsed.value);
        self.library_list.select(row);
        Ok(SaveOutcome::Saved(format!("saved {}", parsed.value)))
    }

    pub fn delete_item(&mut self, index: usize) -> Result<Option<String>> {
        let Some(item) = self.items.get(index).cloned() else {
            return Ok(None);
        };
        if let Some(id) = item.id {
            db::delete_item(&self.conn, id)?;
        }
        self.items = db::load_items(&self.conn)?;
        let len = self.visible_items().len();
        clamp_selection(&mut self.library_list, len);
        Ok(Some(item.value))
    }

    /// The first profile that stores a value for `name`.
    pub fn profile_using(&self, name: &str) -> Option<&str> {
        self.profiles
            .iter()
            .find(|p| p.entries.iter().any(|e| e.var_name() == name))
            .map(|p| p.name.as_str())
    }

    /// Your definitions shown in the defs tab (filtered by name).
    pub fn visible_defs(&self) -> Vec<usize> {
        let q = self.defs_filter.to_lowercase();
        (0..self.custom_var_defs.len())
            .filter(|i| self.custom_var_defs[*i].name.to_lowercase().contains(&q))
            .collect()
    }

    pub fn selected_def(&self) -> Option<usize> {
        selected(&self.visible_defs(), &self.defs_list)
    }

    fn blocked_by_use(&self, name: &str) -> Option<SaveOutcome> {
        let profile = self.profile_using(name)?;
        Some(SaveOutcome::Blocked(format!(
            "{name} is still used in profile {profile}; remove it there first"
        )))
    }

    /// Open the pane on a new def (`edit` false) or the selected one.
    pub fn start_draft(&mut self, edit: bool) {
        self.pending_undo = None;
        self.defs_focus = DefsFocus::Draft;
        let Some(index) = self.selected_def().filter(|_| edit) else {
            self.draft = Some(DefDraft::new());
            return;
        };
        self.draft = Some(DefDraft::edit(&self.custom_var_defs[index]));
    }

    pub fn discard_draft(&mut self) {
        self.draft = None;
        self.defs_focus = DefsFocus::List;
    }

    pub fn draft_modified(&self) -> bool {
        self.draft.as_ref().is_some_and(|d| d.is_modified())
    }

    /// What applying the draft would change, when it changes anything.
    pub fn draft_change(&self) -> Option<Change> {
        let draft = self.draft.as_ref().filter(|d| d.is_modified())?;
        Some(Change::plan(
            draft.original.clone(),
            Some(draft.def()),
            &self.profiles,
            history::now(),
        ))
    }

    /// Catalog and known names starting with the draft name, for a new def.
    pub fn draft_suggestions(&self) -> Vec<Suggestion> {
        let Some(draft) = self.draft.as_ref() else {
            return Vec::new();
        };
        if draft.original.is_some() || draft.field != DefField::Name || draft.name.is_empty() {
            return Vec::new();
        }
        self.suggestions(&draft.name)
            .into_iter()
            .filter(|s| !AppState::is_builtin(&s.name))
            .filter(|s| !self.custom_var_defs.iter().any(|d| d.name == s.name))
            .collect()
    }

    pub fn accept_draft_suggestion(&mut self) -> bool {
        let Some(s) = self.draft_suggestions().into_iter().next() else {
            return false;
        };
        let Some(draft) = self.draft.as_mut() else {
            return false;
        };
        draft.fill(&s.def);
        true
    }

    pub fn apply_draft(&mut self) -> Result<SaveOutcome> {
        let Some(change) = self.draft_change() else {
            return Ok(SaveOutcome::Unchanged);
        };
        let outcome = self.apply_change(change)?;
        if !matches!(outcome, SaveOutcome::Saved(_)) {
            return Ok(outcome);
        }
        self.discard_draft();
        Ok(outcome)
    }

    pub fn delete_def(&mut self, index: usize) -> Result<SaveOutcome> {
        let Some(def) = self.custom_var_defs.get(index).cloned() else {
            return Ok(SaveOutcome::Unchanged);
        };
        let change = Change::plan(Some(def), None, &self.profiles, history::now());
        self.apply_change(change)
    }

    pub fn check_change(&self, change: &Change) -> Option<SaveOutcome> {
        let name = change
            .before
            .as_ref()
            .or(change.after.as_ref())?
            .name
            .clone();
        let current = self.custom_var_defs.iter().find(|d| d.name == name);
        if change.before.is_some() && current != change.before.as_ref() {
            return Some(invalid(&format!(
                "{name} changed since; undo the newer change first"
            )));
        }
        let active = &self.active_profile().name;
        if self.env.is_modified() && change.profiles.iter().any(|c| &c.profile == active) {
            return Some(invalid(&format!(
                "save or discard {} first",
                self.env_title()
            )));
        }
        let Some(after) = &change.after else {
            return self.blocked_by_use(&name);
        };
        if after.name.is_empty() {
            return Some(invalid("a def needs a name"));
        }
        if !catalog::is_var_name(&after.name) {
            return Some(invalid(&format!("{} is not a variable name", after.name)));
        }
        if AppState::is_builtin(&after.name) {
            return Some(invalid(&format!(
                "{} is built in and cannot be redefined",
                after.name
            )));
        }
        if after.kind == VarKind::List && after.separator.is_empty() {
            return Some(invalid("a list needs a separator"));
        }
        if change.before.as_ref().is_some_and(|b| b.name == after.name) {
            return None;
        }
        if self.custom_var_defs.iter().any(|d| d.name == after.name) {
            return Some(invalid(&format!("{} is already defined", after.name)));
        }
        let before = change.before.as_ref()?;
        self.blocked_by_use(&before.name)
    }

    /// Save a def change, rewrite the entries of the profiles it lists and record
    /// it in history. Profiles edited since the change was planned are skipped.
    pub fn apply_change(&mut self, mut change: Change) -> Result<SaveOutcome> {
        if let Some(refused) = self.check_change(&change) {
            return Ok(refused);
        }
        let skipped = change.stale(&self.profiles);
        change.profiles.retain(|c| !skipped.contains(&c.profile));
        let name = change.name().to_string();
        let updated: Vec<EnvProfile> = change
            .profiles
            .iter()
            .filter_map(|c| {
                let profile = self.profiles.iter().find(|p| p.name == c.profile)?;
                Some(EnvProfile {
                    name: profile.name.clone(),
                    entries: history::replace_var(&profile.entries, &name, &c.after),
                })
            })
            .collect();
        let tx = self.conn.unchecked_transaction()?;
        let removed = change
            .before
            .as_ref()
            .filter(|b| change.after.as_ref().is_none_or(|a| a.name != b.name));
        if let Some(before) = removed {
            db::delete_custom_var_def(&tx, &before.name)?;
        }
        if let Some(after) = &change.after {
            db::save_custom_var_def(&tx, after)?;
        }
        for profile in &updated {
            db::save_profile(&tx, profile)?;
        }
        db::save_change(&tx, &mut change)?;
        tx.commit()?;
        for profile in updated {
            let Some(slot) = self.profiles.iter_mut().find(|p| p.name == profile.name) else {
                continue;
            };
            *slot = profile;
        }
        self.after_defs_change()?;
        self.defs_filter.clear();
        let row = self
            .custom_var_defs
            .iter()
            .position(|d| d.name == change.name());
        self.defs_list.select(row.or(Some(0)));
        let len = self.visible_defs().len();
        clamp_selection(&mut self.defs_list, len);
        let message = applied_message(&change, &skipped);
        self.history.insert(0, change);
        self.history_list.select(Some(0));
        Ok(SaveOutcome::Saved(message))
    }

    pub fn selected_change(&self) -> Option<&Change> {
        let row = self.history_list.selected().unwrap_or(0);
        self.history.get(row)
    }

    pub fn show_history(&mut self, undo: bool) {
        self.draft = None;
        self.defs_focus = DefsFocus::History;
        if undo {
            self.history_list.select(Some(0));
        }
        self.pending_undo = None;
        if !undo {
            return;
        }
        self.preview_undo();
    }

    /// Plan the undo of the selected history entry; Enter applies it.
    pub fn preview_undo(&mut self) {
        self.pending_undo = self.selected_change().map(|c| c.reverse(history::now()));
    }

    pub fn apply_undo(&mut self) -> Result<SaveOutcome> {
        let Some(undo) = self.pending_undo.take() else {
            return Ok(SaveOutcome::Unchanged);
        };
        self.apply_change(undo)
    }

    fn after_defs_change(&mut self) -> Result<()> {
        self.refresh_defs()?;
        if !self.env.is_modified() {
            self.load_env();
        }
        Ok(())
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
        selected(&self.visible_profiles(), &self.profile_list)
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
        let source_name = source.name.clone();
        let copy = EnvProfile {
            name: name.trim().to_string(),
            entries: source.entries.clone(),
        };
        let copy_name = copy.name.clone();
        if !self.add_profile(copy)? {
            return Ok(false);
        }
        db::copy_secrets(&self.conn, &source_name, &copy_name)?;
        Ok(true)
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
        generate_export(
            self.active_profile(),
            &self.revealed_secrets(),
            self.export_mode,
        )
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
        let (entries, changed) = self.env_entries(&parsed);
        let draft = EnvProfile {
            name: self.active_profile().name.clone(),
            entries,
        };
        let mut shown = self.revealed_secrets();
        shown.extend(changed);
        let before = self.export_text();
        let after = generate_export(&draft, &shown, self.export_mode);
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

    /// Recompute name completion for the cursor in the env buffer.
    pub fn update_completion(&mut self) {
        self.completion = None;
        let Some(buf) = self.buffer(self.tab) else {
            return;
        };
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
        let text = format!("{} = ", s.name);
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

fn first_row() -> ListState {
    let mut list = ListState::default();
    list.select(Some(0));
    list
}

/// The index behind the selected row of a filtered list.
fn selected(visible: &[usize], list: &ListState) -> Option<usize> {
    let row = list.selected().unwrap_or(0);
    visible
        .get(row.min(visible.len().saturating_sub(1)))
        .copied()
}

fn clamp_selection(list: &mut ListState, len: usize) {
    let row = list.selected().unwrap_or(0).min(len.saturating_sub(1));
    list.select(Some(row));
}

fn invalid(message: &str) -> SaveOutcome {
    SaveOutcome::Invalid {
        line: 0,
        message: message.to_string(),
    }
}

fn describe(def: &CustomVarDef, origin: &str) -> String {
    format!("{:<10} {origin}", envfile::kind_label(def))
}

fn applied_message(change: &Change, skipped: &[String]) -> String {
    let mut parts = vec![change.summary()];
    if !change.profiles.is_empty() {
        parts.push(format!("rewrote {} profiles", change.profiles.len()));
    }
    if !skipped.is_empty() {
        parts.push(format!("skipped {} (edited since)", skipped.join(", ")));
    }
    parts.push("u undo".to_string());
    parts.join(" · ")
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
    fn env_save_keeps_secret_entries_shown_masked() -> Result<()> {
        let mut app = test_app(&["work"]);
        let secret = Entry::Secret {
            name: "TOKEN".into(),
        };
        app.profiles[0].entries = vec![secret.clone()];
        db::save_profile(&app.conn, &app.profiles[0])?;
        app.load_env();
        assert!(app.env.lines()[0].ends_with(crate::config::SECRET_MASK));
        type_text(&mut app, "REGION = eu\n");
        assert!(matches!(app.save_env()?, SaveOutcome::Saved(_)));
        let saved = db::load_profile(&app.conn, "work")?;
        assert_eq!(saved.entries.len(), 2);
        assert_eq!(saved.entries[1], secret);
        Ok(())
    }

    fn secret_app(names: &[&str], dir: &str) -> Result<AppState> {
        let mut app = test_app(names);
        let section =
            crate::encryption::tests::x25519_section(&crate::encryption::tests::temp_dir(dir)?)?;
        app.config.encryption = Some(section);
        app.profiles[0].entries = vec![
            Entry::CustomScalar {
                name: "REGION".into(),
                value: "eu".into(),
            },
            Entry::Secret {
                name: "TOKEN".into(),
            },
            Entry::Secret {
                name: "OTHER".into(),
            },
        ];
        db::save_profile(&app.conn, &app.profiles[0])?;
        let stored = Secrets::from([
            ("TOKEN".to_string(), "old".to_string()),
            ("OTHER".to_string(), "keep".to_string()),
        ]);
        let ciphertext = secrets::seal(app.encryption()?.as_ref(), &stored)?;
        db::save_secrets(&app.conn, names[0], &ciphertext)?;
        app.load_env();
        Ok(app)
    }

    fn stored_secrets(app: &AppState, profile: &str) -> Result<Secrets> {
        secrets::load(&app.conn, profile, app.encryption()?.as_ref())
    }

    fn replace_line(app: &mut AppState, row: usize, text: &str) {
        app.env.goto(row);
        app.env.delete_line();
        app.env.goto(row);
        app.env.insert_str(text);
    }

    #[test]
    fn toggle_secrets_shows_values_then_masks_them() -> Result<()> {
        let mut app = secret_app(&["work"], "toggle")?;
        assert!(app.env.lines()[1].ends_with(crate::config::SECRET_MASK));
        app.toggle_secrets();
        assert!(app.env.lines()[1].ends_with("= old"));
        assert!(app.export_text().contains("export TOKEN=\"old"));
        app.toggle_secrets();
        assert!(app.env.lines()[1].ends_with(crate::config::SECRET_MASK));
        assert!(!app.export_text().contains("old"));
        Ok(())
    }

    #[test]
    fn toggle_secrets_refuses_while_buffer_is_modified() -> Result<()> {
        let mut app = secret_app(&["work"], "modified")?;
        type_text(&mut app, "X = 1\n");
        assert!(app.toggle_secrets().contains("save or discard"));
        assert!(app.revealed.is_none());
        Ok(())
    }

    #[test]
    fn switching_profiles_hides_secrets() -> Result<()> {
        let mut app = secret_app(&["work", "home"], "switch")?;
        app.toggle_secrets();
        app.use_profile(1);
        app.use_profile(0);
        assert!(app.revealed.is_none());
        assert!(app.env.lines()[1].ends_with(crate::config::SECRET_MASK));
        Ok(())
    }

    #[test]
    fn editing_a_revealed_secret_saves_it_encrypted() -> Result<()> {
        let mut app = secret_app(&["work"], "edit-revealed")?;
        app.toggle_secrets();
        replace_line(&mut app, 1, "TOKEN = new$x\n");
        assert!(matches!(app.save_env()?, SaveOutcome::Saved(_)));
        let saved = db::load_profile(&app.conn, "work")?;
        assert_eq!(
            saved.entries[1],
            Entry::Secret {
                name: "TOKEN".into()
            }
        );
        let stored = stored_secrets(&app, "work")?;
        assert_eq!(stored["TOKEN"], "new$x");
        assert_eq!(stored["OTHER"], "keep");
        assert!(app.env.lines()[1].ends_with("= new$x"));
        Ok(())
    }

    #[test]
    fn editing_a_masked_secret_keeps_it_secret() -> Result<()> {
        let mut app = secret_app(&["work"], "edit-masked")?;
        replace_line(&mut app, 1, "TOKEN = typed\n");
        assert!(matches!(app.save_env()?, SaveOutcome::Saved(_)));
        let saved = db::load_profile(&app.conn, "work")?;
        assert_eq!(
            saved.entries[1],
            Entry::Secret {
                name: "TOKEN".into()
            }
        );
        let stored = stored_secrets(&app, "work")?;
        assert_eq!(stored["TOKEN"], "typed");
        assert_eq!(stored["OTHER"], "keep");
        assert!(app.env.lines()[1].ends_with(crate::config::SECRET_MASK));
        Ok(())
    }

    #[test]
    fn saving_revealed_secrets_unchanged_does_not_reencrypt() -> Result<()> {
        let mut app = secret_app(&["work"], "unchanged")?;
        let before = db::load_secrets(&app.conn, "work")?;
        app.toggle_secrets();
        type_text(&mut app, "X = 1\n");
        assert!(matches!(app.save_env()?, SaveOutcome::Saved(_)));
        assert_eq!(db::load_secrets(&app.conn, "work")?, before);
        Ok(())
    }

    #[test]
    fn duplicate_profile_copies_encrypted_secrets() -> Result<()> {
        let mut app = test_app(&["work"]);
        db::save_secrets(&app.conn, "work", b"blob")?;
        assert!(app.duplicate_profile(0, "copy")?);
        assert_eq!(db::load_secrets(&app.conn, "copy")?, Some(b"blob".to_vec()));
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
    fn library_add_edit_delete() -> Result<()> {
        let mut app = test_app(&["work"]);
        app.save_item(None, "/opt/llvm/bin  # llvm")?;
        app.save_item(None, "-g")?;
        assert_eq!(app.items.len(), 2);
        let id = app.items[0].id;
        app.save_item(Some(0), "/opt/llvm-18/bin  # llvm, c")?;
        let items = db::load_items(&app.conn)?;
        assert_eq!(items[0].id, id);
        assert_eq!(items[0].value, "/opt/llvm-18/bin");
        assert_eq!(items[0].tags, vec!["llvm".to_string(), "c".to_string()]);
        assert_eq!(app.delete_item(1)?, Some("-g".to_string()));
        assert_eq!(db::load_items(&app.conn)?.len(), 1);
        Ok(())
    }

    #[test]
    fn library_rejects_empty_and_duplicate_values() -> Result<()> {
        let mut app = test_app(&["work"]);
        app.save_item(None, "/a")?;
        app.save_item(None, "/b")?;
        assert!(matches!(
            app.save_item(None, "  # tag")?,
            SaveOutcome::Invalid { .. }
        ));
        assert!(matches!(
            app.save_item(Some(1), "/a")?,
            SaveOutcome::Invalid { .. }
        ));
        assert!(matches!(
            app.save_item(Some(0), "/a  # x")?,
            SaveOutcome::Saved(_)
        ));
        assert_eq!(db::load_items(&app.conn)?.len(), 2);
        Ok(())
    }

    #[test]
    fn library_filter_matches_values_and_tags() -> Result<()> {
        let mut app = test_app(&["work"]);
        app.save_item(None, "/opt/llvm/bin  # clang")?;
        app.save_item(None, "-g")?;
        app.library_filter = "CLA".to_string();
        assert_eq!(app.visible_items(), vec![0]);
        Ok(())
    }

    fn define(
        app: &mut AppState,
        index: Option<usize>,
        name: &str,
        kind: VarKind,
        separator: &str,
    ) -> Result<SaveOutcome> {
        app.defs_list.select(index);
        app.start_draft(index.is_some());
        let draft = app.draft.as_mut().unwrap();
        draft.name = name.to_string();
        draft.kind = kind;
        draft.separator = separator.to_string();
        app.apply_draft()
    }

    fn stored(app: &AppState, profile: &str, name: &str) -> Vec<Entry> {
        history::var_entries(&db::load_profile(&app.conn, profile).unwrap().entries, name)
    }

    fn part(value: &str, separator: &str) -> Entry {
        Entry::CustomPart {
            name: "ACME".into(),
            value: value.into(),
            separator: separator.into(),
        }
    }

    fn acme_in(app: &mut AppState, profile: usize) {
        app.use_profile(profile);
        app.env.insert_str("ACME = a,b\n");
        app.save_env().unwrap();
    }

    #[test]
    fn defs_delete_is_blocked_while_in_use() -> Result<()> {
        let mut app = test_app(&["work"]);
        define(&mut app, None, "ACME", VarKind::List, ",")?;
        acme_in(&mut app, 0);
        assert!(matches!(app.delete_def(0)?, SaveOutcome::Blocked(m) if m.contains("work")));
        assert!(matches!(
            define(&mut app, Some(0), "ACME2", VarKind::List, ",")?,
            SaveOutcome::Blocked(_)
        ));
        assert_eq!(db::load_custom_var_defs(&app.conn)?.len(), 1);
        assert!(app.draft_modified());
        Ok(())
    }

    #[test]
    fn defs_edit_changes_kind_and_renames_unused() -> Result<()> {
        let mut app = test_app(&["work"]);
        define(&mut app, None, "ACME", VarKind::List, ",")?;
        define(&mut app, Some(0), "ACME", VarKind::Scalar, "")?;
        assert_eq!(app.resolve("ACME").map(|d| d.kind), Some(VarKind::Scalar));
        define(&mut app, Some(0), "TOKEN", VarKind::Scalar, "")?;
        let names: Vec<String> = db::load_custom_var_defs(&app.conn)?
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert_eq!(names, vec!["TOKEN".to_string()]);
        assert!(matches!(app.delete_def(0)?, SaveOutcome::Saved(_)));
        assert!(app.custom_var_defs.is_empty());
        assert_eq!(db::load_history(&app.conn)?.len(), 4);
        Ok(())
    }

    #[test]
    fn defs_reject_builtin_duplicate_and_blank() -> Result<()> {
        let mut app = test_app(&["work"]);
        define(&mut app, None, "A", VarKind::Scalar, "")?;
        let refused = [
            ("PATH", VarKind::List, ":"),
            ("A", VarKind::List, ":"),
            ("B", VarKind::List, ""),
            ("1X", VarKind::Scalar, ""),
        ];
        for (name, kind, separator) in refused {
            let outcome = define(&mut app, None, name, kind, separator)?;
            assert!(matches!(outcome, SaveOutcome::Invalid { .. }), "{name}");
        }
        let blank = define(&mut app, None, "   ", VarKind::Scalar, "")?;
        assert_eq!(blank, SaveOutcome::Unchanged);
        assert_eq!(app.custom_var_defs.len(), 1);
        Ok(())
    }

    #[test]
    fn separator_change_rewrites_stored_parts_and_survives_an_env_save() -> Result<()> {
        let mut app = test_app(&["work"]);
        define(&mut app, None, "ACME", VarKind::List, ",")?;
        acme_in(&mut app, 0);
        app.defs_list.select(Some(0));
        app.start_draft(true);
        app.draft.as_mut().unwrap().separator = " ".to_string();
        let preview = app
            .draft_change()
            .unwrap()
            .export_diffs(&app.profiles, app.export_mode);
        assert!(matches!(app.apply_draft()?, SaveOutcome::Saved(m) if m.contains("rewrote 1")));
        assert_eq!(
            stored(&app, "work", "ACME"),
            vec![part("a", " "), part("b", " ")]
        );
        let export = app.export_text();
        assert!(preview[0]
            .added
            .iter()
            .all(|l| export.lines().any(|e| e == l)));
        assert!(export.contains("a b"));
        assert!(!app.env.lines().iter().any(|l| l.contains('[')));
        app.env.insert_str("CC = clang\n");
        app.save_env()?;
        assert_eq!(
            stored(&app, "work", "ACME"),
            vec![part("a", " "), part("b", " ")]
        );
        Ok(())
    }

    #[test]
    fn list_to_single_joins_and_undo_restores_the_parts() -> Result<()> {
        let mut app = test_app(&["work"]);
        define(&mut app, None, "ACME", VarKind::List, ",")?;
        acme_in(&mut app, 0);
        let before = stored(&app, "work", "ACME");
        define(&mut app, Some(0), "ACME", VarKind::Scalar, "")?;
        let single = Entry::CustomScalar {
            name: "ACME".into(),
            value: "a,b".into(),
        };
        assert_eq!(stored(&app, "work", "ACME"), vec![single]);
        app.show_history(true);
        assert!(app.pending_undo.is_some());
        assert!(matches!(app.apply_undo()?, SaveOutcome::Saved(_)));
        assert_eq!(stored(&app, "work", "ACME"), before);
        assert_eq!(
            app.resolve("ACME").map(|d| d.separator),
            Some(",".to_string())
        );
        assert_eq!(app.history.len(), 3);
        Ok(())
    }

    #[test]
    fn undo_skips_a_profile_edited_since() -> Result<()> {
        let mut app = test_app(&["work", "home"]);
        define(&mut app, None, "ACME", VarKind::List, ",")?;
        acme_in(&mut app, 0);
        acme_in(&mut app, 1);
        define(&mut app, Some(0), "ACME", VarKind::List, ";")?;
        app.profiles[1].entries = vec![part("z", ";")];
        db::save_profile(&app.conn, &app.profiles[1])?;
        app.show_history(true);
        let outcome = app.apply_undo()?;
        assert!(matches!(outcome, SaveOutcome::Saved(m) if m.contains("skipped home")));
        assert_eq!(
            stored(&app, "work", "ACME"),
            vec![part("a", ","), part("b", ",")]
        );
        assert_eq!(stored(&app, "home", "ACME"), vec![part("z", ";")]);
        Ok(())
    }

    #[test]
    fn undo_is_refused_when_the_def_changed_since() -> Result<()> {
        let mut app = test_app(&["work"]);
        define(&mut app, None, "ACME", VarKind::List, ",")?;
        define(&mut app, Some(0), "ACME", VarKind::List, ";")?;
        app.history_list.select(Some(1));
        app.preview_undo();
        assert!(matches!(app.apply_undo()?, SaveOutcome::Invalid { .. }));
        assert_eq!(app.custom_var_defs.len(), 1);
        Ok(())
    }

    #[test]
    fn def_change_waits_for_unsaved_env_of_an_affected_profile() -> Result<()> {
        let mut app = test_app(&["work"]);
        define(&mut app, None, "ACME", VarKind::List, ",")?;
        acme_in(&mut app, 0);
        app.env.insert_str("CC = clang\n");
        let outcome = define(&mut app, Some(0), "ACME", VarKind::List, " ")?;
        assert!(
            matches!(outcome, SaveOutcome::Invalid { message, .. } if message.contains("work.env"))
        );
        assert_eq!(
            stored(&app, "work", "ACME"),
            vec![part("a", ","), part("b", ",")]
        );
        Ok(())
    }

    #[test]
    fn env_spec_on_an_existing_def_leaves_the_def_alone() -> Result<()> {
        let mut app = test_app(&["work"]);
        define(&mut app, None, "ACME", VarKind::List, ",")?;
        app.env.insert_str("ACME [list ' '] = a b\n");
        app.save_env()?;
        assert_eq!(
            app.resolve("ACME").map(|d| d.separator),
            Some(",".to_string())
        );
        Ok(())
    }

    #[test]
    fn single_to_list_survives_an_env_save_and_undoes() -> Result<()> {
        let mut app = test_app(&["work"]);
        define(&mut app, None, "ACME", VarKind::Scalar, "")?;
        app.env.insert_str("ACME = a,b\n");
        app.save_env()?;
        define(&mut app, Some(0), "ACME", VarKind::List, ",")?;
        app.env.insert_str("CC = clang\n");
        app.save_env()?;
        assert_eq!(
            stored(&app, "work", "ACME"),
            vec![part("a", ","), part("b", ",")]
        );
        app.show_history(true);
        assert!(matches!(app.apply_undo()?, SaveOutcome::Saved(m) if !m.contains("skipped")));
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
