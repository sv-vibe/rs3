//! Edits of one file on their way to the server. Follows `fileSaveCoordinator.ts` and
//! `fileSaveSessions.ts`: one write at a time, and never over a text nobody has seen.
use super::revision;

/// What was typed and is not known to be saved.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub text: String,
    /// The texts a save may replace on disk. `None` once the user chose to replace any.
    pub replaces: Option<Vec<String>>,
    /// The file holds another text than those, so the user has to choose.
    pub changed_on_disk: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    ChangedOnDisk,
    /// It was sent and no answer came, so the file may hold it.
    Unknown,
    Other,
}

/// What to do after a write.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    /// Nothing until the next edit.
    Settled,
    /// More was typed meanwhile: save after the usual pause.
    Later,
    Now,
}

#[derive(Debug, Default)]
pub struct Session {
    draft: Option<Draft>,
    edits: u64,
    /// The write under way: which edit it holds, and its text.
    sending: Option<(u64, String)>,
    /// Someone waits for everything to be written, such as a closing tab.
    is_flushing: bool,
    /// A write that fails while its tab closes gets one more try.
    retries: bool,
}

impl Session {
    /// A recovered edit always needs confirmation, even if the previous save was unconditional.
    pub fn recover(&mut self, text: String) {
        self.draft = Some(Draft { text, replaces: Some(vec![]), changed_on_disk: true });
    }

    /// `shown` is the text the edit was made in, which is what its save may replace.
    pub fn edit(&mut self, text: String, shown: &str) {
        self.edits += 1;
        self.is_flushing = false;
        self.retries = false;
        match &mut self.draft {
            Some(draft) => draft.text = text,
            None => self.draft = Some(Draft { text, replaces: Some(vec![revision(shown)]), changed_on_disk: false }),
        }
    }

    pub fn draft(&self) -> Option<&Draft> {
        self.draft.as_ref()
    }

    pub fn is_saving(&self) -> bool {
        self.sending.is_some()
    }

    /// The user's decision to replace whatever the file holds is on its way.
    pub fn is_overwriting(&self) -> bool {
        self.draft.as_ref().is_some_and(|draft| draft.replaces.is_none())
    }

    pub fn flush(&mut self) {
        self.is_flushing = true;
        self.retries = self.sending.is_some();
    }

    /// The write to make now, if any: its text, and the revisions it may replace.
    pub fn next(&mut self) -> Option<(String, Option<Vec<String>>)> {
        let draft = self.draft.as_ref().filter(|draft| self.sending.is_none() && (!draft.changed_on_disk || draft.replaces.is_none()))?;
        self.sending = Some((self.edits, draft.text.clone()));
        Some((draft.text.clone(), draft.replaces.clone()))
    }

    pub fn finish(&mut self, result: Result<(), Refusal>) -> Change {
        let Some((edit, sent)) = self.sending.take() else { return Change::Settled };
        let Some(draft) = &mut self.draft else { return Change::Settled };
        let is_latest = edit == self.edits;
        match result {
            // An undo back to the text that was just saved leaves nothing to send.
            Ok(()) if draft.text == sent => {
                self.draft = None;
                self.is_flushing = false;
                return Change::Settled;
            }
            Ok(()) => (draft.replaces, draft.changed_on_disk) = (Some(vec![revision(&sent)]), false),
            // The decision covered one save, so the question is open again.
            Err(_) if draft.replaces.is_none() => draft.replaces = Some(vec![]),
            Err(Refusal::ChangedOnDisk) => draft.changed_on_disk = true,
            Err(Refusal::Unknown) => draft.replaces.get_or_insert_default().push(revision(&sent)),
            Err(Refusal::Other) => {}
        }
        let retries = std::mem::take(&mut self.retries) && result.is_err();
        if is_latest && !retries || self.draft.as_ref().is_some_and(|draft| draft.changed_on_disk) {
            self.is_flushing = false;
            return Change::Settled;
        }
        if self.is_flushing { Change::Now } else { Change::Later }
    }

    /// Saves over the file, whatever it holds.
    pub fn overwrite(&mut self) {
        if let Some(draft) = &mut self.draft {
            draft.replaces = None;
        }
    }

    pub fn discard(&mut self) {
        self.draft = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_typed_during_a_save_replaces_only_what_that_save_wrote() {
        let mut session = Session::default();
        session.edit("one".into(), "");
        assert_eq!(session.next(), Some(("one".into(), Some(vec![revision("")]))));
        session.edit("two".into(), "one");
        assert_eq!(session.next(), None);
        assert_eq!(session.finish(Ok(())), Change::Later);
        assert_eq!(session.next(), Some(("two".into(), Some(vec![revision("one")]))));
        assert_eq!(session.finish(Ok(())), Change::Settled);
        assert_eq!(session.draft(), None);
    }

    #[test]
    fn a_file_changed_elsewhere_is_replaced_only_when_the_user_says_so() {
        let mut session = Session::default();
        session.edit("mine".into(), "old");
        session.next();
        assert_eq!(session.finish(Err(Refusal::ChangedOnDisk)), Change::Settled);
        session.edit("mine too".into(), "old");
        assert_eq!(session.next(), None);
        session.overwrite();
        assert_eq!(session.next(), Some(("mine too".into(), None)));
        assert_eq!(session.finish(Err(Refusal::Other)), Change::Settled);
        assert_eq!(session.next(), None);
        session.discard();
        assert_eq!(session.draft(), None);
    }

    #[test]
    fn a_save_without_an_answer_is_not_taken_for_a_change_by_someone_else() {
        let mut session = Session::default();
        session.edit("a".into(), "");
        session.next();
        session.flush();
        assert_eq!(session.finish(Err(Refusal::Unknown)), Change::Now);
        assert_eq!(session.next(), Some(("a".into(), Some(vec![revision(""), revision("a")]))));
        assert_eq!(session.finish(Err(Refusal::Other)), Change::Settled);
        assert_eq!(session.draft().unwrap().text, "a");
    }
}
