//! Completion runs on every keystroke, on the UI thread: it must never panic,
//! whatever the text and wherever the cursor.
//!
//! Every case of the completion corpus, with awkward text typed at its cursor
//! (characters that change length when uppercased, unclosed quotes and
//! brackets, a statement starting after a blank line), is completed at the
//! byte offsets around it, including offsets inside a character. (A wider
//! fuzz, millions of calls at every offset, is run by hand before releases.)

use std::fs;
use std::path::Path;

use sqlview_sql::Dialect;
use sqlview_sql::complete::{Knowledge, complete};

/// Text typed at the cursor that once broke completion, or nearly did.
const AWKWARD: &[&str] = &[
    "é",
    "ı",
    "ﬁ",
    "ŉ",
    "\"é",
    "'é",
    "[é",
    "`é",
    "E'",
    "$a$",
    "/*",
    "--",
    ";",
    "(",
    ")",
    "\n\nUPDATE ",
];

#[test]
fn completion_never_panics() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/completion");
    let known = Knowledge::default();
    let mut calls = 0;
    for entry in fs::read_dir(directory).expect("tests/completion exists") {
        let text = fs::read_to_string(entry.expect("readable").path()).expect("readable");
        let dialect = if text.contains("dialect sqlite") {
            Dialect::Sqlite
        } else {
            Dialect::Postgres
        };
        for case in text
            .lines()
            .filter(|line| line.contains('|') && is_case(line))
        {
            let case = case.replace("\\n", "\n");
            let cursor = case.find('|').expect("checked");
            for awkward in AWKWARD {
                let text = format!("{}{awkward}{}", &case[..cursor], &case[cursor + 1..]);
                let around =
                    cursor.saturating_sub(4)..=(cursor + awkward.len() + 4).min(text.len());
                for offset in around.chain([0, text.len()]) {
                    complete(&text, offset, &known, dialect);
                    calls += 1;
                }
            }
        }
    }
    assert!(calls > 0);
}

/// Whether a corpus line is a case, not a schema line, a check or a comment.
fn is_case(line: &str) -> bool {
    let not_a_case = ["#", "table ", "view ", "function ", "dialect "];
    !not_a_case.iter().any(|prefix| line.starts_with(prefix))
        && ![
            "first: ",
            "top: ",
            "has: ",
            "not: ",
            "exactly: ",
            "gap: ",
            "ran: ",
        ]
        .iter()
        .any(|check| line.starts_with(check))
}
