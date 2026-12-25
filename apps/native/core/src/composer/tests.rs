use super::*;
use rs3_wire::generated::{ServerProviderModel, PullRequestListResult};
use serde_json::{json, Value};

#[test]
#[ignore = "node conformance/composer.mjs <web repo> > /tmp/menus.json"]
fn web_menus() {
    let v: Value = serde_json::from_slice(&std::fs::read("/tmp/menus.json").unwrap()).unwrap();
    let s = |v: &Value| v.as_str().unwrap().to_string();
    for row in v["triggers"].as_array().unwrap() {
        let t = trigger(row[0].as_str().unwrap(), row[1].as_u64().unwrap() as usize);
        let hit = t.map(|t| json!([match t.kind { Kind::Slash=>"slash-command",Kind::Request=>"pull-request",Kind::Path=>"path",Kind::Skill=>"skill" },t.query,t.start]));
        assert_eq!(json!(hit),row[2],"{row}");
    }
    for row in v["inline"].as_array().unwrap() {
        for editing in [false,true] {
            let ranges = skill_ranges(row[0].as_str().unwrap(),editing).map(|r| [r.start,r.end]).collect::<Vec<_>>();
            assert_eq!(json!(ranges),row[1+editing as usize],"{row}");
        }
    }
    for row in v["side"].as_array().unwrap() { assert_eq!(json!(side_prompt(&s(&row[0]))),row[1]); }
    let models_in: Vec<ServerProviderModel> = serde_json::from_value(v["models"].clone()).unwrap();
    let skills = serde_json::from_value::<Vec<_>>(v["skills"].clone()).unwrap();
    let commands_in = serde_json::from_value::<Vec<_>>(v["commands"].clone()).unwrap();
    let projects_in: Vec<_> = v["projects"].as_array().unwrap().iter().map(|p| (p["title"].as_str().unwrap(),p["workspaceRoot"].as_str().unwrap())).collect();
    let subjects: Vec<_> = v["names"].as_array().unwrap().iter().enumerate().map(|(i,name)| crate::search::Subject { title:s(name), id:i.to_string(), ..Default::default() }).collect();
    let list: PullRequestListResult = serde_json::from_value(json!({"entries":v["entries"],"errors":[],"providers":[],"viewers":{},"nextCursors":{},"truncated":false})).unwrap();
    let links = [5,2].map(|i| {
        let e = &list.entries[i];
        requests::Request { number:e.number, title:e.title.clone(), repository:e.repository.clone(), host:e.host.clone(), url:e.url.clone(), head:e.head_branch.clone(), base:e.base_branch.clone(), state:e.state.clone(), draft:e.is_draft, updated:e.updated_at.clone() }
    });
    for row in v["results"].as_array().unwrap() {
        let q = row["query"].as_str().unwrap();
        let slash = Slash { driver:"opencode", builtins:&[("model","Switch response model for this thread")], commands:&commands_in, start:row["start"]==true, show_skills:row["show"]==true };
        for (key,menu) in [("skills",None),("slash",Some(slash))] {
            assert_eq!(json!(commands(&skills,menu,q).iter().map(CommandItem::name).collect::<Vec<_>>()),row[key],"{key} {q}");
        }
        let m = models(&models_in.iter().map(|m| (m,"local","Local Demo")).collect::<Vec<_>>(),q);
        assert_eq!(json!(m.iter().map(|&i| &models_in[i].name).collect::<Vec<_>>()),row["models"],"models {q}");
        assert_eq!(json!(projects(&projects_in,q).iter().map(|&i| projects_in[i].0).collect::<Vec<_>>()),row["projects"],"projects {q}");
        assert_eq!(json!(threads(&subjects.iter().collect::<Vec<_>>(),q,1000.).iter().map(|&i| &subjects[i].title).collect::<Vec<_>>()),row["threads"],"threads {q}");
        assert_eq!(json!(requests::requests("p","repo",q,&links,Some(&list),None).iter().map(|e| e.number).collect::<Vec<_>>()),row["mr"],"mr {q}");
    }
}

#[test]
fn amounts_stay_text_and_a_skill_becomes_a_chip_only_when_complete() {
    let source = "$5 $10k $12/month $20-30k $review, 请用，$build:all $last";
    let names = |editing| skill_ranges(source, editing).map(|r| &source[r]).collect::<Vec<_>>();
    assert_eq!(names(true), ["$review", "$build:all"]);
    assert_eq!(names(false), ["$review", "$build:all", "$last"]);
    assert_eq!(instructions("---\r\nname: build\r\n---\r\n\r\n Check this."), "Check this.");
}

#[test]
fn a_key_must_never_be_used_as_its_own_name() {
    let fake = format!("ghp_{}", "ABc1".repeat(9));
    assert!(!valid_key(&fake));
    assert_eq!(secret(&format!("export MY_KEY='{fake}'")), Some(("MY_KEY", fake.as_str())));
    assert!(secret(&format!("VITE_MY_KEY={fake}")).is_none());
}
