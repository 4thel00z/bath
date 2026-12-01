//! The profile as editable text: `NAME = value` lines, list values continued
//! on indented lines. Parsing, formatting and conversion to entries.

use crate::config::{CustomVarDef, Entry, PathEntry, VarKind, SECRET_MASK};
use crate::secrets::Secrets;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: usize,
    pub severity: Severity,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedVar {
    pub name: String,
    pub def: CustomVarDef,
    pub spec: bool,
    pub values: Vec<String>,
    pub line: usize,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub vars: Vec<ParsedVar>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Parsed {
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error)
    }

    pub fn diagnostic(&self, line: usize) -> Option<&Diagnostic> {
        self.diagnostics.iter().find(|d| d.line == line)
    }
}

/// The parts of one buffer line, as byte ranges, for highlighting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineKind {
    Blank,
    Comment,
    Continuation {
        indent: usize,
    },
    Var {
        name_end: usize,
        spec: Option<(usize, usize)>,
        equals: Option<usize>,
    },
}

pub fn classify(line: &str) -> LineKind {
    if line.trim().is_empty() {
        return LineKind::Blank;
    }
    if line.starts_with('#') {
        return LineKind::Comment;
    }
    let indent = line.len() - line.trim_start().len();
    if indent > 0 {
        return LineKind::Continuation { indent };
    }
    let name_end = line
        .find(|c: char| c.is_whitespace() || c == '=' || c == '[')
        .unwrap_or(line.len());
    let spec = line[name_end..].find('[').and_then(|open| {
        let start = name_end + open;
        let before = &line[name_end..start];
        if !before.trim().is_empty() {
            return None;
        }
        line[start..]
            .find(']')
            .map(|close| (start, start + close + 1))
    });
    let after = spec.map(|(_, end)| end).unwrap_or(name_end);
    let equals = line[after..].find('=').map(|i| after + i);
    LineKind::Var {
        name_end,
        spec,
        equals,
    }
}

/// Parse `[list ',']`, `[list]` (separator ':') or `[single]` (`[value]` also works).
pub fn parse_spec(spec: &str) -> Result<(VarKind, String), String> {
    let inner = spec
        .trim()
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .ok_or_else(|| format!("{spec} is not a [kind] spec"))?
        .trim();
    let (kind, rest) = inner.split_once(char::is_whitespace).unwrap_or((inner, ""));
    match kind {
        "single" | "value" | "scalar" if rest.trim().is_empty() => {
            Ok((VarKind::Scalar, String::new()))
        }
        "single" | "value" | "scalar" => Err("a single takes no separator".to_string()),
        "list" if rest.trim().is_empty() => Ok((VarKind::List, ":".to_string())),
        "list" => unquote(rest.trim()).map(|sep| (VarKind::List, sep)),
        other => Err(format!("unknown kind '{other}', use list or single")),
    }
}

pub fn unquote(s: &str) -> Result<String, String> {
    let quoted = (s.len() >= 3)
        .then(|| {
            s.strip_prefix('\'')
                .and_then(|r| r.strip_suffix('\''))
                .or_else(|| s.strip_prefix('"').and_then(|r| r.strip_suffix('"')))
        })
        .flatten();
    let Some(inner) = quoted else {
        return Err(format!("separator {s} must be quoted, e.g. ','"));
    };
    Ok(inner.to_string())
}

pub fn quote(separator: &str) -> String {
    format!("'{separator}'")
}

pub fn spec_text(def: &CustomVarDef) -> String {
    format!("[{}]", kind_label(def))
}

/// `single` or `list ','`.
pub fn kind_label(def: &CustomVarDef) -> String {
    match def.kind {
        VarKind::Scalar => "single".to_string(),
        VarKind::List => format!("list {}", quote(&def.separator)),
    }
}

/// Parse buffer lines. `resolve` returns the known definition of a name.
pub fn parse(lines: &[String], resolve: impl Fn(&str) -> Option<CustomVarDef>) -> Parsed {
    let mut parsed = Parsed::default();
    for (i, line) in lines.iter().enumerate() {
        parse_line(&mut parsed, i, line, &resolve);
    }
    let missing: Vec<Diagnostic> = parsed
        .vars
        .iter()
        .filter(|v| v.values.is_empty())
        .map(|v| Diagnostic {
            line: v.line,
            severity: Severity::Error,
            message: format!("{} has no value; delete the line to remove it", v.name),
        })
        .collect();
    parsed.diagnostics.extend(missing);
    parsed.diagnostics.sort_by_key(|d| d.line);
    parsed
}

