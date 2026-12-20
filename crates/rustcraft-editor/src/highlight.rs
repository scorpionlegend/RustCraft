//! Rust syntax highlighting.
//!
//! Produces flat, line-split spans that a UI can render directly: each
//! [`Span`] belongs to exactly one line and never contains a newline.
//! The tokenizer is intentionally a fast heuristic lexer (keywords, comments,
//! strings, raw strings, chars vs lifetimes, numbers, macros, types and
//! functions), not a parser.

/// Classification of a highlighted span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Comment,
    Keyword,
    Type,
    Function,
    Macro,
    String,
    Char,
    Number,
    Lifetime,
    Attribute,
    Operator,
    Punctuation,
    Identifier,
}

/// One renderable piece of text on a single line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub kind: TokenKind,
    /// 0-based line.
    pub line: usize,
    /// 0-based column in characters.
    pub column: usize,
    pub text: String,
}

const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe",
    "use", "where", "while", "union", "yield", "gen", "try", "macro",
];

/// Collects spans while tracking the current line and column.
struct Emitter {
    spans: Vec<Span>,
    line: usize,
    column: usize,
}

impl Emitter {
    fn new() -> Self {
        Self {
            spans: Vec::new(),
            line: 0,
            column: 0,
        }
    }

    /// Emit text (which may contain newlines) as line-split spans.
    fn emit(&mut self, kind: TokenKind, text: &str) {
        let mut chunk = String::new();
        let mut chunk_line = self.line;
        let mut chunk_column = self.column;
        for ch in text.chars() {
            if ch == '\n' {
                if !chunk.is_empty() {
                    self.spans.push(Span {
                        kind,
                        line: chunk_line,
                        column: chunk_column,
                        text: std::mem::take(&mut chunk),
                    });
                }
                self.line += 1;
                self.column = 0;
                chunk_line = self.line;
                chunk_column = 0;
            } else {
                if chunk.is_empty() {
                    chunk_line = self.line;
                    chunk_column = self.column;
                }
                chunk.push(ch);
                self.column += 1;
            }
        }
        if !chunk.is_empty() {
            self.spans.push(Span {
                kind,
                line: chunk_line,
                column: chunk_column,
                text: chunk,
            });
        }
    }

    fn advance_whitespace(&mut self, ch: char) {
        if ch == '\n' {
            self.line += 1;
            self.column = 0;
        } else {
            self.column += 1;
        }
    }
}

fn peek(chars: &[char], index: usize, offset: usize) -> Option<char> {
    chars.get(index + offset).copied()
}

