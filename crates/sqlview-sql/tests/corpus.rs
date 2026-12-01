//! The completion corpus: every case in `tests/completion/*.cases`, scored.
//!
//! Each file starts with the schema it runs against, then lists cases:
//!
//! ```text
//! table sales.orders: id int pk, customer_id int -> public.customers(id), status text in(pending|paid)
//!
//! == Joins
//! # What the case checks.
//! SELECT * FROM sales.orders o JOIN |
//! first: customers c ON c.id = o.customer_id
//! ```
//!
//! Keys to a table with a composite primary key, one per column, that together
//! cover it are read as one composite key.
//!
//! A view can carry its definition: `view ns.name: columns := SELECT …`, and
//! `function ns.name(arguments) -> result` adds a function.
//!
//! `|` marks the cursor and `\n` a line break. A case holds one or more checks:
//!
//! - `first: X`   the top suggestion is X
//! - `top: X`     X is among the first three
//! - `has: X`     X is offered somewhere
//! - `not: X`     X is not offered
//! - `exactly: A, B, C`  the whole menu, in order
//! - `none`       no menu at all
//! - `wants: A, B` what the menu is made of, in gather order, read before
//!   any ranking: `columns`, `members(o)`, `expected(BY)`,
//!   `nothing`. A case failing its `wants:` misread the position; one
//!   passing it but failing the rest misordered or misfilled the menu.
//! - `gap: why`   a known gap: reported, but doesn't fail the run
//!
//! A case can also say what the person typing has run before, one statement
//! per `ran:` line (`ran: SELECT status FROM orders`), to check how names
//! they use rank. Without one, nothing has been run.
//!
//! `cargo test -p sqlview-sql --test corpus -- --nocapture` prints the scorecard;
//! with `SHOW_GAPS=1`, also what each known gap gets today.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use sqlview_sql::Dialect;
use sqlview_sql::complete::{Knowledge, Suggestion, complete, wanted};
use sqlview_sql::schema::{
    ColumnInfo, ForeignKey, Function, Namespace, Relation, RelationKind, Schema,
};
use sqlview_sql::usage::Usage;

#[test]
fn completion_corpus() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/completion");
    let mut files: Vec<_> = fs::read_dir(&directory)
        .expect("tests/completion exists")
        .map(|entry| entry.expect("readable").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "cases")
        })
        .collect();
    files.sort();

    // `SHOW_GAPS=1` also prints what each known gap gets today.
    let show_gaps = std::env::var_os("SHOW_GAPS").is_some();
    let mut report = String::new();
    let mut unexpected = Vec::new();
    let (mut passed, mut total) = (0, 0);
    for path in files {
        let corpus = Corpus::parse(&fs::read_to_string(&path).expect("readable"));
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        for section in &corpus.sections {
            let results: Vec<(&Case, Vec<String>)> = section
                .cases
                .iter()
                .map(|case| (case, case.failures(&corpus)))
                .collect();
            let section_passed = results
                .iter()
                .filter(|(_, failures)| failures.is_empty())
                .count();
            passed += section_passed;
            total += results.len();
            let _ = writeln!(
                report,
                "{:>3}/{:<3} {name} · {}",
                section_passed,
                results.len(),
                section.title
            );
            for (case, failures) in results {
                match (&case.gap, failures.is_empty()) {
                    (Some(gap), false) => {
                        let _ = writeln!(report, "        gap  {}  ({gap})", case.display());
                        if show_gaps {
                            let _ = writeln!(
                                report,
                                "             {}",
                                failures.join("\n             ")
                            );
                        }
                    }
                    (Some(_), true) => unexpected.push(format!(
                        "{name}:{}: {} now passes; drop its `gap:` line",
                        case.line,
                        case.display()
                    )),
                    (None, false) => unexpected.push(format!(
                        "{name}:{}: {}\n    {}",
                        case.line,
                        case.display(),
                        failures.join("\n    ")
                    )),
                    (None, true) => {}
                }
            }
        }
    }
    println!("{report}\n{passed}/{total} cases pass");
    assert!(unexpected.is_empty(), "\n{}\n", unexpected.join("\n\n"));
}

