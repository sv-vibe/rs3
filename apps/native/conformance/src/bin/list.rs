//! Runs what `list.mjs` made up through the Rust thread list and compares the results.
#[path = "../../../core/src/state/list/mod.rs"]
#[allow(unused)]
mod list;

use list::*;
use rs3_wire::generated::{OrchestrationProjectShell, OrchestrationV2OlderSettledThreads as Cut, OrchestrationV2ThreadShell as Shell};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::BufRead as _,
    process::exit,
};

fn main() {
    let (mut counts, mut wrong): (BTreeMap<String, usize>, usize) = Default::default();
    for line in std::io::stdin().lock().lines() {
        let line: Value = serde_json::from_str(&line.expect("a line")).expect("JSON");
        let kind = line["kind"].as_str().unwrap_or_default();
        let (input, expect) = (&line["input"], &line["expect"]);
        let mut check = |what: &str, found: Value, expected: &Value| {
            *counts.entry(format!("{kind} {what}")).or_default() += 1;
            if &found != expected {
                wrong += 1;
                if wrong <= 5 {
                    println!("{kind} {what}\n  rust     {found}\n  original {expected}\n  input    {input}");
                }
            }
        };
        match kind {
            "layout" => layouts(expect, &mut check),
            "drag" => drags(input, expect, &mut check),
            "keys" => keys(input, expect, &mut check),
            "snooze" => snoozes(input, expect, &mut check),
            "card" => {
                let mut card = card::Card::read(&input["stored"]);
                let number = |name: &str| input[name].as_u64().unwrap() as usize;
                if !card.lines[number("from")].is_empty() {
                    card.move_item(number("from"), number("index"), number("to"), number("at"));
                }
                check("stored", card.stored(), &expect["stored"]);
                check("folder", json!(card.folder()), &expect["folder"]);
            }
            "projects" => projects(input, expect, &mut check),
            "older" => olders(input, expect, &mut check),
            _ => panic!("unknown case {kind}"),
        }
    }
    println!("{wrong} wrong of {counts:?}");
    exit(i32::from(wrong > 0 || counts.is_empty()));
}

type Check<'a> = &'a mut dyn FnMut(&str, Value, &Value);

fn strings(value: &Value) -> Vec<String> {
    serde_json::from_value(value.clone()).unwrap_or_default()
}

fn threads(rows: &Value) -> (Vec<ListThread>, HashMap<String, HashMap<String, Request>>) {
    let rows: Vec<(String, Shell)> = rows.as_array().unwrap().iter().map(|row| (row["environment"].as_str().unwrap().into(), serde_json::from_value(row["shell"].clone()).unwrap())).collect();
    let mut requests = HashMap::new();
    for (environment, _) in &rows {
        let of: Vec<&Shell> = rows.iter().filter(|(other, _)| other == environment).map(|(_, shell)| shell).collect();
        requests.entry(environment.clone()).or_insert_with(|| child_requests(&of));
    }
    (rows.iter().map(|(environment, shell)| ListThread::new(environment, shell, requests[environment].get(&shell.id).copied())).collect(), requests)
}

