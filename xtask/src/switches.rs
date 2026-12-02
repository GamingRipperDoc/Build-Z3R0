//! Report the `VICTORY_*` switches the documents name that no code reads.
//!
//! This tree documents a switch where the code reads it (a comment), in
//! `README.md` and the other Markdown files, and in the play scripts. Only
//! the last two are searched here: a name they give must appear quoted
//! (`std::env::var("VICTORY_X")`, `var_os("VICTORY_X")`) in some Rust file.
//! It reports and does not fail unless asked (`--strict`), as the tree may
//! name switches that the layer only reads in a script or that were removed.
//! (After xtask/src/switches.rs of lobomfz/VIctory-xmem, which makes it a
//! test; here it is a report.) xtask's own files are left out of the search.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::Result;

/// The `VICTORY_*` names in `text`, without trailing underscores (a prefix
/// such as `VICTORY_` alone or `VICTORY_...` is not a name).
fn names(text: &str) -> BTreeSet<String> {
    const PREFIX: &str = "VICTORY_";
    let mut found = BTreeSet::new();
    let mut rest = text;
    while let Some(at) = rest.find(PREFIX) {
        let tail = &rest[at + PREFIX.len()..];
        let len = tail
            .bytes()
            .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
            .count();
        let suffix = tail[..len].trim_end_matches('_');
        if !suffix.is_empty() {
            found.insert(format!("{PREFIX}{suffix}"));
        }
        rest = &tail[len..];
    }
    found
}

/// The names of `documented` that no text of `sources` holds in quotes.
fn unread<'a>(documented: &'a BTreeSet<String>, sources: &[String]) -> Vec<&'a str> {
    documented
        .iter()
        .filter(|name| {
            let quoted = format!("\"{name}\"");
            !sources.iter().any(|s| s.contains(&quoted))
        })
        .map(String::as_str)
        .collect()
}

pub fn run(root: &Path, strict: bool) -> Result<()> {
    let files = crate::policy::list_files(root, false)?;
    let read = |path: &String| std::fs::read_to_string(root.join(path)).ok();
    let mut documented = BTreeSet::new();
    let mut doc_of = Vec::new();
    for path in files
        .iter()
        .filter(|p| p.ends_with(".md") || p.ends_with(".ps1") || p.ends_with(".cmd"))
    {
        for name in names(&read(path).unwrap_or_default()) {
            doc_of.push((name.clone(), path.clone()));
            documented.insert(name);
        }
    }
    let sources: Vec<String> = files
        .iter()
        .filter(|p| p.ends_with(".rs") && !p.starts_with("xtask/"))
        .filter_map(read)
        .collect();
    let dead = unread(&documented, &sources);
    for name in &dead {
        let docs: Vec<&str> = doc_of
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, p)| p.as_str())
            .collect();
        println!("{name} (named in {})", docs.join(", "));
    }
    println!(
        "{} switches documented, {} not read by any Rust source",
        documented.len(),
        dead.len()
    );
    anyhow::ensure!(!strict || dead.is_empty(), "switches nobody reads");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_whole_names_only() {
        let text = "`VICTORY_LATE_WAIT=3`, VICTORY_LATE_WAITS, `VICTORY_...`, VICTORY_ alone, VICTORY_X_ end";
        let found: Vec<String> = names(text).into_iter().collect();
        assert_eq!(found, ["VICTORY_LATE_WAIT", "VICTORY_LATE_WAITS", "VICTORY_X"]);
    }

    #[test]
    fn a_longer_name_does_not_read_a_shorter_one() {
        let documented = names("VICTORY_LATE_WAIT and VICTORY_WIDE_BACK");
        let sources = [
            "std::env::var_os(\"VICTORY_LATE_WAITS\")".to_owned(),
            "on(\"VICTORY_WIDE_BACK\")".to_owned(),
        ];
        assert_eq!(unread(&documented, &sources), ["VICTORY_LATE_WAIT"]);
    }
}
