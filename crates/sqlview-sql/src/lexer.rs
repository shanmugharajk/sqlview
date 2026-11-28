//! Splits SQL text into tokens.
//!
//! The lexer never fails. Text it doesn't recognise becomes an `Unknown`
//! token, and an unterminated string, comment or quoted name runs to the end
//! of the text, which is exactly what an editor needs while you're typing.

use std::ops::Range;

use crate::Dialect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Whitespace,
    /// `-- …` up to the end of the line.
    LineComment,
    /// `/* … */`. Postgres allows them to nest; SQLite doesn't.
    BlockComment,
    /// `'…'`, Postgres `E'…'`, and Postgres `$tag$ … $tag$`.
    String,
    /// `"name"`, and in SQLite also `` `name` `` and `[name]`.
    QuotedIdentifier,
    Number,
    /// A keyword or an unquoted name. Use [`crate::is_keyword`] to tell them apart.
    Word,
    /// A bind parameter: `?`, `?1`, `:name`, `@name`, `$name` (SQLite) or `$1` (Postgres).
    Parameter,
    /// Operators such as `=`, `<>`, `||`, `::` and `->>`.
    Operator,
    OpenParen,
    CloseParen,
    Comma,
    Semicolon,
    Dot,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    /// Byte range in the source text.
    pub range: Range<usize>,
}

impl Token {
    /// Whether the token carries no meaning: whitespace or a comment.
    pub fn is_trivia(&self) -> bool {
        matches!(
            self.kind,
            TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment
        )
    }
}

/// Splits `text` into tokens that cover it completely, in order.
pub fn tokenize(text: &str, dialect: Dialect) -> Vec<Token> {
    let mut lexer = Lexer {
        text,
        bytes: text.as_bytes(),
        position: 0,
        dialect,
    };
    let mut tokens = Vec::new();
    while lexer.position < text.len() {
        let start = lexer.position;
        let kind = lexer.next_kind();
        tokens.push(Token {
            kind,
            range: start..lexer.position,
        });
    }
    tokens
}

const OPERATOR_CHARS: &[u8] = b"+-*/<>=~!@#%^&|`?:";

struct Lexer<'a> {
    text: &'a str,
    bytes: &'a [u8],
    position: usize,
    dialect: Dialect,
}