/// `PROBE=path/to/file.cases cargo test -p sqlview-sql --test corpus probe -- --nocapture`
/// prints what the menu wants and its first ten suggestions at each case's
/// cursor, to see what a position gets today before writing a case for it.
/// A suggestion that inserts something other than its label shows both:
/// `label → insert`. With `PROBE_WHY=1`, each suggestion is on a line of its
/// own with its sort key: how well it matched, its reasons, its kind.
#[test]
fn probe() {
    let Some(path) = std::env::var_os("PROBE") else {
        return;
    };
    let why = std::env::var_os("PROBE_WHY").is_some();
    let corpus = Corpus::parse(&fs::read_to_string(path).expect("readable"));
    for case in corpus.sections.iter().flat_map(|section| &section.cases) {
        if why {
            println!("{}\n    wants: {}", case.display(), case.wanted(&corpus));
            for suggestion in case.suggestions(&corpus).into_iter().take(10) {
                println!("    {:<40} {}", suggestion.label, suggestion.why());
            }
            continue;
        }
        let shown: Vec<String> = case
            .suggestions(&corpus)
            .into_iter()
            .take(10)
            .map(|suggestion| {
                if suggestion.insert == suggestion.label {
                    suggestion.label
                } else {
                    format!("{} → {}", suggestion.label, suggestion.insert)
                }
            })
            .collect();
        println!(
            "{}\n    wants: {}\n    {}",
            case.display(),
            case.wanted(&corpus),
            shown.join("  ·  ")
        );
    }
}

struct Corpus {
    dialect: Dialect,
    schema: Arc<Schema>,
    sections: Vec<Section>,
}

struct Section {
    title: String,
    cases: Vec<Case>,
}

struct Case {
    line: usize,
    sql: String,
    checks: Vec<Check>,
    gap: Option<String>,
    /// The statements the person typing ran before.
    ran: Vec<String>,
}

/// A line under a case.
enum CaseLine {
    Check(Check),
    Gap(String),
    Ran(String),
}

enum Check {
    First(String),
    Top(String),
    Has(String),
    Not(String),
    Exactly(Vec<String>),
    Nothing,
    Wants(String),
}

impl Corpus {
    fn parse(text: &str) -> Corpus {
        let mut schema = Schema::default();
        let mut corpus = Corpus {
            dialect: Dialect::Postgres,
            schema: Arc::default(),
            sections: Vec::new(),
        };
        for (index, line) in text.lines().enumerate() {
            let line_number = index + 1;
            let line = line.trim_end();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(dialect) = line.strip_prefix("dialect ") {
                corpus.dialect = match dialect {
                    "sqlite" => Dialect::Sqlite,
                    _ => Dialect::Postgres,
                };
            } else if let Some(table) = line.strip_prefix("table ") {
                add_relation(&mut schema, table, RelationKind::Table);
            } else if let Some(function) = line.strip_prefix("function ") {
                add_function(&mut schema, function);
            } else if let Some(view) = line.strip_prefix("view ") {
                // `view ns.name: columns := SELECT …` gives it a definition.
                let (spec, definition) = match view.split_once(" := ") {
                    Some((spec, definition)) => (spec, Some(definition.to_string())),
                    None => (view, None),
                };
                add_relation(&mut schema, spec, RelationKind::View);
                if let Some(namespace) = schema
                    .namespaces
                    .iter_mut()
                    .find(|namespace| spec.trim().starts_with(&format!("{}.", namespace.name)))
                {
                    namespace
                        .relations
                        .last_mut()
                        .expect("just added")
                        .definition = definition;
                }
            } else if let Some(title) = line.strip_prefix("== ") {
                corpus.sections.push(Section {
                    title: title.to_string(),
                    cases: Vec::new(),
                });
            } else if let Some(case_line) = CaseLine::parse(line) {
                let case = corpus
                    .sections
                    .last_mut()
                    .and_then(|section| section.cases.last_mut())
                    .unwrap_or_else(|| panic!("line {line_number}: a check before any case"));
                match case_line {
                    CaseLine::Check(check) => case.checks.push(check),
                    CaseLine::Gap(gap) => case.gap = Some(gap),
                    CaseLine::Ran(sql) => case.ran.push(sql),
                }
            } else {
                let section = corpus.sections.last_mut().unwrap_or_else(|| {
                    panic!("line {line_number}: a case before any `==` section")
                });
                assert!(
                    line.contains('|'),
                    "line {line_number}: a case needs a `|` for the cursor: {line}"
                );
                section.cases.push(Case {
                    line: line_number,
                    sql: line.replace("\\n", "\n"),
                    checks: Vec::new(),
                    gap: None,
                    ran: Vec::new(),
                });
            }
        }
        merge_composite_keys(&mut schema);
        corpus.schema = Arc::new(schema);
        corpus
    }
}

