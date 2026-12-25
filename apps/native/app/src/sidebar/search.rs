//! Finds threads by what is typed: their names here, their messages on the server.
use gpui_kit::SharedString;
use rs3_core::{
    search::{self, Message, Subject},
    state::list::ListThread,
};
use std::{collections::HashMap, sync::Arc};

/// Threads made ready for matching. One is prepared again only after it changes.
#[derive(Default)]
pub struct Names(HashMap<Arc<str>, (Arc<ListThread>, SharedString, Subject)>);

pub struct Hit<'a> {
    pub thread: &'a Arc<ListThread>,
    /// The part of a message that matches, for a thread found by its messages.
    pub snippet: Option<SharedString>,
}

impl Names {
    /// The threads that match, best first: those found by name, then by their messages.
    /// `project` and `environment` name what a thread is in.
    pub fn find<'a>(&mut self, threads: &[&'a Arc<ListThread>], typed: &str, messages: &[Message], project: impl Fn(&ListThread) -> SharedString, environment: impl Fn(&ListThread) -> Option<SharedString>, now: i64) -> Vec<Hit<'a>> {
        for &thread in threads {
            let project = project(thread);
            if self.0.get(&thread.key).is_none_or(|(held, name, _)| !Arc::ptr_eq(held, thread) || *name != project) {
                let subject = subject(thread, &project, environment(thread));
                self.0.insert(thread.key.clone(), (thread.clone(), project, subject));
            }
        }
        let subjects: Vec<&Subject> = threads.iter().map(|thread| &self.0[&thread.key].2).collect();
        let named = search::rank_threads(&subjects, typed, now as f64, None, false);
        let mut hits: Vec<Hit> = named.iter().map(|(at, _)| Hit { thread: threads[*at], snippet: None }).collect();
        let by_id: HashMap<String, &Subject> = threads.iter().zip(&subjects).map(|(thread, subject)| (thread.key.to_string(), *subject)).collect();
        for message in search::rank_messages(messages.to_vec(), &by_id, typed, now as f64) {
            let snippet = SharedString::from(message.snippet.split_whitespace().collect::<Vec<_>>().join(" "));
            match hits.iter_mut().find(|hit| *hit.thread.key == *message.thread) {
                Some(hit) => hit.snippet = Some(snippet),
                None => hits.extend(threads.iter().find(|thread| *thread.key == *message.thread).map(|thread| Hit { thread, snippet: Some(snippet) })),
            }
        }
        hits
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

fn subject(thread: &ListThread, project: &str, environment: Option<SharedString>) -> Subject {
    let opens = thread.opens.as_ref().map(|opens| search::Opens {
        opened_at: opens.opened_at.0,
        scored_at: opens.scored_at.map(|at| at.0),
        score: opens.score.0,
        picks: vec![],
    });
    Subject {
        id: thread.key.to_string(),
        title: thread.title.clone(),
        branch: thread.branch.clone(),
        project: Some(project.to_owned()),
        environment: environment.map(String::from),
        pull_requests: thread.pull_requests.iter().map(|found| search::PullRequest { number: found.number, title: None, references: vec![found.url.clone()] }).collect(),
        activity_at: Some(thread.activity_at() as f64),
        opens,
        settled: thread.settled,
        pinned: thread.is_pinned(),
        ..Default::default()
    }
}
