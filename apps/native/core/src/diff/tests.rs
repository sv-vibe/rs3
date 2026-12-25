//! Compares this module with the web app's own answers in `fixtures/web.json`. For more of them,
//! point `RS3_DIFF_CASES` at a larger file of the same form.
use super::*;
use serde::Deserialize;
use std::fs;

#[derive(Deserialize)]
struct Cases {
    patches: Vec<Patch>,
    orders: Vec<Order>,
    tools: Vec<Tool>,
}

#[derive(Deserialize)]
struct Patch {
    patch: String,
    files: Vec<File>,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct File {
    path: String,
    previous: Option<String>,
    change: String,
    mode: Option<String>,
    previous_mode: Option<String>,
    hunks: Vec<Part>,
}

#[derive(Deserialize, Debug, PartialEq)]
struct Part {
    at: [usize; 4],
    lines: Vec<String>,
}

#[derive(Deserialize)]
struct Order {
    paths: Vec<String>,
    review: Vec<String>,
    panel: Vec<String>,
    tests: Vec<String>,
}

#[derive(Deserialize)]
struct Tool {
    item: ToolChange,
    truncated: bool,
    content: usize,
    files: Vec<ToolFile>,
}

#[derive(Deserialize, Debug, PartialEq)]
struct ToolFile {
    path: String,
    previous: Option<String>,
    change: String,
    lines: Vec<String>,
}

fn name(change: Change) -> String {
    match change {
        Change::Modified => "change",
        Change::Renamed => "rename-pure",
        Change::RenamedAndModified => "rename-changed",
        Change::Added => "new",
        Change::Deleted => "deleted",
    }
    .into()
}

fn text(line: &Line) -> String {
    let mark = match line.kind {
        Kind::Context => ' ',
        Kind::Removed => '-',
        Kind::Added => '+',
    };
    format!("{mark}{}", line.text)
}

fn seen(file: &FileDiff) -> File {
    let part = |hunk: &Hunk| Part { at: [hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count], lines: hunk.lines.iter().map(text).collect() };
    File { path: file.path.clone(), previous: file.previous_path.clone(), change: name(file.change), mode: file.mode.clone(), previous_mode: file.previous_mode.clone(), hunks: file.hunks.iter().map(part).collect() }
}

fn check(cases: Cases) {
    for case in cases.patches {
        let files: Vec<File> = parse(&case.patch).iter().map(seen).collect();
        assert_eq!(files.len(), case.files.len(), "{}", case.patch.chars().take(200).collect::<String>());
        for (ours, theirs) in files.iter().zip(&case.files) {
            assert_eq!(ours, theirs, "in a patch that starts {}", case.patch.chars().take(300).collect::<String>());
        }
    }
    for case in cases.orders {
        assert_eq!(for_review(case.paths.clone(), |path| path), case.review);
        let mut paths = case.paths;
        assert_eq!(paths.iter().filter(|path| is_test(path)).cloned().collect::<Vec<_>>(), case.tests);
        paths.sort_by(|a, b| compare_paths(a, b));
        assert_eq!(paths, case.panel);
    }
    for case in cases.tools {
        let ours = tool_diff(&case.item, Some("/w/p"));
        let files: Vec<ToolFile> = ours
            .files
            .iter()
            .map(|file| {
                let mut lines: Vec<String> = file.hunks.iter().flat_map(|hunk| &hunk.lines).map(text).collect();
                lines.sort();
                ToolFile { path: file.path.clone(), previous: file.previous_path.clone(), change: name(file.change), lines }
            })
            .collect();
        assert_eq!((files, ours.content.len(), ours.is_cut), (case.files, case.content, case.truncated));
    }
}

#[test]
fn agrees_with_the_web_app() {
    check(serde_json::from_str(include_str!("fixtures/web.json")).unwrap());
    if let Ok(path) = std::env::var("RS3_DIFF_CASES") {
        check(serde_json::from_slice(&fs::read(path).unwrap()).unwrap());
    }
}

#[test]
fn a_comment_follows_its_lines() {
    let patch = |lead: &str, start: usize| format!("--- a.rs\n+++ a.rs\n@@ -{start},3 +{start},{} @@\n{lead} keep\n-old\n+new\n+more\n end\n", 4 + lead.lines().count());
    let before = parse(&patch("", 5)).remove(0);
    let lines = review_lines(&before, None);
    let comment = ReviewComment::new("1", ("unstaged", "Uncommitted"), "src/a.rs", 1, &lines[1..4], " why? ");
    assert_eq!((comment.range_label.as_str(), comment.text.as_str()), ("6 to 7", "why?"));
    assert_eq!(comment.diff, "@@ -6,1 +6,2 @@\n-old\n+new\n+more");
    let after = review_lines(&parse(&patch("+first\n+second\n", 5)).remove(0), None);
    assert_eq!(find_excerpt(&after, &comment.diff, comment.start_index, 3), Some((3, 5)));
    assert_eq!(find_excerpt(&lines[..2], &comment.diff, 0, 3), None);
}

#[test]
fn hidden_context_needs_the_same_file() {
    let file = parse("--- a\n+++ a\n@@ -3,2 +3,3 @@\n c\n+x\n d\n").remove(0);
    let contents = file.contents("a\nb\nc\nd\ne\n", "a\nb\nc\nx\nd\ne\n").unwrap();
    assert_eq!((file.gap(0, None), file.gap(1, None), file.gap(1, Some(&contents))), (Some((1, 1, 2)), None, Some((5, 6, 1))));
    assert_eq!(review_lines(&file, Some(&contents)).len(), 6);
    assert_eq!(file.contents("a\nb\nc\nd\ne\n", "a\nb\nC\nx\nd\ne\n"), None);
}

#[test]
fn only_changed_words_are_marked() {
    assert_eq!(changed_words("let a = one(x);", "let a = two(x);"), (vec![8..11], vec![8..11]));
    assert_eq!(changed_words("let a = 1;", "completely different words"), Default::default());
}