/// The schema format has one key per column. Keys from one table to another
/// that together cover the other's composite primary key are one key.
fn merge_composite_keys(schema: &mut Schema) {
    let primary_keys: Vec<(String, String, Vec<String>)> = schema
        .namespaces
        .iter()
        .flat_map(|namespace| {
            namespace.relations.iter().map(|relation| {
                (
                    namespace.name.clone(),
                    relation.name.clone(),
                    relation.primary_key.clone(),
                )
            })
        })
        .collect();
    for relation in schema
        .namespaces
        .iter_mut()
        .flat_map(|namespace| &mut namespace.relations)
    {
        for (namespace, name, primary_key) in &primary_keys {
            if primary_key.len() < 2 {
                continue;
            }
            let (to_it, others): (Vec<ForeignKey>, Vec<ForeignKey>) =
                relation.foreign_keys.drain(..).partition(|key| {
                    &key.referenced_namespace == namespace && &key.referenced_relation == name
                });
            relation.foreign_keys = others;
            let covered: Vec<&String> = to_it
                .iter()
                .flat_map(|key| &key.referenced_columns)
                .collect();
            if to_it.len() > 1 && primary_key.iter().all(|column| covered.contains(&column)) {
                relation.foreign_keys.push(ForeignKey {
                    columns: to_it.iter().flat_map(|key| key.columns.clone()).collect(),
                    referenced_namespace: namespace.clone(),
                    referenced_relation: name.clone(),
                    referenced_columns: to_it
                        .into_iter()
                        .flat_map(|key| key.referenced_columns)
                        .collect(),
                });
            } else {
                relation.foreign_keys.extend(to_it);
            }
        }
    }
}

/// `schema.name(arguments) -> result`
fn add_function(schema: &mut Schema, spec: &str) {
    let (qualified, rest) = spec.split_once('(').expect("`name(arguments) -> result`");
    let (arguments, result) = rest.split_once(") -> ").expect("`) -> result`");
    let (namespace, name) = qualified.trim().split_once('.').expect("schema.name");
    let function = Function {
        name: name.to_string(),
        arguments: arguments.to_string(),
        result: result.trim().to_string(),
        definition: None,
    };
    match schema
        .namespaces
        .iter_mut()
        .find(|existing| existing.name == namespace)
    {
        Some(existing) => existing.functions.push(function),
        None => schema.namespaces.push(Namespace {
            name: namespace.to_string(),
            relations: Vec::new(),
            functions: vec![function],
            objects: Vec::new(),
        }),
    }
}

/// `schema.name: col type [pk] [-> schema.table(col)], …`
fn add_relation(schema: &mut Schema, spec: &str, kind: RelationKind) {
    let (qualified, columns) = spec.split_once(':').expect("`name: columns`");
    let (namespace, name) = qualified.trim().split_once('.').expect("schema.name");
    let mut relation = Relation {
        name: name.to_string(),
        kind,
        columns: Vec::new(),
        primary_key: Vec::new(),
        foreign_keys: Vec::new(),
        definition: None,
    };
    for column in columns.split(',') {
        let (column, reference) = match column.split_once("->") {
            Some((column, reference)) => (column, Some(reference.trim())),
            None => (column, None),
        };
        let mut words = column.split_whitespace();
        let column_name = words.next().expect("a column name").to_string();
        let type_name = words.next().unwrap_or("text").to_string();
        let mut values = Vec::new();
        for word in words {
            if word == "pk" {
                relation.primary_key.push(column_name.clone());
            } else if let Some(listed) = word.strip_prefix("in(") {
                values = listed
                    .trim_end_matches(')')
                    .split('|')
                    .map(str::to_string)
                    .collect();
            }
        }
        if let Some(reference) = reference {
            let (table, referenced) = reference.split_once('(').expect("schema.table(col)");
            let (referenced_namespace, referenced_relation) =
                table.split_once('.').expect("schema.table");
            relation.foreign_keys.push(ForeignKey {
                columns: vec![column_name.clone()],
                referenced_namespace: referenced_namespace.to_string(),
                referenced_relation: referenced_relation.to_string(),
                referenced_columns: vec![referenced.trim_end_matches(')').to_string()],
            });
        }
        relation.columns.push(ColumnInfo {
            name: column_name,
            type_name,
            nullable: true,
            values,
        });
    }
    match schema
        .namespaces
        .iter_mut()
        .find(|existing| existing.name == namespace)
    {
        Some(existing) => existing.relations.push(relation),
        None => schema.namespaces.push(Namespace {
            functions: Vec::new(),
            objects: Vec::new(),
            name: namespace.to_string(),
            relations: vec![relation],
        }),
    }
}