fn layouts(steps: &Value, check: Check) {
    let mut inbox = Inbox::default();
    let (mut before, mut deadline): (Vec<ListThread>, Option<i64>) = (vec![], None);
    for step in steps.as_array().unwrap() {
        let (options, expect, now) = (&step["options"], &step["expect"], step["now"].as_i64().unwrap());
        let (threads, requests) = threads(&step["rows"]);
        let requests: Vec<Value> = ["env-a", "Env-B", "env-c"].iter().map(|environment| requests.get(*environment).into_iter().flatten().map(|(id, request)| (id.clone(), Value::from(format!("{request:?}")))).collect::<serde_json::Map<_, _>>().into()).collect();
        check("requests", requests.into(), &expect["requests"]);
        while let Some(at) = deadline.filter(|at| *at <= now) {
            deadline = inbox.observe(&before, at);
        }
        deadline = inbox.observe(&threads, now);
        before.clone_from(&threads);
        for (thread, expected) in threads.iter().zip(expect["threads"].as_array().unwrap()) {
            let undo = |action| {
                let step = |step: Step| match step {
                    Step::Unsettle(at) => json!(["unsettle", at]),
                    Step::Unsnooze => json!(["unsnooze", null]),
                    Step::Pin(key) => json!(["pin", key]),
                    Step::MoveActive(key) => json!(["reorderActive", key]),
                    Step::Snooze(until) => json!(["snooze", until]),
                };
                plan_undo(action, thread, now).into_iter().map(step).collect::<Vec<_>>()
            };
            let found = json!([
                is_snoozed(thread, now), can_snooze(thread, now), woke_at(thread, now), inbox.is_working(thread), status(thread, None, now).map(|status| format!("{status:?}")), thread.can_archive(),
                [undo(Undo::Settle), undo(Undo::Snooze), undo(Undo::Unpin)],
            ]);
            check("thread", found, expected);
        }
        let set = |value: &Value| strings(value).into_iter().collect::<HashSet<_>>();
        let (closed, all, toggled) = (set(&options["closed"]), set(&options["all"]), set(&options["toggled"]));
        let projects = options["projects"].is_array().then(|| set(&options["projects"]));
        let folders = options["folders"].as_array().map(|folders| {
            let project = |project: String| ["env-a", "Env-B", "env-c"].map(|environment| format!("{environment}/{project}"));
            let folder = |folder: &Value| Folder { key: folder[0].as_str().unwrap().into(), projects: strings(&folder[1]).into_iter().flat_map(project).collect(), keep_empty: folder[0] == "f1" };
            Folders { folders: folders.iter().map(folder).collect(), closed: &closed, show_all: &all }
        });
        let open = [("workingOpen", Section::Working), ("snoozedOpen", Section::Snoozed), ("settledOpen", Section::Settled)];
        let shelves = open.into_iter().filter(|(name, _)| options[name] == true).map(|(_, section)| section).collect();
        let frontier = &options["frontier"];
        let options = Options {
            now,
            inbox: (options["workingShelf"] == true).then_some(&inbox),
            projects: projects.as_ref(),
            folders,
            open: options["open"].as_str(),
            left_behind: &HashSet::new(),
            toggled: &toggled,
            shelves: &shelves,
            settled_limit: options["limit"].as_u64().unwrap() as usize,
            frontier: frontier["settledAt"].as_str().map(|at| (millis(at), frontier["threadId"].as_str().map(str::to_owned))),
            unloaded: options["unloaded"].as_u64().unwrap() as usize,
            connection: &|_| None,
        };
        let refs: Vec<&ListThread> = threads.iter().collect();
        let layout = layout(&refs, &options);
        let entry = |entry: &Entry| match entry {
            Entry::Thread { thread, ends_group, .. } => json!(["thread", &*thread.key, ends_group]),
            Entry::Group(heading) => {
                let icon = heading.group.icon.as_ref().map(|icon| serde_json::to_value(icon).unwrap()["emoji"].clone());
                let members: Vec<&str> = heading.members.iter().map(|thread| &*thread.key).collect();
                let section = format!("{:?}", heading.section).to_lowercase();
                json!(["group", section, heading.group.id, icon, members, heading.partial, heading.collapsed, heading.active, heading.dot.map(|dot| format!("{dot:?}")), heading.wakes_at])
            }
            Entry::Shelf(shelf) => json!(["shelf", format!("{:?}", shelf.section), shelf.count]),
            Entry::Folder { key, closed, dot, .. } => json!(["folder", key, closed, dot.map(|dot| format!("{dot:?}"))]),
            Entry::FolderMore { key, hidden } => json!(["more", key, hidden]),
            Entry::MoreSettled { hidden } => json!(["settled-more", hidden]),
        };
        check("entries", layout.entries.iter().map(entry).collect(), &expect["entries"]);
        check("wake", layout.next_wake.into(), &expect["wake"]);
    }
}

fn section(name: &Value) -> Section {
    *Section::ALL.iter().find(|section| format!("{section:?}").eq_ignore_ascii_case(name.as_str().unwrap())).unwrap()
}