/// Highlight Rust source into line-split spans.
pub fn highlight_rust(source: &str) -> Vec<Span> {
    let chars: Vec<char> = source.chars().collect();
    let mut out = Emitter::new();
    let mut index = 0usize;

    while index < chars.len() {
        let ch = chars[index];

        // Whitespace: advance without emitting.
        if ch.is_whitespace() {
            out.advance_whitespace(ch);
            index += 1;
            continue;
        }

        // Line comment.
        if ch == '/' && peek(&chars, index, 1) == Some('/') {
            let start = index;
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            let text: String = chars[start..index].iter().collect();
            out.emit(TokenKind::Comment, &text);
            continue;
        }

        // Block comment (nested).
        if ch == '/' && peek(&chars, index, 1) == Some('*') {
            let start = index;
            let mut depth = 0usize;
            while index < chars.len() {
                if chars[index] == '/' && peek(&chars, index, 1) == Some('*') {
                    depth += 1;
                    index += 2;
                } else if chars[index] == '*' && peek(&chars, index, 1) == Some('/') {
                    depth = depth.saturating_sub(1);
                    index += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    index += 1;
                }
            }
            let text: String = chars[start..index].iter().collect();
            out.emit(TokenKind::Comment, &text);
            continue;
        }

        // Strings (normal, raw, byte) and char literals.
        if ch == '"' || ch == '\'' || ((ch == 'r' || ch == 'b') && starts_string(&chars, index)) {
            if let Some((end, kind)) = lex_string_or_char(&chars, index) {
                let text: String = chars[index..end].iter().collect();
                out.emit(kind, &text);
                index = end;
                continue;
            }
        }

        // Attribute: #[...] balanced until ']'.
        if ch == '#' && peek(&chars, index, 1) == Some('[') {
            let start = index;
            let mut depth = 0usize;
            while index < chars.len() {
                match chars[index] {
                    '[' => depth += 1,
                    ']' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            index += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                index += 1;
            }
            let text: String = chars[start..index].iter().collect();
            out.emit(TokenKind::Attribute, &text);
            continue;
        }

        // Lifetime ('a) - char literals were handled above.
        if ch == '\'' {
            let start = index;
            index += 1;
            while index < chars.len() && (chars[index].is_alphanumeric() || chars[index] == '_') {
                index += 1;
            }
            let text: String = chars[start..index].iter().collect();
            out.emit(TokenKind::Lifetime, &text);
            continue;
        }

        // Numbers.
        if ch.is_ascii_digit() {
            let start = index;
            while index < chars.len()
                && (chars[index].is_ascii_alphanumeric()
                    || chars[index] == '_'
                    || chars[index] == '.')
            {
                if chars[index] == '.'
                    && !chars
                        .get(index + 1)
                        .is_some_and(|next| next.is_ascii_digit())
                {
                    break;
                }
                index += 1;
            }
            let text: String = chars[start..index].iter().collect();
            out.emit(TokenKind::Number, &text);
            continue;
        }

        // Identifiers: keywords, macros, functions, types.
        if ch.is_alphabetic() || ch == '_' {
            let start = index;
            while index < chars.len() && (chars[index].is_alphanumeric() || chars[index] == '_') {
                index += 1;
            }
            let word: String = chars[start..index].iter().collect();
            let kind = if KEYWORDS.contains(&word.as_str()) {
                TokenKind::Keyword
            } else if peek(&chars, index, 0) == Some('!') && peek(&chars, index, 1) != Some('=') {
                TokenKind::Macro
            } else if word.chars().next().is_some_and(|c| c.is_uppercase()) {
                TokenKind::Type
            } else if peek(&chars, index, 0) == Some('(') {
                TokenKind::Function
            } else {
                TokenKind::Identifier
            };
            out.emit(kind, &word);
            continue;
        }

        // Operators.
        if "+-*/%=<>!&|^~?".contains(ch) {
            let start = index;
            while index < chars.len() && "+-*/%=<>!&|^~?".contains(chars[index]) {
                if chars[index] == '/' && matches!(peek(&chars, index, 1), Some('/') | Some('*')) {
                    break;
                }
                index += 1;
            }
            if index == start {
                index += 1;
                out.emit(TokenKind::Operator, "/");
            } else {
                let text: String = chars[start..index].iter().collect();
                out.emit(TokenKind::Operator, &text);
            }
            continue;
        }

        // Punctuation and anything else.
        let kind = if "()[]{}.,;:".contains(ch) {
            TokenKind::Punctuation
        } else {
            TokenKind::Identifier
        };
        out.emit(kind, &ch.to_string());
        index += 1;
    }

    out.spans
}

fn starts_string(chars: &[char], index: usize) -> bool {
    match chars[index] {
        'r' => matches!(chars.get(index + 1), Some('"') | Some('#'))
            || (chars.get(index + 1) == Some(&'b') && chars.get(index + 2) == Some(&'"')),
        'b' => matches!(chars.get(index + 1), Some('"') | Some('\'') | Some('r')),
        _ => false,
    }
}

/// Lex a string or char literal starting at `index`; returns `(end, kind)`.
fn lex_string_or_char(chars: &[char], index: usize) -> Option<(usize, TokenKind)> {
    let mut i = index;
    if chars[i] == 'b' {
        i += 1;
    }

    // Raw string: r"..." or r#"..."# (optionally br#"..."#).
    if chars.get(i) == Some(&'r') {
        i += 1;
        let mut hashes = 0usize;
        while chars.get(i) == Some(&'#') {
            hashes += 1;
            i += 1;
        }
        if chars.get(i) != Some(&'"') {
            return None;
        }
        i += 1;
        while i < chars.len() {
            if chars[i] == '"' {
                let closes = (1..=hashes).all(|h| chars.get(i + h) == Some(&'#'));
                if closes {
                    return Some((i + 1 + hashes, TokenKind::String));
                }
            }
            i += 1;
        }
        return Some((chars.len(), TokenKind::String));
    }

    match chars.get(i) {
        Some('"') => {
            i += 1;
            while i < chars.len() {
                match chars[i] {
                    '\\' => i += 2,
                    '"' => return Some((i + 1, TokenKind::String)),
                    '\n' => return Some((i, TokenKind::String)),
                    _ => i += 1,
                }
            }
            Some((chars.len(), TokenKind::String))
        }
        Some('\'') => {
            i += 1;
            // A char literal is `'x'` or an escape like `'\n'` / `'\u{1F}'`.
            // Anything else (`'a` in a lifetime) is not a char literal.
            match chars.get(i) {
                Some('\\') => {
                    let mut j = i + 1;
                    if chars.get(j) == Some(&'u') && chars.get(j + 1) == Some(&'{') {
                        j += 2;
                        while j < chars.len() && chars[j] != '}' {
                            j += 1;
                        }
                        j += 1;
                    } else {
                        j += 2; // backslash + escaped char
                    }
                    match chars.get(j) {
                        Some('\'') => Some((j + 1, TokenKind::Char)),
                        _ => None,
                    }
                }
                Some(_) if chars.get(i + 1) == Some(&'\'') => Some((i + 2, TokenKind::Char)),
                _ => None,
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line_text(spans: &[Span], line: usize) -> String {
        spans
            .iter()
            .filter(|span| span.line == line)
            .map(|span| span.text.as_str())
            .collect()
    }

    #[test]
    fn classifies_keywords_functions_macros_types() {
        let spans = highlight_rust("fn main() { let x = Some(42); println!(\"hi\"); }");
        assert!(spans.iter().any(|s| s.kind == TokenKind::Keyword && s.text == "fn"));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Function && s.text == "main"));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Macro && s.text == "println"));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Type && s.text == "Some"));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Number && s.text == "42"));
        assert!(spans.iter().any(|s| s.kind == TokenKind::String && s.text == "\"hi\""));
    }

    #[test]
    fn multiline_tokens_are_split_per_line() {
        let spans = highlight_rust("/* first\nsecond */\nlet x = 1;");
        assert!(spans.iter().all(|span| !span.text.contains('\n')));
        assert_eq!(line_text(&spans, 0), "/* first");
        assert_eq!(line_text(&spans, 1), "second */");
        // Whitespace between tokens carries no color and is not emitted.
        assert_eq!(line_text(&spans, 2), "letx=1;");

        let multi = "let x = r#\"line one\nline two\"#;";
        let spans = highlight_rust(multi);
        assert_eq!(line_text(&spans, 0), "letx=r#\"line one");
        assert_eq!(line_text(&spans, 1), "line two\"#;");
    }

    #[test]
    fn distinguishes_lifetimes_and_chars() {
        let spans = highlight_rust("fn f<'a>(x: &'a str) -> char { 'x' }");
        assert!(spans.iter().any(|s| s.kind == TokenKind::Lifetime && s.text == "'a"));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Char && s.text == "'x'"));
    }

    #[test]
    fn nested_block_comments() {
        let spans = highlight_rust("/* outer /* inner */ still */ let x = 1;");
        let comments: Vec<_> = spans
            .iter()
            .filter(|s| s.kind == TokenKind::Comment)
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(comments.join(""), "/* outer /* inner */ still */");
        assert!(spans.iter().any(|s| s.kind == TokenKind::Keyword && s.text == "let"));
    }

    #[test]
    fn columns_reconstruct_source() {
        let source = "fn main() {\n    let name = \"Rust\";\n    // comment\n}\n";
        let spans = highlight_rust(source);
        let lines: Vec<&str> = source.lines().collect();
        for span in &spans {
            let line = lines.get(span.line).copied().unwrap_or_default();
            let start: usize = line.chars().take(span.column).map(char::len_utf8).sum();
            let end = start + span.text.len();
            assert!(
                line.get(start..end) == Some(span.text.as_str()),
                "span {span:?} does not match line {line:?}"
            );
        }
    }

    #[test]
    fn raw_strings_and_byte_strings() {
        let spans = highlight_rust("let a = r#\"raw \"quoted\" text\"#; let b = b\"bytes\";");
        assert_eq!(
            spans.iter().filter(|s| s.kind == TokenKind::String).count(),
            2
        );
    }

    #[test]
    fn attributes() {
        let spans = highlight_rust("#[derive(Debug)]\nstruct Foo;");
        assert!(
            spans
                .iter()
                .any(|s| s.kind == TokenKind::Attribute && s.text == "#[derive(Debug)]")
        );
    }
}
