use super::{actions, list, query, talk, usage};
use rs3_wire::generated::{PullRequestActivity, PullRequestDetail, PullRequestListFilters as Filters, PullRequestListResult};
use serde_json::{Value, json};

fn plain(filters: &Filters) -> Value {
    serde_json::to_value(filters).unwrap()
}

/// Compares with the TypeScript originals. `cases.mjs` writes the cases and their answers.
#[test]
#[ignore = "needs RS3_FORGE_CASES"]
fn answers_like_the_originals() {
    let cases: Value = serde_json::from_slice(&std::fs::read(std::env::var("RS3_FORGE_CASES").unwrap()).unwrap()).unwrap();
    let all = |name: &str| cases[name].as_array().unwrap().clone();
    let filters = |value: &Value| serde_json::from_value::<Filters>(value.clone()).unwrap();
    for case in all("parse") {
        let typed = query::parse(case["query"].as_str().unwrap());
        assert_eq!(json!([typed.text, plain(&typed.filters), typed.authors_conflict]), case["answer"], "{}", case["query"]);
        assert_eq!(plain(&query::combine(&filters(&case["menu"]), &typed)), case["combined"], "{}", case["query"]);
        let (text, changed) = query::change(case["query"].as_str().unwrap(), &filters(&case["menu"]), &filters(&case["next"]), case["reset"] == true);
        assert_eq!(json!([text, plain(&changed)]), case["changed"], "{} {} {}", case["query"], case["menu"], case["next"]);
    }
    for case in all("lists") {
        let answers: Vec<(String, PullRequestListResult)> = serde_json::from_value(case["answers"].clone()).unwrap();
        let merged = list::merge(answers.iter().map(|(environment, answer)| (environment.as_str(), answer)));
        let urls = |rows: &[list::Row]| rows.iter().map(|row| row.entry.url.clone()).collect::<Vec<_>>();
        assert_eq!(json!(urls(&merged.rows)), case["merged"]);
        assert_eq!(json!(merged.cursors), case["cursors"]);
        let text = case["text"].as_str().unwrap();
        let mut found: Vec<list::Row> = merged.rows.iter().filter(|row| list::matches_query(&row.entry, text)).cloned().collect();
        list::rank_matches(&mut found, text);
        assert_eq!(json!(urls(&found)), case["ranked"], "{text}");
        let narrow = filters(&case["filters"]);
        let kept: Vec<list::Row> = merged.rows.iter().filter(|row| list::matches_filters(&row.entry, &narrow, list::viewer(row, &merged.viewers).as_deref())).cloned().collect();
        assert_eq!(json!(urls(&kept)), case["filtered"], "{}", case["filters"]);
        for (sort, answer) in case["sorted"].as_object().unwrap() {
            let mut groups = list::group(merged.rows.clone(), &merged.viewers);
            let sort: list::Sort = serde_json::from_value(json!(sort)).unwrap();
            list::sort_groups(&mut groups, sort, false, |row| row.entry.additions + row.entry.deletions > 0, &case["involvement"].as_str().unwrap().into());
            let groups: Vec<Value> = groups.iter().map(|(group, rows)| json!([group.label(), urls(rows)])).collect();
            assert_eq!(&json!(groups), answer, "{sort:?}");
        }
    }
    for case in all("usage") {
        let answers: Vec<usage::Answer> = case["answers"].as_array().unwrap().iter().map(|answer| usage::Answer { environment: answer["environmentId"].as_str().unwrap().into(), label: "".into(), summary: serde_json::from_value(answer["summary"].clone()).unwrap() }).collect();
        let merged = usage::merge(&answers);
        let spread = |days: &std::collections::BTreeMap<String, Vec<(rs3_wire::generated::UsageProviderKind, i64)>>| days.iter().map(|(day, sums)| json!([day, sums])).collect::<Vec<_>>();
        let tokens = merged.tokens.as_ref().map_or(0, usage::total);
        let providers: Vec<Value> = merged.providers.iter().map(|(provider, sum)| json!([provider, sum.tokens, sum.records, sum.sessions])).collect();
        let models: Vec<Value> = merged.models.iter().map(|model| json!([model.provider, model.model, model.tokens, model.records])).collect();
        assert_eq!(json!([tokens, merged.records, merged.sessions, providers, models, spread(&merged.daily), spread(&merged.hourly), merged.behind, merged.ahead]), case["answer"]);
    }
    for case in all("talks") {
        let activity: PullRequestActivity = serde_json::from_value(case["activity"].clone()).unwrap();
        let detail: PullRequestDetail = serde_json::from_value(case["detail"].clone()).unwrap();
        let names = |items: &[talk::Item]| -> Value {
            let name = |item: &talk::Item| match item {
                talk::Item::Comment(comment) => json!([comment.id, [], 0]),
                talk::Item::Thread(thread) => json!([thread.id, thread.comments.iter().map(|comment| &comment.id).collect::<Vec<_>>(), thread.more_replies]),
            };
            items.iter().map(name).collect()
        };
        let reviews: Value = talk::reviews(&activity).iter().map(|review| json!([review.author.as_ref().map(|author| &author.login), review.state, review.is_outdated])).collect();
        assert_eq!(reviews, case["reviews"]);
        let items = talk::conversation(&activity);
        assert_eq!(names(&items), case["items"]);
        let filter = talk::Filter { bots: case["filter"]["bots"] == true, resolved: case["filter"]["resolved"] == true };
        assert_eq!(names(&talk::filter(items.clone(), filter, "gitlab")), case["filtered"]);
        let events: Vec<Value> = talk::timeline(&detail, &activity.commits, items).iter().map(|(_, event)| match event {
            talk::Event::Opened(_) => json!(["opened", "created"]),
            talk::Event::Commit(commit) => json!(["commit", commit.oid]),
            talk::Event::Item(item) => json!(["comment", item.id()]),
            talk::Event::Merged(_) => json!(["merged", "merged"]),
            talk::Event::Closed => json!(["closed", "closed"]),
        }).collect();
        assert_eq!(json!(events), case["timeline"]);
        let kinds = ["merge", "ready", "draft", "close", "reopen", "update-branch", "enable-auto-merge", "disable-auto-merge", "revert", "delete-branch"];
        assert_eq!(json!(kinds.into_iter().filter(|kind| actions::can(&detail, &(*kind).into())).collect::<Vec<_>>()), case["can"]);
        let primary = actions::primary(&detail).map(|primary| match primary {
            actions::Primary::Resolve => "resolve",
            actions::Primary::Ready => "ready",
            actions::Primary::Merge => "merge",
            actions::Primary::EnableAutoMerge => "enable-auto-merge",
            actions::Primary::AutoMergeArmed => "auto-merge-armed",
            actions::Primary::Merged => "merged",
            actions::Primary::Closed => "closed",
        });
        assert_eq!(json!(primary), case["primary"]);
    }
}

