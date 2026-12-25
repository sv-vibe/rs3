//! Compares with what the web's own code made of the same input; `conformance/files.mjs` writes it.
use super::*;
use crate::panel::{Panels, Surface};
use serde_json::{Value, json};

fn cases(name: &str) -> Vec<Value> {
    let all: Value = serde_json::from_str(include_str!("web.json")).unwrap();
    all[name].as_array().unwrap().clone()
}

#[test]
fn files_read_as_on_the_web() {
    for case in cases("kinds") {
        let name = case[0].as_str().unwrap();
        assert_eq!(kind(name).name(), case[1].as_str().unwrap(), "{name}");
        assert_eq!(fence_language(name), case[2].as_str().unwrap(), "{name}");
    }
    for case in cases("revisions") {
        assert_eq!(revision(case[0].as_str().unwrap()), case[1]);
    }
    for case in cases("tables") {
        let text = case[0].as_str().unwrap();
        let table = table(text, case[1].as_str().unwrap().chars().next().unwrap(), 100);
        assert_eq!(json!({ "rows": table.rows, "truncated": table.truncated }), case[2], "{text:?}");
    }
    for case in cases("excerpts") {
        let line = |at: usize| case[at].as_u64().unwrap() as usize;
        let excerpt = Excerpt::new(case[0].as_str().unwrap(), case[1].as_str().unwrap(), (line(2), line(3)), case[4].as_str().unwrap());
        let (ours, theirs) = (excerpt.record(), &case[5]);
        for key in ["sectionId", "sectionTitle", "filePath", "startIndex", "endIndex", "rangeLabel", "text", "diff", "fenceLanguage"] {
            assert_eq!(ours[key], theirs[key], "{key} of {case}");
        }
    }
}

#[test]
fn panels_change_as_on_the_web() {
    for case in cases("panels") {
        let mut panels = Panels::default();
        for (at, step) in case.as_array().unwrap().iter().enumerate() {
            let arg = |index: usize| step["do"][index].as_str().unwrap_or_default().to_owned();
            let ids = || step["do"][1].as_array().unwrap().iter().map(|id| id.as_str().unwrap().to_owned()).collect::<Vec<_>>();
            match arg(0).as_str() {
                "open" => panels.change("t", |tabs| tabs.open(Surface::single(&arg(1)))),
                "file" => panels.change("t", |tabs| tabs.open_file(&arg(1), step["do"][2].as_u64(), at as u64, step["do"][3] == "preview")),
                "keep" => panels.change("t", |tabs| tabs.keep_file(&arg(1))),
                "activate" => panels.change("t", |tabs| tabs.activate(&arg(1))),
                "close" => panels.close("t", |tabs| tabs.close(&ids())),
                "others" => panels.close("t", |tabs| tabs.close_others(&arg(1))),
                "right" => panels.close("t", |tabs| tabs.close_to_right(&arg(1))),
                "all" => panels.close("t", |tabs| tabs.close_all()),
                "move" => panels.change("t", |tabs| tabs.move_to(&ids(), &arg(2))),
                "toggle" => panels.change("t", |tabs| tabs.is_open = !tabs.is_open),
                "maximize" => panels.change("t", |tabs| tabs.maximized = step["do"][1] == true),
                other => panic!("{other}"),
            }
            let mut ours = serde_json::to_value(panels.get("t")).unwrap();
            // The web counts reveals for the whole app, this side per call.
            ours["surfaces"].as_array_mut().unwrap().iter_mut().for_each(|surface| drop(surface.as_object_mut().unwrap().remove("revealRequestId")));
            assert_eq!(ours, step["panel"], "step {at} of {case}");
            let closed: Vec<&str> = panels.closed.iter().map(|(_, surface)| surface.id.as_str()).collect();
            assert_eq!(json!(closed), step["closed"], "step {at} of {case}");
        }
    }
}
