//! Puts a merge request's comments, threads and commits in order, as `pullRequestDetail.logic.ts` does.
use super::list::time;
use rs3_wire::generated::{IssueActor as Actor, PullRequestActivity as Activity, PullRequestComment as Comment, PullRequestCommentKind as Kind, PullRequestCommit as Commit, PullRequestThreadComment as ThreadComment};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq)]
pub struct Thread {
    pub id: String,
    /// Where it was written, if it is about a line.
    pub path: Option<String>,
    pub line: Option<i64>,
    pub is_resolved: bool,
    pub is_outdated: bool,
    pub can_resolve: Option<bool>,
    /// Oldest first; the first one opened the thread.
    pub comments: Vec<Comment>,
    pub more_replies: usize,
    pub cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Comment(Comment),
    Thread(Thread),
}

impl Item {
    pub fn id(&self) -> &str {
        match self {
            Item::Comment(comment) => &comment.id,
            Item::Thread(thread) => &thread.id,
        }
    }

    pub fn at(&self) -> &str {
        match self {
            Item::Comment(comment) => &comment.created_at,
            Item::Thread(thread) => &thread.comments[0].created_at,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Filter {
    pub bots: bool,
    pub resolved: bool,
}

fn instant(iso: &str) -> i64 {
    time(iso).unwrap_or_default()
}

fn in_thread(comment: &ThreadComment, path: Option<&str>) -> Comment {
    Comment {
        approval_confirmed: None,
        author: comment.author.clone(),
        body: comment.body.clone(),
        can_edit: comment.can_edit,
        created_at: comment.created_at.clone(),
        edited_at: comment.edited_at.clone(),
        id: comment.id.clone(),
        kind: Kind::ReviewComment,
        path: path.map(str::to_owned),
        reactions: comment.reactions.clone(),
        review_state: None,
        url: comment.url.clone(),
    }
}

pub fn threads(activity: &Activity) -> Vec<Thread> {
    let by_id: HashMap<&str, &Comment> = activity.comments.iter().map(|comment| (comment.id.as_str(), comment)).collect();
    let build = |mut thread: Thread, comments: &[ThreadComment], count: Option<i64>| {
        thread.comments = comments.iter().map(|comment| by_id.get(comment.id.as_str()).map_or_else(|| in_thread(comment, thread.path.as_deref()), |held| (*held).clone())).collect();
        thread.comments.sort_by_key(|comment| instant(&comment.created_at));
        thread.more_replies = (count.unwrap_or_default().max(0) as usize).saturating_sub(comments.len());
        (!thread.comments.is_empty()).then_some(thread)
    };
    let review = activity.review_threads.iter().filter_map(|held| {
        let thread = Thread { id: held.id.clone(), path: Some(held.path.clone()), line: held.line, is_resolved: held.is_resolved, is_outdated: held.is_outdated, can_resolve: held.can_resolve, comments: vec![], more_replies: 0, cursor: held.next_comments_cursor.clone() };
        build(thread, &held.comments, held.comment_count)
    });
    let overview = activity.overview_threads.iter().flatten().filter_map(|held| {
        let thread = Thread { id: held.id.clone(), path: None, line: None, is_resolved: held.is_resolved, is_outdated: held.is_outdated, can_resolve: held.can_resolve, comments: vec![], more_replies: 0, cursor: held.next_comments_cursor.clone() };
        build(thread, &held.comments, held.comment_count)
    });
    let mut threads: Vec<Thread> = review.chain(overview).collect();
    threads.sort_by_key(|thread| instant(&thread.comments[0].created_at));
    threads
}

/// Every comment and thread, oldest first.
pub fn conversation(activity: &Activity) -> Vec<Item> {
    let threads = threads(activity);
    let claimed: HashSet<String> = threads.iter().flat_map(|thread| &thread.comments).map(|comment| comment.id.clone()).collect();
    let (mut items, mut threads) = (vec![], threads.into_iter().peekable());
    for comment in activity.comments.iter().filter(|comment| !claimed.contains(&comment.id)) {
        while let Some(thread) = threads.next_if(|thread| instant(&thread.comments[0].created_at) < instant(&comment.created_at)) {
            items.push(Item::Thread(thread));
        }
        items.push(Item::Comment(comment.clone()));
    }
    items.extend(threads.map(Item::Thread));
    items
}

pub fn verdict(state: Option<&str>) -> Option<&'static str> {
    match state?.trim().to_lowercase().replace('_', "-").as_str() {
        "approved" => Some("Approved"),
        "changes-requested" => Some("Changes requested"),
        "dismissed" => Some("Review dismissed"),
        _ => None,
    }
}

/// Someone's latest review.
#[derive(Clone, Debug, PartialEq)]
pub struct Review {
    pub author: Option<Actor>,
    /// `APPROVED`, `CHANGES_REQUESTED` or `COMMENTED`.
    pub state: String,
    /// Commits came after it.
    pub is_outdated: bool,
}

/// Where each reviewer stands, as `pullRequestReviewers.ts` decides it.
pub fn reviews(activity: &Activity) -> Vec<Review> {
    let newest = activity.commits.iter().filter_map(|commit| time(&commit.committed_date)).max();
    let mut verdicts: Vec<(String, &Comment, String)> = vec![];
    let mut remarks = verdicts.clone();
    for review in activity.comments.iter().filter(|comment| comment.kind == Kind::Review) {
        let state = review.review_state.as_deref().unwrap_or_default().trim().to_uppercase().replace('-', "_");
        let into = match state.as_str() {
            "APPROVED" | "CHANGES_REQUESTED" | "DISMISSED" => &mut verdicts,
            "COMMENTED" => &mut remarks,
            _ => continue,
        };
        let who = review.author.as_ref().map_or_else(|| format!("ghost:{}", review.id), |author| author.login.to_lowercase());
        match into.iter_mut().find(|(known, ..)| *known == who) {
            Some(held) if time(&review.created_at) >= time(&held.1.created_at) => (held.1, held.2) = (review, state),
            Some(_) => {}
            None => into.push((who, review, state)),
        }
    }
    let mut found: Vec<(String, Review)> = vec![];
    for (who, review, state) in &verdicts {
        if state != "DISMISSED" && review.approval_confirmed != Some(false) {
            let is_outdated = review.approval_confirmed.is_none() && time(&review.created_at) < newest;
            found.push((who.clone(), Review { author: review.author.clone(), state: state.clone(), is_outdated }));
        }
    }
    for author in activity.current_approvers.iter().flatten() {
        let (who, review) = (author.login.to_lowercase(), Review { author: Some(author.clone()), state: "APPROVED".into(), is_outdated: false });
        match found.iter_mut().find(|(known, _)| *known == who) {
            Some(held) => held.1 = review,
            None => found.push((who, review)),
        }
    }
    for (who, review, state) in remarks {
        if !verdicts.iter().any(|(known, ..)| *known == who) && !found.iter().any(|(known, _)| *known == who) {
            found.push((who, Review { author: review.author.clone(), state, is_outdated: false }));
        }
    }
    found.into_iter().map(|(_, review)| review).collect()
}

fn shown(comment: &Comment, filter: Filter, provider: &str) -> bool {
    let verdict = verdict(comment.review_state.as_deref());
    let dismissed = verdict == Some("Review dismissed");
    // GitLab reports a withdrawn approval this way, which stays worth reading.
    if comment.review_state.as_deref() == Some("DISMISSED") && provider == "gitlab" && comment.kind == Kind::Review {
        return true;
    }
    if !filter.resolved && dismissed {
        return false;
    }
    let bot = comment.author.as_ref().is_some_and(|author| author.is_bot == Some(true));
    filter.bots || !bot || matches!(verdict, Some("Approved" | "Changes requested"))
}

pub fn filter(items: Vec<Item>, filter: Filter, provider: &str) -> Vec<Item> {
    let keeps = |item: &Item| match item {
        Item::Comment(comment) => shown(comment, filter, provider),
        Item::Thread(thread) => (filter.resolved || !thread.is_resolved) && thread.comments.iter().any(|comment| shown(comment, filter, provider)),
    };
    items.into_iter().filter(keeps).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Opened(Option<Actor>),
    Commit(Commit),
    Item(Item),
    Merged(Option<Actor>),
    Closed,
}

/// Everything that happened, with the time it did, newest first.
pub fn timeline(detail: &rs3_wire::generated::PullRequestDetail, commits: &[Commit], items: Vec<Item>) -> Vec<(String, Event)> {
    let mut events = vec![(detail.created_at.clone(), Event::Opened(detail.author.clone()))];
    events.extend(commits.iter().map(|commit| (commit.committed_date.clone(), Event::Commit(commit.clone()))));
    events.extend(items.into_iter().map(|item| (item.at().to_owned(), Event::Item(item))));
    match (&detail.merged_at, &detail.closed_at) {
        (Some(at), _) => events.push((at.clone(), Event::Merged(detail.merged_by.clone()))),
        (None, Some(at)) => events.push((at.clone(), Event::Closed)),
        _ => {}
    }
    events.sort_by_key(|(at, _)| instant(at));
    events.reverse();
    events
}