fn drags(input: &Value, expect: &Value, check: Check) {
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let item = |item: &Value| match item["kind"].as_str().unwrap() {
        "marker" => Item::Marker(match item["marker"].as_str().unwrap() {
            "pinned-header" => Marker::PinnedHeader,
            "pinned-divider" => Marker::PinnedDivider,
            "active-placeholder" => Marker::ActivePlaceholder,
            "settled-placeholder" => Marker::SettledPlaceholder,
            "working-header" => Marker::WorkingHeader,
            "snoozed-header" => Marker::SnoozedHeader,
            _ => Marker::SettledHeader,
        }),
        "group" => Item::Group { key: text(&item["key"]).unwrap(), section: section(&item["section"]), group: text(&item["group"]).unwrap(), collapsed: item["collapsed"] == true },
        _ => Item::Thread { key: text(&item["key"]).unwrap(), section: section(&item["section"]), group: text(&item["group"]), hidden: item["hidden"] == true },
    };
    let items: Vec<Item> = input["items"].as_array().unwrap().iter().map(item).collect();
    let (from, over) = (input["from"].as_u64().unwrap() as usize, input["over"].as_u64().unwrap() as usize);
    let target = target(&items, from, over);
    let shown = target.as_ref().map(|target| {
        let section = format!("{:?}", target.section).to_lowercase();
        json!({ "section": section, "pinnedOrder": target.pinned_order, "activeOrder": target.active_order, "group": target.group, "bounds": target.bounds, "heir": target.heir, "above": target.above, "stays": target.stays })
    });
    check("target", shown.into(), &expect["target"]);
    let Some(target) = target else { return };
    let keys = |name: &str| serde_json::from_value::<Vec<(String, Option<String>)>>(input[name].clone()).unwrap().into_iter().collect::<HashMap<_, _>>();
    let (pin_keys, active_keys) = (keys("pinnedKeys"), keys("activeKeys"));
    let writable = strings(&input["writable"]).into_iter().collect();
    let now = input["now"].as_i64().unwrap();
    match &items[from] {
        Item::Group { group, .. } => {
            let member = |item: &Item| match item {
                Item::Thread { key, group: Some(of), .. } if of == group => Some(key.clone()),
                _ => None,
            };
            let members: Vec<String> = items.iter().filter_map(member).collect();
            let keys = if target.section == Section::Pinned { &pin_keys } else { &active_keys };
            check("group", json!(plan_group_move(&members, &target, keys, &writable, now)), &expect["group"]);
        }
        Item::Thread { key, section, .. } => {
            let (pinned_order, active_order) = (strings(&input["pinnedOrder"]), strings(&input["activeOrder"]));
            let dropped = Drop { key, section: *section, pinned: input["pinned"] == true, settled: *section == Section::Settled, pinned_order: &pinned_order, active_order: &active_order, pin_keys: &pin_keys, active_keys: &active_keys, writable: &writable, now };
            let plan = plan_drop(&dropped, &target).map(|plan| match plan {
                Plan::Settle => json!(["settle"]),
                Plan::Reorder(writes) => json!(["reorder", writes]),
                Plan::Pin { key, others } => json!(["pin", key, others]),
                Plan::Activate { writes, unpin, unsettle, wake } => json!(["activate", writes, unpin, unsettle, wake]),
            });
            check("plan", plan.into(), &expect["plan"]);
        }
        Item::Marker(_) => {}
    }
}

fn keys(input: &Value, expect: &Value, check: Check) {
    let pairs: Vec<Value> = input["pairs"].as_array().unwrap().iter().map(|pair| key_between(pair[0].as_str(), pair[1].as_str()).into()).collect();
    check("between", pairs.into(), &expect["pairs"]);
    let times: Vec<String> = input["times"].as_array().unwrap().iter().map(|at| active_order_key_at(at.as_i64().unwrap())).collect();
    check("times", times.into(), &expect["times"]);
    let mut names = strings(&input["names"]);
    names.sort_by(|a, b| compare(a, b));
    check("names", names.into(), &expect["names"]);
}

