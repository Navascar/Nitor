//! Кожен `t!("…")` у коді програми має переклад у `lang/en/*.tsv` з тими самими `{назвами}`,
//! а в таблиці немає перекладів, яких код більше не використовує.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Рядковий літерал Rust від відкривальних лапок; повертає значення (як його бачить компілятор).
fn literal(src: &str) -> Option<String> {
    let mut it = src.strip_prefix('"')?.chars().peekable();
    let mut out = String::new();
    while let Some(c) = it.next() {
        match c {
            '"' => return Some(out),
            '\\' => match it.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                '\n' => {
                    while it.peek().is_some_and(|c| c.is_whitespace()) {
                        it.next();
                    }
                }
                o => out.push(o),
            },
            c => out.push(c),
        }
    }
    None
}

/// Усі ключі `t!("…")` у тексті.
fn keys(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (i, _) in src.match_indices("t!(") {
        let before = src[..i].chars().next_back();
        if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
            continue; // assert!( тощо
        }
        if let Some(k) = literal(src[i + 3..].trim_start()) {
            out.push(k);
        }
    }
    out
}

fn names(s: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = s;
    while let Some(a) = rest.find('{') {
        rest = &rest[a + 1..];
        if let Some(b) = rest.find('}') {
            let n = &rest[..b];
            if !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '_') {
                out.insert(n.to_string());
            }
        }
    }
    out
}

#[test]
fn every_text_has_english() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for c in std::fs::read_dir(root.join("crates")).unwrap().flatten() {
        let src = c.path().join("src");
        if src.is_dir() {
            rs_files(&src, &mut files);
        }
    }
    let mut used: BTreeMap<String, PathBuf> = BTreeMap::new();
    for f in &files {
        if f.ends_with("i18n.rs") {
            continue;
        }
        for k in keys(&std::fs::read_to_string(f).unwrap()) {
            used.entry(k).or_insert_with(|| f.clone());
        }
    }
    let mut table: BTreeMap<String, String> = BTreeMap::new();
    let mut problems = Vec::new();
    for (k, v) in nitor_core::i18n::parse_table(nitor_core::i18n::en_table()) {
        if let Some(old) = table.insert(k.clone(), v.clone()) {
            if old != v {
                problems.push(format!("два різні переклади: {k:?}"));
            }
        }
    }
    for (k, f) in &used {
        match table.get(k) {
            None => problems.push(format!("немає перекладу ({}): {k:?}", f.display())),
            Some(v) if names(k) != names(v) => problems.push(format!("різні {{назви}}: {k:?} → {v:?}")),
            Some(v) if v.trim().is_empty() => problems.push(format!("порожній переклад: {k:?}")),
            _ => {}
        }
    }
    for k in table.keys().filter(|k| !used.contains_key(*k)) {
        problems.push(format!("переклад, якого код не використовує: {k:?}"));
    }
    assert!(problems.is_empty(), "{} проблем:\n{}", problems.len(), problems.join("\n"));
}

#[test]
fn reads_literals() {
    assert_eq!(
        keys(
            r#"t!("а\"б") assert!("x") t!("{n} в\
        г", n = 1)"#
        ),
        ["а\"б", "{n} вг"]
    );
}