impl CaseLine {
    /// A line under a case, or `None` if the line isn't one.
    fn parse(line: &str) -> Option<CaseLine> {
        if line == "none" {
            return Some(CaseLine::Check(Check::Nothing));
        }
        let (keyword, value) = line.split_once(": ")?;
        let value = value.to_string();
        let check = match keyword {
            "first" => Check::First(value),
            "top" => Check::Top(value),
            "has" => Check::Has(value),
            "not" => Check::Not(value),
            "exactly" => Check::Exactly(value.split(", ").map(str::to_string).collect()),
            "wants" => Check::Wants(value),
            "gap" => return Some(CaseLine::Gap(value)),
            "ran" => return Some(CaseLine::Ran(value)),
            _ => return None,
        };
        Some(CaseLine::Check(check))
    }
}

impl Case {
    fn display(&self) -> String {
        self.sql.replace('\n', "\\n")
    }

    /// The menu at the case's cursor, best first.
    fn suggestions(&self, corpus: &Corpus) -> Vec<Suggestion> {
        let cursor = self.sql.find('|').expect("checked when parsing");
        let text = self.sql.replacen('|', "", 1);
        let mut usage = Usage::default();
        for sql in &self.ran {
            usage.learn(sql, corpus.dialect);
        }
        let known = Knowledge {
            schema: corpus.schema.clone(),
            usage: Arc::new(usage),
        };
        complete(&text, cursor, &known, corpus.dialect).suggestions
    }

    /// What the menu at the case's cursor is made of, as a `wants:` line says it.
    fn wanted(&self, corpus: &Corpus) -> String {
        let cursor = self.sql.find('|').expect("checked when parsing");
        let text = self.sql.replacen('|', "", 1);
        let known = Knowledge {
            schema: corpus.schema.clone(),
            usage: Arc::default(),
        };
        let wanted = wanted(&text, cursor, &known, corpus.dialect);
        if wanted.is_empty() {
            "nothing".to_string()
        } else {
            wanted.join(", ")
        }
    }

    /// The menu's labels.
    fn labels(&self, corpus: &Corpus) -> Vec<String> {
        self.suggestions(corpus)
            .into_iter()
            .map(|suggestion| suggestion.label)
            .collect()
    }

    /// What went wrong, one line per failed check. Empty when the case passes.
    fn failures(&self, corpus: &Corpus) -> Vec<String> {
        let labels = self.labels(corpus);
        let shown = || {
            let head: Vec<&str> = labels.iter().take(6).map(String::as_str).collect();
            format!(
                "got [{}{}]",
                head.join(", "),
                if labels.len() > 6 { ", …" } else { "" }
            )
        };
        let misread = self.checks.iter().filter_map(|check| match check {
            Check::Wants(expected) => {
                let got = self.wanted(corpus);
                (got != *expected).then(|| format!("expected wants `{expected}`: got `{got}`"))
            }
            _ => None,
        });
        let misread: Vec<String> = misread.collect();
        let checked = self.checks.iter().filter_map(|check| {
            let failed = match check {
                Check::First(label) => labels.first() != Some(label),
                Check::Top(label) => !labels.iter().take(3).any(|got| got == label),
                Check::Has(label) => !labels.contains(label),
                Check::Not(label) => labels.contains(label),
                Check::Exactly(expected) => labels != *expected,
                Check::Nothing => !labels.is_empty(),
                Check::Wants(_) => false,
            };
            failed.then(|| format!("{}: {}", check.describe(), shown()))
        });
        misread.into_iter().chain(checked).collect()
    }
}

impl Check {
    fn describe(&self) -> String {
        match self {
            Check::First(label) => format!("expected `{label}` first"),
            Check::Top(label) => format!("expected `{label}` in the top three"),
            Check::Has(label) => format!("expected `{label}` offered"),
            Check::Not(label) => format!("expected no `{label}`"),
            Check::Exactly(labels) => format!("expected exactly [{}]", labels.join(", ")),
            Check::Nothing => "expected no menu".to_string(),
            Check::Wants(wanted) => format!("expected wants `{wanted}`"),
        }
    }
}