impl Lexer<'_> {
    /// Reads one token starting at `self.position` and returns its kind,
    /// leaving `self.position` just past it.
    fn next_kind(&mut self) -> TokenKind {
        let current = self.bytes[self.position];
        let next = self.peek(1);
        match current {
            b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' => self.whitespace(),
            b'-' if next == Some(b'-') => self.line_comment(),
            b'/' if next == Some(b'*') => self.block_comment(),
            b'\'' => self.quoted(b'\'', TokenKind::String),
            b'"' => self.quoted(b'"', TokenKind::QuotedIdentifier),
            b'`' if self.dialect.has_bracket_and_backtick_identifiers() => {
                self.quoted(b'`', TokenKind::QuotedIdentifier)
            }
            b'[' if self.dialect.has_bracket_and_backtick_identifiers() => self.bracketed_name(),
            b'e' | b'E' if self.dialect == Dialect::Postgres && next == Some(b'\'') => {
                self.position += 1;
                self.escape_string()
            }
            b'$' => self.dollar(),
            b'0'..=b'9' => self.number(),
            b'.' if next.is_some_and(|byte| byte.is_ascii_digit()) => self.number(),
            b'?' => self.question_mark(),
            b':' | b'@' if self.dialect == Dialect::Sqlite && next.is_some_and(is_word_start) => {
                self.position += 1;
                self.skip_while(is_word_byte);
                TokenKind::Parameter
            }
            b'(' => self.single(TokenKind::OpenParen),
            b')' => self.single(TokenKind::CloseParen),
            b',' => self.single(TokenKind::Comma),
            b';' => self.single(TokenKind::Semicolon),
            b'.' => self.single(TokenKind::Dot),
            byte if is_word_start(byte) => {
                self.skip_while(is_word_byte);
                TokenKind::Word
            }
            byte if OPERATOR_CHARS.contains(&byte) => self.operator(),
            _ => {
                self.skip_one_char();
                TokenKind::Unknown
            }
        }
    }

    fn peek(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.position + offset).copied()
    }

    fn single(&mut self, kind: TokenKind) -> TokenKind {
        self.position += 1;
        kind
    }

    fn skip_while(&mut self, keep_going: impl Fn(u8) -> bool) {
        while self.position < self.bytes.len() && keep_going(self.bytes[self.position]) {
            self.position += 1;
        }
    }

    fn skip_one_char(&mut self) {
        let char_len = self.text[self.position..]
            .chars()
            .next()
            .map_or(1, char::len_utf8);
        self.position += char_len;
    }

    fn whitespace(&mut self) -> TokenKind {
        self.skip_while(|byte| byte.is_ascii_whitespace());
        TokenKind::Whitespace
    }

    fn line_comment(&mut self) -> TokenKind {
        self.skip_while(|byte| byte != b'\n');
        TokenKind::LineComment
    }

    fn block_comment(&mut self) -> TokenKind {
        let nests = self.dialect == Dialect::Postgres;
        let mut depth = 0;
        while self.position < self.bytes.len() {
            if self.bytes[self.position..].starts_with(b"/*") && (depth == 0 || nests) {
                depth += 1;
                self.position += 2;
            } else if self.bytes[self.position..].starts_with(b"*/") {
                depth -= 1;
                self.position += 2;
                if depth == 0 {
                    break;
                }
            } else {
                self.position += 1;
            }
        }
        TokenKind::BlockComment
    }

    /// A run quoted with `quote`, where a doubled quote stands for itself.
    fn quoted(&mut self, quote: u8, kind: TokenKind) -> TokenKind {
        self.position += 1;
        while self.position < self.bytes.len() {
            if self.bytes[self.position] == quote {
                if self.peek(1) == Some(quote) {
                    self.position += 2;
                    continue;
                }
                self.position += 1;
                break;
            }
            self.position += 1;
        }
        kind
    }

    /// Postgres `E'…'`, where a backslash escapes the next character.
    fn escape_string(&mut self) -> TokenKind {
        self.position += 1;
        while self.position < self.bytes.len() {
            match self.bytes[self.position] {
                b'\\' => self.position += 2,
                b'\'' if self.peek(1) == Some(b'\'') => self.position += 2,
                b'\'' => {
                    self.position += 1;
                    break;
                }
                _ => self.position += 1,
            }
        }
        self.position = self.position.min(self.bytes.len());
        TokenKind::String
    }

    fn bracketed_name(&mut self) -> TokenKind {
        self.skip_while(|byte| byte != b']');
        self.position = (self.position + 1).min(self.bytes.len());
        TokenKind::QuotedIdentifier
    }

    /// `$1` parameters, SQLite `$name` parameters, or Postgres `$tag$` strings.
    fn dollar(&mut self) -> TokenKind {
        if self.dialect.has_dollar_quoted_strings()
            && let Some(tag_len) = self.dollar_quote_tag_len()
        {
            let tag = &self.bytes[self.position..self.position + tag_len];
            let body_start = self.position + tag_len;
            self.position = match find(&self.bytes[body_start..], tag) {
                Some(offset) => body_start + offset + tag_len,
                None => self.bytes.len(),
            };
            return TokenKind::String;
        }
        self.position += 1;
        match self.dialect {
            Dialect::Postgres => self.skip_while(|byte| byte.is_ascii_digit()),
            Dialect::Sqlite => self.skip_while(is_word_byte),
        }
        TokenKind::Parameter
    }

    /// The length of a `$tag$` opener at the current position, if there is one.
    fn dollar_quote_tag_len(&self) -> Option<usize> {
        let rest = &self.bytes[self.position + 1..];
        let tag_len = rest
            .iter()
            .take_while(|&&byte| is_dollar_tag_byte(byte))
            .count();
        let starts_with_digit = rest.first().is_some_and(u8::is_ascii_digit);
        (rest.get(tag_len) == Some(&b'$') && !starts_with_digit).then_some(tag_len + 2)
    }

    fn number(&mut self) -> TokenKind {
        if self.bytes[self.position..].starts_with(b"0x")
            || self.bytes[self.position..].starts_with(b"0X")
        {
            self.position += 2;
            self.skip_while(|byte| byte.is_ascii_hexdigit());
            return TokenKind::Number;
        }
        self.skip_while(|byte| byte.is_ascii_digit() || byte == b'_');
        if self.peek(0) == Some(b'.') {
            self.position += 1;
            self.skip_while(|byte| byte.is_ascii_digit() || byte == b'_');
        }
        if matches!(self.peek(0), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(self.peek(1), Some(b'+' | b'-')));
            if self
                .peek(1 + sign)
                .is_some_and(|byte| byte.is_ascii_digit())
            {
                self.position += 1 + sign;
                self.skip_while(|byte| byte.is_ascii_digit());
            }
        }
        TokenKind::Number
    }

    fn question_mark(&mut self) -> TokenKind {
        if self.dialect == Dialect::Sqlite {
            self.position += 1;
            self.skip_while(|byte| byte.is_ascii_digit());
            TokenKind::Parameter
        } else {
            // Postgres uses `?` only in operators such as `?|` for JSON.
            self.operator()
        }
    }

    fn operator(&mut self) -> TokenKind {
        let start = self.position;
        while self.position < self.bytes.len()
            && OPERATOR_CHARS.contains(&self.bytes[self.position])
        {
            // A comment or a SQLite parameter can follow an operator with no space: `a=?1`, `a--x`.
            let rest = &self.bytes[self.position..];
            let starts_comment = rest.starts_with(b"--") || rest.starts_with(b"/*");
            if self.position > start && (starts_comment || self.starts_sqlite_parameter()) {
                break;
            }
            self.position += 1;
        }
        TokenKind::Operator
    }

    /// Whether a SQLite parameter (`?`, `?1`, `:name`, `@name`) starts here.
    fn starts_sqlite_parameter(&self) -> bool {
        if self.dialect != Dialect::Sqlite {
            return false;
        }
        match self.bytes[self.position] {
            b'?' => true,
            b':' | b'@' => self.peek(1).is_some_and(is_word_start),
            _ => false,
        }
    }
}