fn error(parsed: &mut Parsed, line: usize, message: String) {
    parsed.diagnostics.push(Diagnostic {
        line,
        severity: Severity::Error,
        message,
    });
}

fn parse_line(
    parsed: &mut Parsed,
    i: usize,
    line: &str,
    resolve: &impl Fn(&str) -> Option<CustomVarDef>,
) {
    match classify(line) {
        LineKind::Blank => {}
        LineKind::Comment => parsed.diagnostics.push(Diagnostic {
            line: i,
            severity: Severity::Warning,
            message: "comments are not saved".to_string(),
        }),
        LineKind::Continuation { .. } => parse_continuation(parsed, i, line.trim()),
        LineKind::Var {
            name_end,
            spec,
            equals,
        } => parse_var(parsed, i, line, name_end, spec, equals, resolve),
    }
}

fn parse_continuation(parsed: &mut Parsed, i: usize, value: &str) {
    let Some(var) = parsed.vars.last_mut() else {
        error(
            parsed,
            i,
            "indented line has no var above it; start it with NAME =".to_string(),
        );
        return;
    };
    if var.def.kind == VarKind::Scalar {
        let message = format!(
            "{} is a value, not a list; add [list ':'] after the name to make it one",
            var.name
        );
        error(parsed, i, message);
        return;
    }
    let values = split_value(value, &var.def);
    var.values.extend(values);
}

#[allow(clippy::too_many_arguments)]
fn parse_var(
    parsed: &mut Parsed,
    i: usize,
    line: &str,
    name_end: usize,
    spec: Option<(usize, usize)>,
    equals: Option<usize>,
    resolve: &impl Fn(&str) -> Option<CustomVarDef>,
) {
    let name = &line[..name_end];
    if !crate::catalog::is_var_name(name) {
        error(parsed, i, format!("'{name}' is not a valid variable name"));
        return;
    }
    if parsed.vars.iter().any(|v| v.name == name) {
        error(parsed, i, format!("{name} is already set above"));
        return;
    }
    let Some(equals) = equals else {
        error(
            parsed,
            i,
            format!("{name} has no value; write {name} = value"),
        );
        return;
    };
    let spec_def = match spec.map(|(s, e)| parse_spec(&line[s..e])) {
        Some(Err(message)) => {
            error(parsed, i, message);
            return;
        }
        Some(Ok((kind, separator))) => Some(CustomVarDef {
            name: name.to_string(),
            kind,
            separator,
        }),
        None => None,
    };
    let has_spec = spec_def.is_some();
    let def = spec_def
        .or_else(|| resolve(name))
        .unwrap_or_else(|| CustomVarDef {
            name: name.to_string(),
            kind: VarKind::Scalar,
            separator: String::new(),
        });
    let value = line[equals + 1..].trim();
    let values = value
        .is_empty()
        .then(Vec::new)
        .unwrap_or_else(|| split_value(value, &def));
    parsed.vars.push(ParsedVar {
        name: name.to_string(),
        def,
        spec: has_spec,
        values,
        line: i,
    });
}