fn snoozes(input: &Value, expect: &Value, check: Check) {
    let at = input["now"].as_i64().unwrap();
    let now = jiff::Timestamp::from_millisecond(at).unwrap().to_zoned_datetime(jiff::tz::TimeZone::system());
    let rules = read_presets(&json!({ "snoozePresets": input["rules"] }));
    let found: Vec<Value> = presets(&rules, &now).into_iter().map(|preset| json!([preset.label, preset.when, preset.until])).collect();
    check("presets", found.into(), &expect["presets"]);
    let custom = |custom: &Value| {
        let text = |key: &str| custom[key].as_str().unwrap().to_owned();
        let unit = |unit: &Value| if unit == "minutes" { Unit::Minutes } else if unit == "hours" { Unit::Hours } else { Unit::Days };
        custom_snooze(&if custom["mode"] == "date" { CustomSnooze::Until { date: text("date"), time: text("time") } } else { CustomSnooze::For { amount: text("amount"), unit: unit(&custom["unit"]) } }, &now)
    };
    let found: Vec<_> = input["custom"].as_array().unwrap().iter().map(custom).collect();
    check("custom", json!(found), &expect["custom"]);
    let labels: Vec<String> = input["wakes"].as_array().unwrap().iter().map(|until| wake_label(until.as_i64().unwrap(), at)).collect();
    check("labels", labels.into(), &expect["wakes"]);
}

fn projects(input: &Value, expect: &Value, check: Check) {
    let project = |project: &Value| {
        let shell: OrchestrationProjectShell = serde_json::from_value(project["shell"].clone()).unwrap();
        Project::new(project["environment"].as_str().unwrap(), &shell, None)
    };
    let projects: Vec<Project> = input["projects"].as_array().unwrap().iter().map(project).collect();
    let grouping = serde_json::from_value(input["mode"].clone()).unwrap();
    let group = |mut group: ProjectGroup| {
        group.projects.sort();
        json!([group.key, group.label, projects[group.members[0]].key, group.projects, group.pinned, group.archived])
    };
    let groups = group_projects(&projects, grouping);
    let folders = project_folders(&groups, &serde_json::from_value(input["selected"].clone()).unwrap());
    let (rows, _) = threads(&input["rows"]);
    let refs: Vec<_> = rows.iter().collect();
    let held = folder_threads(&folders, &refs).map(|(folder, threads)| json!([folder.key, threads.iter().map(|thread| thread.id()).collect::<Vec<_>>()]));
    check("folders", held.collect(), &expect["folders"]);
    check("groups", groups.into_iter().map(group).collect(), &expect["groups"]);
}

fn olders(input: &Value, expect: &Value, check: Check) {
    let (threads, _) = threads(&input["rows"]);
    let cuts: HashMap<String, Option<Cut>> = serde_json::from_value::<Vec<(String, Option<Cut>)>>(input["cuts"].clone()).unwrap().into_iter().collect();
    let unloaded = |scope: &Value| {
        let environment = scope["environmentId"].as_str().unwrap();
        let ids = scope["projectIds"].is_array().then(|| strings(&scope["projectIds"]));
        let projects = ids.as_ref().map(|ids| ids.iter().map(String::as_str).collect());
        cuts[environment].as_ref().map_or(0, |cut| Older::new(cut).unloaded(threads.iter().filter(|thread| thread.environment() == environment), projects.as_ref()))
    };
    check("unloaded", input["scopes"].as_array().unwrap().iter().map(unloaded).collect(), &expect["unloaded"]);
    let older = |pages: &Value| {
        let mut older = Older::new(&Cut { as_of_sequence: 0, before: "2026-12-24T12:00:00.000Z".into(), counts: vec![] });
        older.failed = pages["status"] == "failed";
        older.frontier = pages["frontier"]["settledAt"].as_str().map(|at| OlderCursor { at: millis(at), text: at.into(), id: pages["frontier"]["threadId"].as_str().map(str::to_owned) });
        older
    };
    let olders: Vec<Older> = input["frontiers"].as_array().unwrap().iter().map(older).collect();
    check("frontier", Older::shared_frontier(&olders).map(|cursor| json!([cursor.at, cursor.id])).into(), &expect["frontier"]);
}
