//! Compares the search with the product's own on generated input: see `web.mjs`.
use super::*;
use serde_json::{Value, json};

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn subject(value: &Value) -> Subject {
    let some = |key: &str| value[key].as_str().map(str::to_owned);
    let number = |value: &Value| value.as_f64().unwrap();
    Subject {
        id: text(&value["id"]),
        title: text(&value["title"]),
        branch: some("branch"),
        project: some("projectTitle"),
        environment: some("environmentLabel"),
        pull_requests: list(&value["pullRequests"]).iter().map(|item| PullRequest { number: item["number"].as_i64().unwrap(), title: item["title"].as_str().map(str::to_owned), references: list(&item["references"]).iter().map(text).collect() }).collect(),
        issues: list(&value["issues"]).iter().map(|item| Issue { key: text(&item["displayKey"]), title: text(&item["title"]), scope: text(&item["scope"]), url: text(&item["url"]) }).collect(),
        activity_at: value["activityAt"].as_f64(),
        opens: value["opens"].is_object().then(|| Opens {
            opened_at: number(&value["opens"]["openedAt"]),
            scored_at: None,
            score: number(&value["opens"]["score"]),
            picks: list(&value["opens"]["picks"]).iter().map(|pick| Pick { query: text(&pick["query"]), at: number(&pick["at"]) }).collect(),
        }),
        untouched: value["untouchedAutomated"] == true,
        settled: value["settled"] == true,
        pinned: value["pinned"] == true,
        ..Default::default()
    }
}

/// JavaScript counts places in UTF-16 units.
fn places(text: &str, ranges: &[Range<usize>]) -> Value {
    let units = |at: usize| text.chars().take(at).map(char::len_utf16).sum::<usize>();
    ranges.iter().map(|range| json!([units(range.start), units(range.end)])).collect()
}

/// `RS3_SEARCH_CASES` names a file with more cases than the few kept here.
#[test]
fn it_finds_what_the_web_app_finds() {
    let kept = || include_str!("cases.json").to_owned();
    let cases = std::env::var("RS3_SEARCH_CASES").map_or_else(|_| kept(), |file| std::fs::read_to_string(file).unwrap());
    let mut wrong = 0;
    for case in list(&serde_json::from_str(&cases).unwrap()) {
        let (typed, now) = (text(&case["query"]), case["now"].as_f64().unwrap());
        // JavaScript takes half an emoji for a letter.
        if typed.chars().any(|c| c.len_utf16() > 1) {
            continue;
        }
        let threads: Vec<Subject> = list(&case["threads"]).iter().map(subject).collect();
        let subjects: Vec<&Subject> = threads.iter().collect();
        let (query, words) = (ThreadQuery::new(&typed), Query::new(&typed));
        let limit = case["limit"].as_u64().map(|limit| limit as usize);
        let has_strong = threads.iter().any(|thread| thread.score(&query, now, false, case["picks"] == true).is_some_and(|found| found.strong));
        let ranked: Value = rank_threads(&subjects, &typed, now, limit, case["picks"] == true)
            .iter()
            .map(|(at, found)| {
                let hint = threads[*at].explain(found, &query, !has_strong).map(|hint| json!([hint.label, hint.text, places(&hint.text, &hint.ranges)]));
                json!([threads[*at].id, places(&threads[*at].title, &found.ranges), hint])
            })
            .collect();
        let terms: Vec<Terms> = list(&case["terms"]).iter().map(|terms| Terms::new(list(terms).iter().map(text).collect())).collect();
        let named: Vec<usize> = rank(&[(terms.len(), None)], |_, at, typos| terms[at].score(&words, typos)).0.into_iter().flat_map(|(_, found)| found).map(|(at, _)| at).collect();
        let messages = list(&case["matches"]).iter().map(|found| Message { thread: text(&found["thread"]), by_user: found["source"] == "user", quality: found["quality"].as_f64().unwrap(), hits: found["hits"].as_f64().unwrap(), written_at: text(&found["messageCreatedAt"]), ..Default::default() }).collect();
        let by_id = threads.iter().map(|thread| (thread.id.clone(), thread)).collect();
        let messages: Vec<String> = rank_messages(messages, &by_id, &typed, now).into_iter().map(|message| message.thread).collect();
        let shown = text(&case["text"]);
        let lit: Vec<String> = highlights(&shown, &typed).into_iter().map(|range| shown[range].to_owned()).collect();
        let units: Vec<u16> = shown.encode_utf16().collect();
        let their_lit: Vec<String> = list(&case["lit"]).iter().map(|range| String::from_utf16_lossy(&units[range[0].as_u64().unwrap() as usize..range[1].as_u64().unwrap() as usize])).collect();
        let checks = [
            ("threads", ranked, case["ranked"].clone()),
            ("terms", json!(named), case["named"].clone()),
            ("messages", json!(messages), case["messages"].clone()),
            ("searches", json!(searches_messages(&typed)), case["searches"].clone()),
            ("picked", json!(picked(&typed)), case["picked"].clone()),
            ("folder", json!(path_words(&text(&case["folder"]))), case["words"].clone()),
            ("highlights", json!(lit), json!(their_lit)),
        ];
        for (name, ours, theirs) in checks.iter().filter(|(_, ours, theirs)| ours != theirs) {
            wrong += 1;
            println!("{name} for {typed:?} in {shown:?}\nours   {ours}\ntheirs {theirs}\n");
        }
    }
    assert_eq!(wrong, 0);
}
