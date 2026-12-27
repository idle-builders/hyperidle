//! What the open screen shows, as topics of the live connection, and reading it again when one of
//! them changes.

use crate::{State, app::Command, live, navigation::Destination};
use std::collections::BTreeSet;

/// One thing on screen that is read from the workspace.
#[derive(Clone, Copy)]
enum Part {
    Reader,
    You,
    Work,
    Follows,
    Team,
    Person,
    Plugins,
    Workflows,
    Document,
    Review,
}

impl State {
    /// Each part on screen with the topics that change it.
    fn parts(&self) -> Vec<(Part, Vec<String>)> {
        let Ok(session) = &self.status else {
            return Vec::new();
        };
        if session.user.is_empty() {
            return Vec::new();
        }
        let me = format!("user:{}", session.user);
        let named = |topics: &[&str]| topics.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        match self.navigation.destination {
            Destination::Home if self.you.open => {
                let mut topics = named(&["users"]);
                match self.you.card_thread() {
                    Some(thread) => {
                        topics.push(format!("thread:{thread}"));
                    }
                    None => {
                        topics.extend(named(&["conversations", "tasks"]));
                        topics.push(me);
                    }
                }
                vec![(Part::You, topics)]
            }
            Destination::Home if let Some(review) = &self.navigation.review => {
                vec![(Part::Review, review.topics())]
            }
            Destination::Home => {
                let mut topics = named(&["tasks", "users"]);
                topics.extend(self.reader.topics());
                vec![(Part::Reader, topics)]
            }
            Destination::Work => vec![(Part::Work, self.navigation.work.topics())],
            Destination::Follows => vec![(Part::Follows, vec![me])],
            Destination::Team => vec![(Part::Team, self.navigation.team.topics())],
            Destination::Forms => Vec::new(),
            Destination::Person => {
                vec![(Part::Person, self.navigation.person.topics(&session.user))]
            }
            Destination::Plugins => vec![(Part::Plugins, named(&["users"]))],
            Destination::Workflows => vec![(Part::Workflows, named(&["users"]))],
            Destination::Knowledge => vec![(Part::Document, self.navigation.knowledge.topics())],
        }
    }

    /// The open screen's and, beside it, the sidebar's and the app pane's.
    pub(crate) fn topics(&self) -> BTreeSet<String> {
        let mut topics: BTreeSet<String> = self.parts().into_iter().flat_map(|(_, t)| t).collect();
        if let Some(sidebar) = &self.sidebar {
            topics.extend(sidebar.data.topics());
        }
        if let Some(pane) = &self.pane {
            topics.extend(pane.topics().iter().cloned());
        }
        #[cfg(target_os = "macos")]
        topics.extend(self.huddle_topic());
        topics
    }

    fn reread_part(&mut self, part: Part) {
        match part {
            Part::Reader => self.reader.reread(),
            Part::You => self.you.refresh_now(),
            Part::Work => self.navigation.work.reread(),
            Part::Follows => self.navigation.follows.reread(),
            Part::Team => self.navigation.team.reread(),
            Part::Person => self.navigation.person.reread(),
            Part::Plugins => self.navigation.plugins.reread(),
            Part::Workflows => self.navigation.routines.reread(),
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
                sidebar.data.reload_users();
            }
        }
        if let Some(pane) = &mut self.pane {
            pane.changed(topic);
        }
        #[cfg(target_os = "macos")]
        self.huddle_changed(topic);
        for (part, topics) in self.parts() {
            if topics.iter().any(|t| t == topic) {
                match part {
                    // Each of its reads has topics of its own.
                    Part::Reader => self.reader.changed(topic),
                    Part::Work => self.navigation.work.changed(topic),
                    Part::Person => self.navigation.person.changed(topic),
                    Part::Team => self.navigation.team.changed(topic),
                    Part::Document => self.navigation.knowledge.changed(topic),
                    Part::Review => {
                        if let Some(review) = &mut self.navigation.review {
                            review.changed(topic);
                        }
                    }
                    _ => self.reread_part(part),
                }
            }
        }
    }

    pub(crate) fn poll_live(&mut self) -> bool {
        let mut changed = false;
        while let Some(event) = self.live.as_ref().and_then(live::Live::next) {
            changed = true;
            match event {
                live::Event::Changed(topic) => self.changed(&topic),
                live::Event::Again => {
                    if let Some(sidebar) = &mut self.sidebar {
                        sidebar.data.reload();
                    }
                    if let Some(pane) = &mut self.pane {
                        pane.reload();
                    }
                    #[cfg(target_os = "macos")]
                    self.read_roster();
                    for (part, _) in self.parts() {
                        self.reread_part(part);
                    }
                }
                live::Event::Signal { from, huddle, data } => {
                    #[cfg(target_os = "macos")]
                    self.huddle_signal(&huddle, &from, &data);
                    #[cfg(not(target_os = "macos"))]
                    let _ = (from, huddle, data);
                }
                live::Event::Dropped => {
                    #[cfg(target_os = "macos")]
                    self.huddle_dropped();
                    // The workspace may have restarted elsewhere, or signed this person out.
                    if let Some(commands) = &self.commands {
                        let _ = commands.send(Command::Check);
                    }
                }
            }
        }
        changed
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
        if let Some(live) = &mut self.live {
            live.show(who, topics);
        }
    }
}
