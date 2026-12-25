use super::list::time;
use rs3_wire::generated::{PullRequestChecksState as Checks, PullRequestMergeability as Mergeability, PullRequestReviewDecision as Review, PullRequestState as State, ThreadPullRequestLink as Link, ThreadPullRequestLinkSource as Source};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sort { Ready, Blocked, Updated, Number }

impl Sort {
    pub const ALL: [Self; 4] = [Self::Ready, Self::Blocked, Self::Updated, Self::Number];

    pub fn key(self) -> &'static str {
        match self { Self::Ready => "ready", Self::Blocked => "blocked", Self::Updated => "updated", Self::Number => "number" }
    }
}

pub fn visible(link: &Link) -> bool { link.source != Source::StackDismissed }

fn repository(link: &Link) -> String {
    let path = link.repository.trim().trim_matches('/').trim_end_matches(".git").to_lowercase();
    let host = url::Url::parse(&link.url).ok().filter(|url| {
        url.path().split_once("/-/merge_requests/").is_some_and(|(repo, tail)| {
            repo.trim_matches('/').eq_ignore_ascii_case(&path) && tail.split('/').next().and_then(|n| n.parse().ok()) == Some(link.number)
        })
    }).and_then(|url| url.port().zip(url.host_str()).map(|(port, host)| format!("{host}:{port}")));
    format!("{}/{path}", host.unwrap_or_else(|| link.host.trim().to_lowercase()))
}

fn open(link: &Link) -> bool { link.snapshot.as_ref().is_none_or(|snapshot| snapshot.state == State::Open) }

fn landed_before(link: &Link, parent: &Link) -> bool {
    link.snapshot.as_ref().filter(|s| s.state != State::Open)
        .and_then(|s| s.merged_at.as_ref().and_then(Option::as_ref).or(s.closed_at.as_ref().and_then(Option::as_ref)))
        .and_then(|date| time(date)).zip(time(&parent.linked_at)).is_some_and(|(landed, linked)| landed < linked)
}

fn rank(link: &Link, sort: Sort) -> i64 {
    if sort == Sort::Number { return link.number; }
    let Some(s) = &link.snapshot else { return if sort == Sort::Blocked { 4 } else { 2 } };
    let conflict = s.mergeability == Some(Mergeability::Conflicting);
    let passing = s.checks_state.as_ref().and_then(Option::as_ref) == Some(&Checks::Passing);
    let approved = s.review_decision.as_ref().and_then(Option::as_ref) == Some(&Review::Approved);
    match sort {
        Sort::Blocked if s.state != State::Open => 6,
        Sort::Blocked if conflict => 0,
        Sort::Blocked if s.review_decision.as_ref().and_then(Option::as_ref) == Some(&Review::ChangesRequested) => 1,
        Sort::Blocked if s.checks_state.as_ref().and_then(Option::as_ref) == Some(&Checks::Failing) => 2,
        Sort::Blocked if s.is_draft => 3,
        Sort::Blocked if passing && approved => 5,
        Sort::Blocked => 4,
        _ if conflict => 4,
        _ if s.state != State::Open => 3,
        _ if s.is_draft => 2,
        _ if passing && approved => 0,
        _ if passing => 1,
        _ => 2,
    }
}

pub struct Line {
    pub index: usize,
    pub depth: usize,
    pub position: usize,
    pub size: usize,
}

