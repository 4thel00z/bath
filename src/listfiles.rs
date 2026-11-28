//! One-line text form of library values (`value  # tag, tag`).

use crate::config::{CatalogItem, ItemKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryLine {
    pub value: String,
    pub tags: Vec<String>,
}

/// Byte offset of the `#` that starts the tags, if any.
pub fn tag_start(line: &str) -> Option<usize> {
    line.char_indices()
        .find(|(i, c)| *c == '#' && *i > 0 && line[..*i].ends_with(char::is_whitespace))
        .map(|(i, _)| i)
}

/// Split `value  # a, b` into the value and its tags. A `#` only starts the
/// tags after whitespace, so `https://x/#a` stays one value.
pub fn split_tags(line: &str) -> LibraryLine {
    let Some(i) = tag_start(line) else {
        return LibraryLine {
            value: line.trim().to_string(),
            tags: Vec::new(),
        };
    };
    LibraryLine {
        value: line[..i].trim().to_string(),
        tags: line[i + 1..]
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect(),
    }
}

pub fn format_library(items: &[CatalogItem]) -> Vec<String> {
    let width = items
        .iter()
        .map(|i| i.value.len())
        .max()
        .unwrap_or(0)
        .max(20)
        + 2;
    items
        .iter()
        .map(|i| {
            if i.tags.is_empty() {
                return i.value.clone();
            }
            format!("{:<width$}# {}", i.value, i.tags.join(", "))
        })
        .collect()
}

fn guess_kind(value: &str) -> ItemKind {
    if value.contains('/') {
        return ItemKind::Path;
    }
    ItemKind::Text
}

/// Items for parsed lines, keeping id, kind, program and version of items
/// with the same value.
pub fn build_items(lines: &[LibraryLine], existing: &[CatalogItem]) -> Vec<CatalogItem> {
    lines
        .iter()
        .map(|l| {
            let found = existing.iter().find(|e| e.value == l.value);
            let Some(item) = found else {
                let kind = guess_kind(&l.value);
                return CatalogItem {
                    id: None,
                    kind,
                    value: l.value.clone(),
                    program: None,
                    version: None,
                    tags: l.tags.clone(),
                };
            };
            CatalogItem {
                tags: l.tags.clone(),
                ..item.clone()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_tags_need_whitespace_before_hash() {
        assert_eq!(
            split_tags("/opt/llvm/bin   # llvm, c"),
            LibraryLine {
                value: "/opt/llvm/bin".into(),
                tags: vec!["llvm".into(), "c".into()]
            }
        );
        assert_eq!(split_tags("https://x/#a").value, "https://x/#a");
    }

    #[test]
    fn library_round_trip_keeps_item_metadata() {
        let items = vec![CatalogItem {
            id: Some(7),
            kind: ItemKind::Path,
            value: "/opt/llvm/bin".into(),
            program: Some("clang".into()),
            version: Some("18".into()),
            tags: vec!["llvm".into()],
        }];
        let mut text = format_library(&items);
        text.push("-fsanitize=address".into());
        let parsed: Vec<LibraryLine> = text.iter().map(|l| split_tags(l)).collect();
        let built = build_items(&parsed, &items);
        assert_eq!(built[0], items[0]);
        assert_eq!(built[1].id, None);
        assert_eq!(built[1].kind, ItemKind::Text);
    }
}
