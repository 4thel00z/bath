//! Tokenizers that color `export` lines, values and command palette input.

use crate::tui::theme::Theme;
use ratatui::text::{Span, Spans};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Keyword,
    Name,
    Operator,
    Value,
    Separator,
    Reference,
    Command,
    Argument,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub text: String,
}

#[derive(Default)]
struct Tokens(Vec<Token>);

impl Tokens {
    fn push(&mut self, kind: TokenKind, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(last) = self.0.last_mut().filter(|t| t.kind == kind) {
            last.text.push_str(text);
            return;
        }
        self.0.push(Token {
            kind,
            text: text.to_string(),
        });
    }

    fn extend(&mut self, tokens: Vec<Token>) {
        for t in tokens {
            self.push(t.kind, &t.text);
        }
    }
}

/// Tokens for a line produced by `export::generate_full_export`:
/// `export NAME="value${NAME:+sep}${NAME}";`. Other lines stay plain.
pub fn export_tokens(line: &str, separator: &str) -> Vec<Token> {
    let mut out = Tokens::default();
    let Some(rest) = line.strip_prefix("export ") else {
        out.push(TokenKind::Plain, line);
        return out.0;
    };
    let Some((name, value)) = rest.split_once('=') else {
        out.push(TokenKind::Plain, line);
        return out.0;
    };
    out.push(TokenKind::Keyword, "export");
    out.push(TokenKind::Plain, " ");
    out.push(TokenKind::Name, name);
    out.push(TokenKind::Operator, "=");
    let (body, terminator) = match value.strip_suffix(';') {
        Some(body) => (body, ";"),
        None => (value, ""),
    };
    let inner = body
        .strip_prefix('"')
        .and_then(|b| b.strip_suffix('"'))
        .filter(|_| body.len() >= 2);
    match inner {
        Some(inner) => {
            out.push(TokenKind::Operator, "\"");
            out.extend(value_tokens(inner, separator));
            out.push(TokenKind::Operator, "\"");
        }
        None => out.extend(value_tokens(body, separator)),
    }
    out.push(TokenKind::Operator, terminator);
    out.0
}

/// Tokens for an assignment value: `$NAME` / `${...}` references, the list
/// separator (when it is visible, i.e. not whitespace), and the rest.
pub fn value_tokens(value: &str, separator: &str) -> Vec<Token> {
    let mut out = Tokens::default();
    let show_separator = !separator.trim().is_empty();
    let mut rest = value;
    while !rest.is_empty() {
        if let Some(len) = reference_len(rest) {
            out.push(TokenKind::Reference, &rest[..len]);
            rest = &rest[len..];
            continue;
        }
        if rest.starts_with('\\') {
            let len = rest.chars().take(2).map(char::len_utf8).sum();
            out.push(TokenKind::Value, &rest[..len]);
            rest = &rest[len..];
            continue;
        }
        if show_separator && rest.starts_with(separator) {
            out.push(TokenKind::Separator, separator);
            rest = &rest[separator.len()..];
            continue;
        }
        let len = rest.chars().next().map(char::len_utf8).unwrap_or(1);
        out.push(TokenKind::Value, &rest[..len]);
        rest = &rest[len..];
    }
    out.0
}

/// Byte length of a `$NAME` or balanced `${...}` reference at the start of `s`.
fn reference_len(s: &str) -> Option<usize> {
    let after = s.strip_prefix('$')?;
    if after.starts_with('{') {
        let mut depth = 0usize;
        for (i, c) in after.char_indices() {
            depth = match c {
                '{' => depth + 1,
                '}' => depth - 1,
                _ => depth,
            };
            if depth == 0 {
                return Some(1 + i + 1);
            }
        }
        return None;
    }
    let name_len: usize = after
        .char_indices()
        .take_while(|(i, c)| c.is_ascii_alphabetic() || *c == '_' || (*i > 0 && c.is_ascii_digit()))
        .map(|(_, c)| c.len_utf8())
        .sum();
    (name_len > 0).then_some(1 + name_len)
}

/// Tokens for command palette input: the command word, then its argument.
pub fn command_tokens(
    input: &str,
    is_command: impl Fn(&str) -> bool,
    is_argument: impl Fn(&str, &str) -> bool,
) -> Vec<Token> {
    let mut out = Tokens::default();
    let lead = input.len() - input.trim_start().len();
    out.push(TokenKind::Plain, &input[..lead]);
    let body = &input[lead..];
    let (command, rest) = body.split_once(' ').unwrap_or((body, ""));
    out.push(command_kind(command, &is_command), command);
    if body.len() > command.len() {
        out.push(TokenKind::Plain, " ");
    }
    let argument = rest.trim();
    let arg_lead = rest.len() - rest.trim_start().len();
    out.push(TokenKind::Plain, &rest[..arg_lead]);
    let argument_kind = argument_kind(is_argument(command, argument));
    out.push(argument_kind, argument);
    out.push(TokenKind::Plain, &rest[arg_lead + argument.len()..]);
    out.0
}

