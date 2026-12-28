//! Start.tsx: first start on a fresh install, your name and your company's and Start talking.
use crate::design::controls::FieldBinding;
use crate::design::controls::{Css, accent};
use crate::design::first;
use crate::{State, app::Command};
use rune::{El, Tx, row};

const NAMES: &str = "Your name and your company's, please.";
const NO_AGENT: &str =
    "No agent program is ready. After you start, install Claude Code and sign in to it.";

/// What the page knows beyond its two fields.
#[derive(Default)]
pub struct Start {
    pub problem: Option<&'static str>,
    /// Other workspaces to go back to.
    pub others: bool,
    pub hovered: Option<&'static str>,
}

pub(crate) fn trimmed(value: &str) -> &str {
    value.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}

impl State {
    pub(crate) fn submit(&mut self) {
        if self.pending {
            return;
        }
        let (name, company) = (trimmed(&self.name.text), trimmed(&self.company.text));
        if name.is_empty() || company.is_empty() {
            self.first.problem = Some(NAMES);
            return;
        }
        if let (Ok(session), Some(tx)) = (&self.status, &self.commands)
            && session.user.is_empty()
        {
            let bind = (session.clone(), name.into(), company.into());
            self.pending = tx.send(Command::Bind(bind)).is_ok();
        }
    }
}

pub fn view(s: &State) -> El {
    let mut parts = vec![
        first::field(
            "Your name",
            first::input("Your name", &s.name, "name", "")
                .bind_field(|s: &mut State| Some(&mut s.name)),
        ),
        first::field(
            "Name your company",
            first::input("Company name", &s.company, "company", "e.g. Acme")
                .bind_field(|s: &mut State| Some(&mut s.company)),
        ),
        first::note("Folders, GitHub and teammates can come later, when you need them."),
    ];
    // Nobody is here yet, so no agent is either: the old page's question about ready
    // programs had one answer on a fresh install.
    parts.push(first::said(NO_AGENT));
    if let Some(problem) = s.first.problem {
        parts.push(first::said(problem));
    }
    parts.push(first::acts([accent("start", "Start talking")
        .on_press(|s: &mut State| s.submit())
        .off(s.pending)]));
    #[cfg(target_os = "macos")]
    {
        parts.push(
            row().w_full().child(
                first::other(s, "join", "Join a shared workspace instead")
                    .on_press(|s: &mut State| crate::onboarding::show_join(s, String::new())),
            ),
        );
        // Only a Mac with more than one workspace has somewhere to go back to.
        if s.first.others {
            parts.push(
                row().w_full().child(
                    first::other(s, "workspaces", "Workspaces")
                        .on_press(|s: &mut State, tx: &mut Tx| crate::onboarding::to_list(s, tx)),
                ),
            );
        }
    }
    first::page(parts)
}