#[test]
fn reads_what_git_writes() {
    let patch = "diff --git a/old name.txt b/new name.txt\nsimilarity index 90%\nrename from old name.txt\nrename to new name.txt\n--- a/old name.txt\n+++ b/new name.txt\n@@ -1,3 +1,3 @@ fn main\n one\n--- two\n+++ zwei\n three\n\\ No newline at end of file\ndiff --git \"a/\\321\\204.txt\" \"b/\\321\\204.txt\"\nnew file mode 100644\n--- /dev/null\n+++ \"b/\\321\\204.txt\"\n@@ -0,0 +1 @@\n+x\ndiff --git a/a b.png b/a b.png\ndeleted file mode 100644\nBinary files a/a b.png and /dev/null differ\n";
    let files = crate::diff::parse(patch);
    let told: Vec<_> = files.iter().map(|file| (file.path.as_str(), file.previous_path.as_ref().unwrap_or(&file.path).as_str(), file.change, file.is_binary, file.counts().0, file.counts().1)).collect();
    assert_eq!(told, [("new name.txt", "old name.txt", crate::diff::Change::RenamedAndModified, false, 1, 1), ("ф.txt", "ф.txt", crate::diff::Change::Added, false, 1, 0), ("a b.png", "a b.png", crate::diff::Change::Deleted, true, 0, 0)]);
    let review = crate::diff::review_lines(&files[0], None);
    let lines: Vec<_> = review.iter().map(|line| (line.old, line.new, line.text.as_str())).collect();
    assert_eq!(lines, [(Some(1), Some(1), "one"), (Some(2), None, "-- two"), (None, Some(2), "++ zwei"), (Some(3), Some(3), "three")]);
}

#[test]
fn search_folds_latin_accents_but_preserves_other_scripts() {
    assert_eq!(super::list::fold("Ångström CAFE\u{301} Łódź Straße Œuvre Й ё Σς"), "angstrom cafe lodz strasse oeuvre й ё σσ");
}

#[test]
fn mention_at_a_utf8_caret_is_not_an_email() {
    let line = "谢谢 (@mária)";
    assert_eq!(&line[super::query::mention(line, line.len()-1).unwrap()], "@mária");
    assert_eq!(super::query::mention("a@b", 3), None);
    assert_eq!(super::query::mention("@mary", 3), None);
}

#[test]
fn link_numbers_stay_in_the_thread_project_and_urls_in_the_environment() {
    use super::link::{Repository, resolve};
    let repos = ["one", "two"].map(|project| Repository {
        project: project.into(), base: format!("https://example.invalid/team/{project}"),
        host: "example.invalid".into(), path: format!("team/{project}"),
    });
    assert_eq!(resolve("#12", "two", &repos), Ok((repos[1].clone(), 12)));
    assert_eq!(resolve("https://example.invalid/team/one/-/merge_requests/12/diffs", "two", &repos), Ok((repos[0].clone(), 12)));
    let (external, _) = resolve("https://other.invalid/team/one/-/merge_requests/12", "two", &[]).unwrap();
    assert_eq!((external.project.as_str(), external.host.as_str(), external.path.as_str()), ("two", "other.invalid", "team/one"));
    assert!(resolve("ssh://other.invalid/team/one/-/merge_requests/12", "two", &repos).is_err());
    assert!(resolve("#12", "unknown", &repos).is_err());
}