fn command_kind(command: &str, is_command: impl Fn(&str) -> bool) -> TokenKind {
    if command.is_empty() {
        return TokenKind::Plain;
    }
    if !is_command(command) {
        return TokenKind::Error;
    }
    TokenKind::Command
}

fn argument_kind(known: bool) -> TokenKind {
    if known {
        return TokenKind::Argument;
    }
    TokenKind::Plain
}

pub fn spans(tokens: Vec<Token>, theme: &Theme) -> Spans<'static> {
    Spans::from(
        tokens
            .into_iter()
            .map(|t| Span::styled(t.text, theme.token(t.kind)))
            .collect::<Vec<_>>(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use TokenKind::*;

    fn tok(kind: TokenKind, text: &str) -> Token {
        Token {
            kind,
            text: text.to_string(),
        }
    }

    fn rejoin(tokens: &[Token]) -> String {
        tokens.iter().map(|t| t.text.as_str()).collect()
    }

    #[test]
    fn export_prepend_line() {
        let line = r#"export PATH="/a:/b${PATH:+:}${PATH}";"#;
        let tokens = export_tokens(line, ":");
        assert_eq!(rejoin(&tokens), line);
        assert_eq!(
            tokens,
            vec![
                tok(Keyword, "export"),
                tok(Plain, " "),
                tok(Name, "PATH"),
                tok(Operator, "=\""),
                tok(Value, "/a"),
                tok(Separator, ":"),
                tok(Value, "/b"),
                tok(Reference, "${PATH:+:}${PATH}"),
                tok(Operator, "\";"),
            ]
        );
    }

    #[test]
    fn export_append_line_keeps_nested_reference_whole() {
        let line = r#"export X="${X:+${X}:}/new";"#;
        let tokens = export_tokens(line, ":");
        assert_eq!(rejoin(&tokens), line);
        assert!(tokens.contains(&tok(Reference, "${X:+${X}:}")));
        assert!(tokens.contains(&tok(Value, "/new")));
    }

    #[test]
    fn export_space_separator_is_not_marked() {
        let tokens = export_tokens(r#"export CFLAGS="-O2 -g";"#, " ");
        assert!(tokens.contains(&tok(Value, "-O2 -g")));
        assert!(!tokens.iter().any(|t| t.kind == Separator));
    }

    #[test]
    fn escaped_quote_stays_inside_value() {
        let line = r#"export A="say \"hi\"";"#;
        let tokens = export_tokens(line, "");
        assert_eq!(rejoin(&tokens), line);
        assert!(tokens.contains(&tok(Value, r#"say \"hi\""#)));
    }

    #[test]
    fn non_export_lines_are_plain() {
        assert_eq!(
            export_tokens("Var: PATH", ":"),
            vec![tok(Plain, "Var: PATH")]
        );
        assert_eq!(export_tokens("", ":"), vec![]);
    }

    #[test]
    fn value_with_dollar_name_and_unterminated_brace() {
        let tokens = value_tokens("$HOME/bin:${BROKEN", ":");
        assert_eq!(rejoin(&tokens), "$HOME/bin:${BROKEN");
        assert_eq!(tokens[0], tok(Reference, "$HOME"));
        assert!(tokens.contains(&tok(Separator, ":")));
        assert!(!tokens
            .iter()
            .any(|t| t.text.starts_with("${") && t.kind == Reference));
    }

    #[test]
    fn value_with_multichar_separator_and_unicode() {
        let tokens = value_tokens("ä::ö", "::");
        assert_eq!(
            tokens,
            vec![tok(Value, "ä"), tok(Separator, "::"), tok(Value, "ö")]
        );
    }

    #[test]
    fn lone_dollar_is_a_value() {
        assert_eq!(value_tokens("a$", ":"), vec![tok(Value, "a$")]);
        assert_eq!(value_tokens("$1x", ":"), vec![tok(Value, "$1x")]);
    }

    fn known(c: &str) -> bool {
        matches!(c, "use" | "theme" | "quit")
    }

    fn arg_ok(c: &str, a: &str) -> bool {
        c == "use" && a == "default"
    }

    #[test]
    fn command_known_with_known_argument() {
        let tokens = command_tokens("use default", known, arg_ok);
        assert_eq!(
            tokens,
            vec![
                tok(Command, "use"),
                tok(Plain, " "),
                tok(Argument, "default")
            ]
        );
    }

    #[test]
    fn command_unknown_is_error_and_partial_argument_is_plain() {
        assert_eq!(
            command_tokens("frob", known, arg_ok),
            vec![tok(Error, "frob")]
        );
        let tokens = command_tokens("use def", known, arg_ok);
        assert_eq!(rejoin(&tokens), "use def");
        assert_eq!(tokens.last(), Some(&tok(Plain, " def")));
    }

    #[test]
    fn command_empty_and_whitespace_round_trip() {
        assert_eq!(command_tokens("", known, arg_ok), vec![]);
        let input = "  use   default  ";
        assert_eq!(rejoin(&command_tokens(input, known, arg_ok)), input);
    }
}