pub fn lines(links: &[Link], sort: Sort) -> Vec<Line> {
    let visible: Vec<_> = (0..links.len()).filter(|&i| visible(&links[i])).collect();
    let repositories: Vec<_> = links.iter().map(repository).collect();
    let identity = |i: usize| (repositories[i].as_str(), links[i].number);
    let mut chains = Vec::new();
    let mut native = Vec::<Vec<usize>>::new();
    let mut stacks = HashMap::new();
    let mut placed = HashSet::new();
    for &i in &visible {
        if let Some(stack) = &links[i].stack {
            let group = *stacks.entry((&repositories[i], &stack.id)).or_insert_with(|| {
                native.push(Vec::new());
                native.len() - 1
            });
            native[group].push(i);
        }
    }
    for mut members in native {
        let numbers: HashSet<_> = members.iter().map(|&i| links[i].number).collect();
        let layers = members.iter().filter_map(|&i| links[i].stack.as_ref()).map(|s| &s.layers)
            .min_by_key(|layers| std::cmp::Reverse((layers.iter().filter(|layer| numbers.contains(&layer.number)).count(), layers.len()))).unwrap();
        let order: HashMap<_, _> = layers.iter().enumerate().map(|(index, layer)| (layer.number, index)).collect();
        members.sort_by_key(|&i| order.get(&links[i].number).copied().unwrap_or(layers.len()));
        placed.extend(members.iter().map(|&i| identity(i)));
        chains.push(members.into_iter().enumerate().map(|(depth, i)| (i, depth)).collect::<Vec<_>>());
    }

    let remaining: Vec<_> = visible.into_iter().filter(|&i| !placed.contains(&identity(i))).collect();
    let branch = |i: usize, branch| (repositories[i].as_str(), branch);
    let mut candidates = HashMap::<_, Vec<usize>>::new();
    for &i in &remaining {
        if let Some(s) = &links[i].snapshot {
            candidates.entry(branch(i, s.head_branch.as_str())).or_default().push(i);
        }
    }
    let heads: HashMap<_, _> = candidates.into_iter().filter_map(|(key, mut members)| {
        if members.len() > 1 { members.retain(|&i| open(&links[i])); }
        match members.as_slice() { [i] => Some((key, *i)), _ => None }
    }).collect();
    let parent = |i: usize| {
        let s = links[i].snapshot.as_ref()?;
        heads.get(&branch(i, s.base_branch.as_str())).copied()
            .filter(|&p| p != i && !landed_before(&links[i], &links[p]))
    };
    let mut children = HashMap::<_, Vec<usize>>::new();
    for &i in &remaining {
        if let Some(p) = parent(i) { children.entry(identity(p)).or_default().push(i); }
    }
    for &i in &remaining {
        if parent(i).is_some() { continue; }
        let mut chain = Vec::new();
        let mut pending = vec![(i, 0)];
        while let Some((i, depth)) = pending.pop() {
            if !placed.insert(identity(i)) { continue; }
            chain.push((i, depth));
            if let Some(children) = children.get(&identity(i)) {
                pending.extend(children.iter().rev().map(|&child| (child, depth + 1)));
            }
        }
        if !chain.is_empty() { chains.push(chain); }
    }
    for i in remaining {
        if !placed.contains(&identity(i)) { chains.push(vec![(i, 0)]); }
    }
    chains.sort_by_cached_key(|chain| std::cmp::Reverse(chain.iter().map(|&(i, _)| {
        let link = &links[i];
        time(link.snapshot.as_ref().and_then(|s| s.updated_at.as_deref()).unwrap_or(&link.linked_at)).unwrap_or_default()
    }).max().unwrap_or_default()));
    if sort != Sort::Updated {
        chains.sort_by_cached_key(|chain| {
            let link = &links[chain[0].0];
            let repo = if sort == Sort::Number { format!("{}/{}", link.host, link.repository) } else { String::new() };
            (repo, chain.iter().map(|&(i, _)| rank(&links[i], sort)).min().unwrap_or_default())
        });
    }
    chains.into_iter().flat_map(|chain| {
        let size = chain.len();
        chain.into_iter().enumerate().map(move |(position, (index, depth))| Line { index, depth, position, size })
    }).collect()
}

#[test]
#[ignore = "generate RS3_LINKED_CASES with conformance/linked.mjs"]
fn linked_matches_web() {
    use serde_json::{Value, json};
    let cases: Vec<Value> = serde_json::from_slice(&std::fs::read(std::env::var("RS3_LINKED_CASES").unwrap()).unwrap()).unwrap();
    for (number, case) in cases.iter().enumerate() {
        let links: Vec<Link> = serde_json::from_value(case["links"].clone()).unwrap();
        let indices: Vec<_> = (0..links.len()).filter(|&i| visible(&links[i])).collect();
        assert_eq!(json!(indices), case["visible"], "case {number}");
        for sort in Sort::ALL {
            let actual: Vec<_> = lines(&links, sort).into_iter().map(|line| {
                json!([line.index, line.depth, (line.position == 0 && line.size > 1).then_some(line.size)])
            }).collect();
            assert_eq!(json!(actual), case["sorts"][sort.key()], "case {number}, {}", sort.key());
        }
    }
}
