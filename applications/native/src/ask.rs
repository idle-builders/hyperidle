use crate::State;
use rune::{TextEdit, Tx};

impl State {
    pub(crate) fn open_ask(&mut self, tx: &mut Tx) {
        if self.conversation.creating || self.conversation.open {
            return;
        }
        let initial = self.find.ask_initial_text();
        self.find.pause();
        let edit = if initial.is_empty() {
            TextEdit::default()
        } else {
            TextEdit::new(initial)
        };
        self.open_panel(edit, tx);
    }

    pub(crate) fn finish_ask(&mut self, thread: &str) {
        let Some((scope, _)) = &self.find.ask else {
            return;
        };
        let Ok(session) = &self.status else { return };
        if session.scope(&scope.thread) != *scope {
            self.find.ask = None;
            return;
        }
        if scope.thread == thread {
            let (scope, question) = self.find.ask.take().unwrap();
            self.seed_question(scope, question);
        }
    }
}

#[cfg(test)]
#[path = "ask_tests.rs"]
mod tests;
