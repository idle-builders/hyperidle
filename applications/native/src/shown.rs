//! What the open screen shows, as topics of the live connection, and reading it again when one of
//! them changes.

use crate::{State, app::Command, live, navigation::Destination};
use std::collections::BTreeSet;

/// One thing on screen that is read from the workspace.
#[derive(Clone, Copy)]
enum Part {
    Reader,
    Work,
    Team,
    Person,
    Plugin,
    Workflow,
    Document,
    Review,
}

impl State {
    /// The part on screen with the topics that change it.
    fn part(&self) -> Option<(Part, Vec<String>)> {
        let Ok(session) = &self.status else {
            return None;
        };
        if session.user.is_empty() {
            return None;
        }
        let named = |topics: &[&str]| topics.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        Some(match self.navigation.destination {
            Destination::Home if let Some(review) = &self.navigation.review => {
                (Part::Review, review.topics())
            }
            Destination::Home => {
                let mut topics = named(&["tasks", "users"]);
                topics.extend(self.reader.topics());
                (Part::Reader, topics)
            }
            Destination::Work => (Part::Work, self.navigation.work.topics()),
            Destination::Team => (Part::Team, self.navigation.team.topics()),
            Destination::Person => (Part::Person, self.navigation.person.topics(&session.user)),
            Destination::Plugin => (Part::Plugin, named(&["users"])),
            Destination::Workflow => (Part::Workflow, named(&["users"])),
            Destination::Knowledge => (Part::Document, self.navigation.knowledge.topics()),
        })
    }

    /// The open screen's and, beside it, the sidebar's and the app pane's.
    pub(crate) fn topics(&self) -> BTreeSet<String> {
        let shown = self.part().into_iter().flat_map(|(_, t)| t);
        let mut topics: BTreeSet<String> = shown.collect();
        if let Some(sidebar) = &self.sidebar {
            topics.extend(sidebar.data.topics());
        }
        if let Some(pane) = &self.pane {
            topics.extend(pane.topics().iter().cloned());
        }
        topics.extend(self.asked_topics());
        #[cfg(target_os = "macos")]
        topics.extend(self.huddle_topic());
        topics
    }

    fn reread_part(&mut self, part: Part) {
        match part {
            Part::Reader => self.reader.reread(),
            Part::Work => self.navigation.work.reread(),
            Part::Team => self.navigation.team.reread(),
            Part::Person => self.navigation.person.reread(),
            Part::Plugin => self.navigation.plugins.reread(),
            Part::Workflow => self.navigation.workflow.reread(),
            Part::Document => self.navigation.knowledge.reread(),
            Part::Review => {
                if let Some(review) = &mut self.navigation.review {
                    review.reread_all();
                }
            }
        }
    }

    /// Something under `topic` changed: what shows it reads again.
    pub(crate) fn changed(&mut self, topic: &str) {
        if let Some(sidebar) = &mut self.sidebar {
            sidebar.data.changed(topic);
            let open = self.reader.thread_id();
            if open.is_some_and(|id| topic.strip_prefix("thread:") == Some(id)) {
                sidebar.data.users_changed();
            }
        }
        if let Some(pane) = &mut self.pane {
            pane.changed(topic);
        }
        self.asked_changed(topic);
        #[cfg(target_os = "macos")]
        self.huddle_changed(topic);
        let shown = self
            .part()
            .filter(|(_, topics)| topics.iter().any(|t| t == topic));
        if let Some((part, _)) = shown {
            match part {
                // Each of its reads has topics of its own.
                Part::Reader => self.reader.changed(topic),
                Part::Work => self.navigation.work.changed(topic),
                Part::Person => self.navigation.person.changed(topic),
                Part::Plugin => self.navigation.plugins.changed(topic),
                Part::Workflow => self.workflow_changed(topic),
                Part::Team => self.navigation.team.changed(topic),
                Part::Document => self.navigation.knowledge.changed(topic),
                Part::Review => {
                    if let Some(review) = &mut self.navigation.review {
                        review.changed(topic);
                    }
                }
            }
        }
    }

    pub(crate) fn poll_live(&mut self) -> bool {
        let mut changed = false;
        // The connection is back: read after the rest, so each list starts once.
        let mut again = false;
        while let Some(event) = self.live.as_ref().and_then(live::Live::next) {
            // A cursor draws nothing by itself: `poll_cursors` says whether it shows.
            if let live::Event::Cursor { document, user, at } = &event {
                self.cursor_heard(document, user, *at);
                continue;
            }
            changed = true;
            match event {
                live::Event::Changed(topic) => self.changed(&topic),
                live::Event::Again => {
                    again = true;
                    self.cursors_lost();
                }
                live::Event::Cursor { .. } => {}
                live::Event::Signal { from, huddle, data } => {
                    #[cfg(target_os = "macos")]
                    self.huddle_signal(&huddle, &from, &data);
                    #[cfg(not(target_os = "macos"))]
                    let _ = (from, huddle, data);
                }
                live::Event::Dropped => {
                    again = false;
                    self.cursors_lost();
                    #[cfg(target_os = "macos")]
                    self.huddle_dropped();
                    // The workspace may have restarted elsewhere, or signed this person out.
                    if let Some(commands) = &self.commands {
                        let _ = commands.send(Command::Check);
                    }
                }
            }
        }
        if again {
            self.read_again();
        }
        changed
    }

    fn read_again(&mut self) {
        if let Some(sidebar) = &mut self.sidebar {
            sidebar.data.reload();
        }
        if let Some(pane) = &mut self.pane {
            pane.reload();
        }
        self.asked_reread();
        #[cfg(target_os = "macos")]
        self.huddle_again();
        if let Some((part, _)) = self.part() {
            self.reread_part(part);
        }
    }

    /// Tells the connection whose workspace this is and what is on screen.
    pub(crate) fn show_live(&mut self) {
        let who = self
            .status
            .as_ref()
            .ok()
            .filter(|s| !s.user.is_empty())
            .map(|s| (s.link.clone(), s.user.clone()));
        let topics = self.topics();
        #[cfg(target_os = "macos")]
        let huddle = self.huddle_id();
        if let Some(live) = &mut self.live {
            live.show(who, topics);
            #[cfg(target_os = "macos")]
            live.huddle(huddle);
        }
    }
}
