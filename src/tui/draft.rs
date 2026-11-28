//! The def being edited in the defs tab pane.

use crate::config::{CustomVarDef, VarKind};

const SEPARATORS: [&str; 4] = [":", ",", " ", ";"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefField {
    Name,
    Kind,
    Separator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefsFocus {
    List,
    Draft,
    History,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefDraft {
    pub original: Option<CustomVarDef>,
    pub name: String,
    pub kind: VarKind,
    pub separator: String,
    pub field: DefField,
}

impl DefDraft {
    pub fn new() -> DefDraft {
        DefDraft {
            original: None,
            name: String::new(),
            kind: VarKind::List,
            separator: ":".to_string(),
            field: DefField::Name,
        }
    }

    pub fn edit(def: &CustomVarDef) -> DefDraft {
        DefDraft {
            original: Some(def.clone()),
            name: def.name.clone(),
            kind: def.kind.clone(),
            separator: def.separator.clone(),
            field: DefField::Kind,
        }
    }

    pub fn def(&self) -> CustomVarDef {
        let separator = match self.kind {
            VarKind::List => self.separator.clone(),
            VarKind::Scalar => String::new(),
        };
        CustomVarDef {
            name: self.name.trim().to_string(),
            kind: self.kind.clone(),
            separator,
        }
    }

    /// A new draft counts once it has a name; an edit once it differs.
    pub fn is_modified(&self) -> bool {
        let Some(original) = &self.original else {
            return !self.name.trim().is_empty();
        };
        *original != self.def()
    }

    pub fn fill(&mut self, def: &CustomVarDef) {
        self.name = def.name.clone();
        self.kind = def.kind.clone();
        self.separator = def.separator.clone();
        self.field = DefField::Kind;
    }

    fn fields(&self) -> Vec<DefField> {
        if self.kind == VarKind::Scalar {
            return vec![DefField::Name, DefField::Kind];
        }
        vec![DefField::Name, DefField::Kind, DefField::Separator]
    }

    pub fn move_field(&mut self, step: isize) {
        let fields = self.fields();
        let at = fields.iter().position(|f| *f == self.field).unwrap_or(0) as isize;
        let next = (at + step).clamp(0, fields.len() as isize - 1) as usize;
        self.field = fields[next];
    }

    /// ←/→ on the kind toggles single and list; on the separator it steps
    /// through the common ones.
    pub fn cycle(&mut self, step: isize) {
        if self.field == DefField::Kind {
            self.kind = match self.kind {
                VarKind::List => VarKind::Scalar,
                VarKind::Scalar => VarKind::List,
            };
            if self.separator.is_empty() {
                self.separator = ":".to_string();
            }
            return;
        }
        if self.field != DefField::Separator {
            return;
        }
        let len = SEPARATORS.len() as isize;
        let at = SEPARATORS
            .iter()
            .position(|s| *s == self.separator)
            .map(|i| i as isize)
            .unwrap_or(-step.max(0));
        self.separator = SEPARATORS[(at + step).rem_euclid(len) as usize].to_string();
    }

    fn text(&mut self) -> Option<&mut String> {
        match self.field {
            DefField::Name => Some(&mut self.name),
            DefField::Separator => Some(&mut self.separator),
            DefField::Kind => None,
        }
    }

    pub fn type_char(&mut self, c: char) {
        let Some(text) = self.text() else {
            return;
        };
        text.push(c);
    }

    pub fn backspace(&mut self) {
        let Some(text) = self.text() else {
            return;
        };
        text.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separator_steps_through_presets_and_kind_skips_separator_field() {
        let mut draft = DefDraft::new();
        draft.move_field(1);
        draft.move_field(1);
        assert_eq!(draft.field, DefField::Separator);
        draft.cycle(1);
        assert_eq!(draft.separator, ",");
        draft.cycle(-1);
        draft.cycle(-1);
        assert_eq!(draft.separator, ";");
        draft.move_field(-1);
        draft.cycle(1);
        assert_eq!(draft.kind, VarKind::Scalar);
        draft.move_field(1);
        assert_eq!(draft.field, DefField::Kind);
        assert_eq!(draft.def().separator, "");
    }

    #[test]
    fn edit_is_modified_only_after_a_change() {
        let def = CustomVarDef {
            name: "A".into(),
            kind: VarKind::List,
            separator: ",".into(),
        };
        let mut draft = DefDraft::edit(&def);
        assert!(!draft.is_modified());
        draft.field = DefField::Separator;
        draft.backspace();
        draft.type_char(' ');
        assert!(draft.is_modified());
        assert!(!DefDraft::new().is_modified());
    }
}