fn is_word_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte >= 0x80
}

fn is_word_byte(byte: u8) -> bool {
    is_word_start(byte) || byte.is_ascii_digit() || byte == b'$'
}

/// A `$tag$` tag is a name without `$` in it, possibly empty (`$$`).
fn is_dollar_tag_byte(byte: u8) -> bool {
    is_word_start(byte) || byte.is_ascii_digit()
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str, dialect: Dialect) -> Vec<(TokenKind, &str)> {
        tokenize(text, dialect)
            .into_iter()
            .filter(|token| token.kind != TokenKind::Whitespace)
            .map(|token| (token.kind, &text[token.range]))
            .collect()
    }

    #[test]
    fn simple_select() {
        assert_eq!(
            kinds("SELECT u.id, 'it''s' FROM users u;", Dialect::Sqlite),
            vec![
                (TokenKind::Word, "SELECT"),
                (TokenKind::Word, "u"),
                (TokenKind::Dot, "."),
                (TokenKind::Word, "id"),
                (TokenKind::Comma, ","),
                (TokenKind::String, "'it''s'"),
                (TokenKind::Word, "FROM"),
                (TokenKind::Word, "users"),
                (TokenKind::Word, "u"),
                (TokenKind::Semicolon, ";"),
            ]
        );
    }

    #[test]
    fn postgres_dollar_quoted_body_is_one_string() {
        let sql = "CREATE FUNCTION f() RETURNS int AS $body$ SELECT 1; $body$ LANGUAGE sql";
        let strings: Vec<_> = kinds(sql, Dialect::Postgres)
            .into_iter()
            .filter(|(kind, _)| *kind == TokenKind::String)
            .collect();
        assert_eq!(
            strings,
            vec![(TokenKind::String, "$body$ SELECT 1; $body$")]
        );
    }

    #[test]
    fn postgres_parameters_casts_and_escape_strings() {
        assert_eq!(
            kinds("$1::int || E'a\\'b'", Dialect::Postgres),
            vec![
                (TokenKind::Parameter, "$1"),
                (TokenKind::Operator, "::"),
                (TokenKind::Word, "int"),
                (TokenKind::Operator, "||"),
                (TokenKind::String, "E'a\\'b'"),
            ]
        );
    }

    #[test]
    fn sqlite_identifier_quotes_and_parameters() {
        assert_eq!(
            kinds("[my table] `x` :name ?2", Dialect::Sqlite),
            vec![
                (TokenKind::QuotedIdentifier, "[my table]"),
                (TokenKind::QuotedIdentifier, "`x`"),
                (TokenKind::Parameter, ":name"),
                (TokenKind::Parameter, "?2"),
            ]
        );
    }

    #[test]
    fn sqlite_parameters_right_after_operators() {
        assert_eq!(
            kinds("a=?1 AND b>=:name", Dialect::Sqlite),
            vec![
                (TokenKind::Word, "a"),
                (TokenKind::Operator, "="),
                (TokenKind::Parameter, "?1"),
                (TokenKind::Word, "AND"),
                (TokenKind::Word, "b"),
                (TokenKind::Operator, ">="),
                (TokenKind::Parameter, ":name"),
            ]
        );
        // Postgres `::` casts and `?|` JSON operators stay operators.
        assert_eq!(
            kinds("x::int", Dialect::Postgres)[1],
            (TokenKind::Operator, "::")
        );
        assert_eq!(
            kinds("j ?| k", Dialect::Postgres)[1],
            (TokenKind::Operator, "?|")
        );
    }

    #[test]
    fn numbers() {
        let numbers: Vec<_> = kinds("1 1.5 .5 1e10 2.5E-3 0xFF", Dialect::Sqlite)
            .into_iter()
            .map(|(_, text)| text)
            .collect();
        assert_eq!(numbers, vec!["1", "1.5", ".5", "1e10", "2.5E-3", "0xFF"]);
    }

    #[test]
    fn comments() {
        assert_eq!(
            kinds("a -- note\n/* x /* y */ z */ b", Dialect::Postgres),
            vec![
                (TokenKind::Word, "a"),
                (TokenKind::LineComment, "-- note"),
                (TokenKind::BlockComment, "/* x /* y */ z */"),
                (TokenKind::Word, "b"),
            ]
        );
        // SQLite comments don't nest.
        assert_eq!(
            kinds("/* x /* y */ z", Dialect::Sqlite),
            vec![
                (TokenKind::BlockComment, "/* x /* y */"),
                (TokenKind::Word, "z")
            ]
        );
    }

    #[test]
    fn unterminated_things_run_to_the_end() {
        assert_eq!(
            kinds("SELECT 'abc", Dialect::Sqlite),
            vec![(TokenKind::Word, "SELECT"), (TokenKind::String, "'abc")]
        );
        assert_eq!(
            kinds("$$ body", Dialect::Postgres),
            vec![(TokenKind::String, "$$ body")]
        );
        assert_eq!(
            kinds("/* open", Dialect::Sqlite),
            vec![(TokenKind::BlockComment, "/* open")]
        );
    }

    #[test]
    fn tokens_cover_any_input_exactly() {
        let samples = [
            "SELECT * FROM t WHERE a <> 'x' -- c",
            "\u{1F600} ünïcode \"naïve\" 'ok'",
            "E'\\",
            "$a",
            "[",
            "0x",
            "1e",
            "?",
            ":::",
            "",
        ];
        for sample in samples {
            for dialect in [Dialect::Sqlite, Dialect::Postgres] {
                let tokens = tokenize(sample, dialect);
                let mut expected_start = 0;
                for token in &tokens {
                    assert_eq!(token.range.start, expected_start, "{sample:?}");
                    assert!(token.range.end > token.range.start, "{sample:?}");
                    expected_start = token.range.end;
                }
                assert_eq!(expected_start, sample.len(), "{sample:?}");
            }
        }
    }
}