/// A list value pasted on one line is split on its separator, unless the
/// separator is whitespace (flags may contain quoted spaces).
pub fn split_value(value: &str, def: &CustomVarDef) -> Vec<String> {
    let whole = vec![value.to_string()];
    if def.kind == VarKind::Scalar || def.separator.trim().is_empty() {
        return whole;
    }
    value
        .split(def.separator.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn entry_value(entry: &Entry) -> String {
    match entry {
        Entry::Path(PathEntry { path, .. }) => path.clone(),
        Entry::CPath(v)
        | Entry::CInclude(v)
        | Entry::CPlusInclude(v)
        | Entry::OBJCInclude(v)
        | Entry::CPPFlag(v)
        | Entry::CFlag(v)
        | Entry::CXXFlag(v)
        | Entry::LDFlag(v)
        | Entry::LibraryPath(v)
        | Entry::LDLibraryPath(v)
        | Entry::LDRunPath(v)
        | Entry::RanLib(v)
        | Entry::CC(v)
        | Entry::CXX(v)
        | Entry::AR(v)
        | Entry::Strip(v)
        | Entry::GCCExecPrefix(v)
        | Entry::CollectGCCOptions(v)
        | Entry::Lang(v) => v.clone(),
        Entry::CustomScalar { value, .. } | Entry::CustomPart { value, .. } => value.clone(),
        Entry::Secret { .. } => SECRET_MASK.to_string(),
    }
}

/// The entry a builtin var stores `value` as, or None for other names.
pub fn builtin_entry(name: &str, value: String) -> Option<Entry> {
    let entry = match name {
        "PATH" => Entry::Path(PathEntry {
            path: value,
            program: String::new(),
            version: String::new(),
        }),
        "CPATH" => Entry::CPath(value),
        "C_INCLUDE_PATH" => Entry::CInclude(value),
        "CPLUS_INCLUDE_PATH" => Entry::CPlusInclude(value),
        "OBJC_INCLUDE_PATH" => Entry::OBJCInclude(value),
        "CPPFLAGS" => Entry::CPPFlag(value),
        "CFLAGS" => Entry::CFlag(value),
        "CXXFLAGS" => Entry::CXXFlag(value),
        "LDFLAGS" => Entry::LDFlag(value),
        "LIBRARY_PATH" => Entry::LibraryPath(value),
        "LD_LIBRARY_PATH" => Entry::LDLibraryPath(value),
        "LD_RUN_PATH" => Entry::LDRunPath(value),
        "RANLIB" => Entry::RanLib(value),
        "CC" => Entry::CC(value),
        "CXX" => Entry::CXX(value),
        "AR" => Entry::AR(value),
        "STRIP" => Entry::Strip(value),
        "GCC_EXEC_PREFIX" => Entry::GCCExecPrefix(value),
        "COLLECT_GCC_OPTIONS" => Entry::CollectGCCOptions(value),
        "LANG" => Entry::Lang(value),
        _ => return None,
    };
    Some(entry)
}

fn entry_kind(entry: &Entry) -> (VarKind, String) {
    match entry {
        Entry::CustomScalar { .. } | Entry::Secret { .. } => (VarKind::Scalar, String::new()),
        Entry::CustomPart { separator, .. } => (VarKind::List, separator.clone()),
        Entry::RanLib(_)
        | Entry::CC(_)
        | Entry::CXX(_)
        | Entry::AR(_)
        | Entry::Strip(_)
        | Entry::GCCExecPrefix(_)
        | Entry::CollectGCCOptions(_)
        | Entry::Lang(_) => (VarKind::Scalar, String::new()),
        other => (VarKind::List, other.separator().into_owned()),
    }
}

/// Entries in var order, grouped: `(name, entries)`.
pub fn group_entries(entries: &[Entry]) -> Vec<(String, Vec<Entry>)> {
    let mut groups: Vec<(String, Vec<Entry>)> = Vec::new();
    for e in entries {
        let name = e.var_name().into_owned();
        match groups.iter_mut().find(|(n, _)| *n == name) {
            Some((_, list)) => list.push(e.clone()),
            None => groups.push((name, vec![e.clone()])),
        }
    }
    groups
}

/// Render entries as buffer lines, secrets masked.
pub fn format(entries: &[Entry], resolve: impl Fn(&str) -> Option<CustomVarDef>) -> Vec<String> {
    format_revealed(entries, &Secrets::new(), resolve)
}

/// Render entries as buffer lines, showing the secrets found in `secrets`.
pub fn format_revealed(
    entries: &[Entry],
    secrets: &Secrets,
    resolve: impl Fn(&str) -> Option<CustomVarDef>,
) -> Vec<String> {
    let value = |e: &Entry| match e {
        Entry::Secret { name } => secrets.get(name).cloned().unwrap_or_else(|| entry_value(e)),
        _ => entry_value(e),
    };
    let groups = group_entries(entries);
    let heads: Vec<String> = groups
        .iter()
        .map(|(name, list)| head(name, list, &resolve))
        .collect();
    let width = heads.iter().map(|h| h.len()).max().unwrap_or(0).max(12) + 1;
    let mut lines = Vec::new();
    for ((_, list), head) in groups.iter().zip(heads) {
        let mut values = list.iter().map(value);
        let first = values.next().unwrap_or_default();
        lines.push(format!("{head:<width$}= {first}"));
        lines.extend(values.map(|v| format!("{:width$}  {v}", "")));
    }
    lines
}

fn head(name: &str, list: &[Entry], resolve: &impl Fn(&str) -> Option<CustomVarDef>) -> String {
    let (kind, separator) = list
        .first()
        .map(entry_kind)
        .unwrap_or((VarKind::Scalar, String::new()));
    let stored = CustomVarDef {
        name: name.to_string(),
        kind,
        separator,
    };
    let matches = resolve(name)
        .map(|d| {
            d.kind == stored.kind && (d.kind == VarKind::Scalar || d.separator == stored.separator)
        })
        .unwrap_or(stored.kind == VarKind::Scalar);
    if matches {
        return name.to_string();
    }
    format!("{name} {}", spec_text(&stored))
}

/// Entries for parsed vars. Existing entries with the same value are reused,
/// so PATH program/version metadata survives editing.
pub fn build_entries(vars: &[ParsedVar], existing: &[Entry]) -> Vec<Entry> {
    let mut pool: Vec<Option<&Entry>> = existing.iter().map(Some).collect();
    let mut out = Vec::new();
    for var in vars {
        for value in &var.values {
            let reused = pool.iter_mut().find(|slot| {
                slot.is_some_and(|e| e.var_name() == var.name.as_str() && entry_value(e) == *value)
            });
            if let Some(slot) = reused {
                if let Some(e) = slot.take() {
                    if same_kind(e, &var.def) {
                        out.push(e.clone());
                        continue;
                    }
                }
            }
            out.push(new_entry(&var.def, value.clone()));
        }
    }
    out
}

/// Turn the plain entries of the vars in `names` back into secrets.
/// Returns the entries and the values they held.
pub fn keep_secrets(entries: Vec<Entry>, names: &[String]) -> (Vec<Entry>, Secrets) {
    let mut values = Secrets::new();
    let mut out = Vec::new();
    for entry in entries {
        let name = entry.var_name().into_owned();
        if matches!(entry, Entry::Secret { .. }) || !names.contains(&name) {
            out.push(entry);
            continue;
        }
        let value = entry_value(&entry);
        if let Some(joined) = values.get_mut(&name) {
            joined.push_str(&entry.separator());
            joined.push_str(&value);
            continue;
        }
        values.insert(name.clone(), value);
        out.push(Entry::Secret { name });
    }
    (out, values)
}

fn same_kind(entry: &Entry, def: &CustomVarDef) -> bool {
    let (kind, separator) = entry_kind(entry);
    let builtin = builtin_entry(&def.name, String::new()).is_some();
    if builtin {
        return true;
    }
    kind == def.kind && (kind == VarKind::Scalar || separator == def.separator)
}

pub fn new_entry(def: &CustomVarDef, value: String) -> Entry {
    if let Some(e) = builtin_entry(&def.name, value.clone()) {
        return e;
    }
    match def.kind {
        VarKind::Scalar => Entry::CustomScalar {
            name: def.name.clone(),
            value,
        },
        VarKind::List => Entry::CustomPart {
            name: def.name.clone(),
            value,
            separator: def.separator.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EnvProfile;
    use crate::export::{generate_full_export, OperationMode};

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_string).collect()
    }

    fn def(name: &str, kind: VarKind, sep: &str) -> CustomVarDef {
        CustomVarDef {
            name: name.to_string(),
            kind,
            separator: sep.to_string(),
        }
    }

    fn resolve(name: &str) -> Option<CustomVarDef> {
        match name {
            "PATH" | "GOPATH" | "CPATH" | "LIBRARY_PATH" | "LD_LIBRARY_PATH" | "LD_RUN_PATH"
            | "C_INCLUDE_PATH" | "CPLUS_INCLUDE_PATH" | "OBJC_INCLUDE_PATH" => {
                Some(def(name, VarKind::List, ":"))
            }
            "CFLAGS" | "CXXFLAGS" | "CPPFLAGS" | "LDFLAGS" | "JAVA_OPTS" => {
                Some(def(name, VarKind::List, " "))
            }
            "CC"
            | "CXX"
            | "AR"
            | "RANLIB"
            | "STRIP"
            | "GCC_EXEC_PREFIX"
            | "COLLECT_GCC_OPTIONS"
            | "LANG"
            | "PGHOST" => Some(def(name, VarKind::Scalar, "")),
            _ => None,
        }
    }

    fn every_entry() -> Vec<Entry> {
        vec![
            Entry::Path(PathEntry {
                path: "/opt/llvm/bin".into(),
                program: "clang".into(),
                version: "18".into(),
            }),
            Entry::Path(PathEntry {
                path: "$HOME/bin".into(),
                program: String::new(),
                version: String::new(),
            }),
            Entry::CPath("/c".into()),
            Entry::CInclude("/ci".into()),
            Entry::CPlusInclude("/cpi".into()),
            Entry::OBJCInclude("/oi".into()),
            Entry::CPPFlag("-DX=1".into()),
            Entry::CFlag("-O2".into()),
            Entry::CFlag("-g".into()),
            Entry::CXXFlag("-std=c++20".into()),
            Entry::LDFlag("-L/x".into()),
            Entry::LibraryPath("/l".into()),
            Entry::LDLibraryPath("/ll".into()),
            Entry::LDRunPath("/lr".into()),
            Entry::RanLib("ranlib".into()),
            Entry::CC("clang".into()),
            Entry::CXX("clang++".into()),
            Entry::AR("ar".into()),
            Entry::Strip("strip".into()),
            Entry::GCCExecPrefix("/gcc/".into()),
            Entry::CollectGCCOptions("-v".into()),
            Entry::Lang("en_US.UTF-8".into()),
            Entry::CustomScalar {
                name: "URL".into(),
                value: "https://x/#a=b".into(),
            },
            Entry::CustomPart {
                name: "HOSTS".into(),
                value: "a".into(),
                separator: ",".into(),
            },
            Entry::CustomPart {
                name: "HOSTS".into(),
                value: "b".into(),
                separator: ",".into(),
            },
            Entry::CustomPart {
                name: "GOPATH".into(),
                value: "/go".into(),
                separator: ":".into(),
            },
            Entry::CustomPart {
                name: "WORDS".into(),
                value: "one two".into(),
                separator: " ".into(),
            },
        ]
    }

    fn export(entries: &[Entry], mode: OperationMode) -> String {
        let profile = EnvProfile {
            name: "p".into(),
            entries: entries.to_vec(),
        };
        generate_full_export(&profile, mode)
    }

    fn round_trip(entries: &[Entry]) -> Vec<Entry> {
        let text = format(entries, resolve);
        let parsed = parse(&text, resolve);
        assert!(
            !parsed.has_errors(),
            "{:?}\n{}",
            parsed.diagnostics,
            text.join("\n")
        );
        build_entries(&parsed.vars, entries)
    }

    #[test]
    fn unedited_round_trip_keeps_entries_and_export() {
        let entries = every_entry();
        let back = round_trip(&entries);
        for mode in [
            OperationMode::Prepend,
            OperationMode::Append,
            OperationMode::Replace,
        ] {
            assert_eq!(export(&back, mode), export(&entries, mode));
        }
        assert_eq!(back, entries);
    }

    #[test]
    fn format_puts_list_values_on_indented_lines() {
        let text = format(&every_entry()[..2], resolve);
        assert_eq!(text[0], "PATH         = /opt/llvm/bin");
        assert_eq!(text[1], "               $HOME/bin");
    }

    #[test]
    fn format_adds_specs_to_unknown_lists_and_changed_separators() {
        let text = format(&every_entry(), resolve);
        assert!(text.iter().any(|l| l.starts_with("HOSTS [list ',']")));
        assert!(text.iter().any(|l| l.starts_with("WORDS [list ' ']")));
        assert!(text.iter().any(|l| l.starts_with("URL ")));
        assert!(!text.iter().any(|l| l.starts_with("URL [")));
        assert!(text.iter().any(|l| l.starts_with("GOPATH ")));
    }

    #[test]
    fn path_metadata_survives_reorder_and_duplicates() {
        let entries = vec![
            Entry::Path(PathEntry {
                path: "/a".into(),
                program: "x".into(),
                version: "1".into(),
            }),
            Entry::Path(PathEntry {
                path: "/a".into(),
                program: "y".into(),
                version: "2".into(),
            }),
        ];
        let parsed = parse(&lines("PATH = /new\n  /a\n  /a"), resolve);
        let built = build_entries(&parsed.vars, &entries);
        assert_eq!(built.len(), 3);
        assert_eq!(built[1], entries[0]);
        assert_eq!(built[2], entries[1]);
    }

    #[test]
    fn pasted_list_splits_on_visible_separator_only() {
        let parsed = parse(
            &lines("PATH = /a:/b::/c\nCFLAGS = -O2 -DX=\"a b\""),
            resolve,
        );
        assert_eq!(parsed.vars[0].values, vec!["/a", "/b", "/c"]);
        assert_eq!(parsed.vars[1].values, vec!["-O2 -DX=\"a b\""]);
    }

    #[test]
    fn equals_and_hash_inside_values_are_kept() {
        let parsed = parse(&lines("JAVA_OPTS = -Dx=y\nURL = https://x/#a"), resolve);
        assert_eq!(parsed.vars[0].values, vec!["-Dx=y"]);
        assert_eq!(parsed.vars[1].values, vec!["https://x/#a"]);
        assert!(parsed.diagnostics.is_empty());
    }

    #[test]
    fn scalar_continuation_duplicate_and_missing_value_are_errors() {
        let parsed = parse(
            &lines("PGHOST = a\n  b\nPATH = /x\nPATH = /y\nPGP\nEMPTY =\n  orphan"),
            resolve,
        );
        let errs: Vec<usize> = parsed
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| d.line)
            .collect();
        assert_eq!(errs, vec![1, 3, 4, 5, 6]);
        assert!(parsed
            .diagnostic(1)
            .is_some_and(|d| d.message.contains("not a list")));
    }

    #[test]
    fn indented_first_line_is_an_error() {
        let parsed = parse(&lines("  /a"), resolve);
        assert!(parsed.has_errors());
    }

    #[test]
    fn unknown_name_is_a_value_and_spec_makes_it_a_list() {
        let parsed = parse(&lines("ACME = a,b\nHOSTS [list ','] = a,b\n  c"), resolve);
        assert_eq!(parsed.vars[0].values, vec!["a,b"]);
        assert_eq!(parsed.vars[0].def.kind, VarKind::Scalar);
        assert!(!parsed.vars[0].spec);
        assert_eq!(parsed.vars[1].values, vec!["a", "b", "c"]);
        assert!(parsed.vars[1].spec);
        let built = build_entries(&parsed.vars, &[]);
        assert_eq!(
            built[1],
            Entry::CustomPart {
                name: "HOSTS".into(),
                value: "a".into(),
                separator: ",".into()
            }
        );
    }

    #[test]
    fn comments_warn_and_bad_specs_error() {
        let parsed = parse(&lines("# note\nX [list ,] = a\nY [frob] = a"), resolve);
        assert_eq!(parsed.diagnostics[0].severity, Severity::Warning);
        assert_eq!(parsed.diagnostics.len(), 3);
        assert!(parsed.has_errors());
    }

    #[test]
    fn spec_parsing() {
        assert_eq!(parse_spec("[list]"), Ok((VarKind::List, ":".into())));
        assert_eq!(parse_spec("[list ' ']"), Ok((VarKind::List, " ".into())));
        assert_eq!(parse_spec("[value]"), Ok((VarKind::Scalar, String::new())));
        assert_eq!(parse_spec("[single]"), Ok((VarKind::Scalar, String::new())));
        assert!(parse_spec("[list x]").is_err());
        assert!(parse_spec("[value ',']").is_err());
    }

    #[test]
    fn classify_finds_name_spec_and_equals() {
        assert_eq!(
            classify("A [list ','] = x"),
            LineKind::Var {
                name_end: 1,
                spec: Some((2, 12)),
                equals: Some(13)
            }
        );
        assert_eq!(classify("   x"), LineKind::Continuation { indent: 3 });
        assert_eq!(classify("#c"), LineKind::Comment);
        assert_eq!(classify("  "), LineKind::Blank);
    }

    #[test]
    fn keep_secrets_turns_plain_entries_of_secret_names_back_into_secrets() {
        let entries = vec![
            Entry::CustomScalar {
                name: "TOKEN".to_string(),
                value: "v".to_string(),
            },
            Entry::CustomScalar {
                name: "REGION".to_string(),
                value: "eu".to_string(),
            },
        ];
        let (out, values) = keep_secrets(entries, &["TOKEN".to_string()]);
        assert_eq!(
            out[0],
            Entry::Secret {
                name: "TOKEN".to_string()
            }
        );
        assert_eq!(values["TOKEN"], "v");
        assert!(matches!(out[1], Entry::CustomScalar { .. }));
    }
}
