use super::{Choice, Result, launcher, open, save_last, save_shared, stop_with, switch};
use crate::design::controls::FieldBinding;
use crate::{
    State,
    design::{
        controls::{Css, accent, button},
        first,
    },
    start::trimmed,
};
use hyperidle_connect::{Account, Error, Login};
use rune::{El, TextEdit, Tx};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    thread,
};
use tokio::sync::oneshot;

const JOIN: &str = "Couldn’t sign in. Check the address and try again.";

/// Start.tsx `Join`, with what the desktop app did for it.
#[derive(Default)]
pub struct Join {
    pub shown: bool,
    pub(crate) address: TextEdit,
    /// Asked for once a new server wants it.
    company: Option<TextEdit>,
    pub(crate) problem: Option<String>,
    pub(crate) signing: Option<Signing>,
    /// The sign-in kept for the next press, so the browser opens once.
    pub(crate) kept: Option<(String, Login)>,
}

pub(crate) struct Signing {
    cancel: Option<oneshot::Sender<()>>,
    answer: mpsc::Receiver<Answer>,
}

pub(crate) struct Answer {
    /// The new workspace, or what the server said. No words: cancelled.
    pub(crate) result: std::result::Result<PathBuf, Option<String>>,
    pub(crate) needs_company: bool,
    pub(crate) kept: Option<(String, Login)>,
}

/// A fresh page: what was typed is gone, a sign-in still waiting is not.
pub fn show_join(s: &mut State, address: String) {
    let old = std::mem::take(&mut s.join);
    s.join = Join {
        shown: true,
        address: TextEdit::new(address),
        signing: old.signing,
        kept: old.kept,
        ..Default::default()
    };
    s.notice = None;
}

/// main.ts `backend:join`: the address as it completes it.
pub(crate) fn server_url(typed: &str) -> std::result::Result<String, Error> {
    let trimmed = trimmed(typed);
    let trimmed = trimmed.strip_suffix('/').unwrap_or(trimmed);
    let url = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_owned()
    } else {
        format!("https://{trimmed}")
    };
    hyperidle_connect::address(&url)?;
    Ok(url)
}

fn sign_in(s: &mut State) {
    let root = root_of(s);
    let wake = s.wake.clone();
    let join = &mut s.join;
    if join.signing.is_some() {
        return;
    }
    if trimmed(&join.address.text).is_empty() {
        join.problem = Some("Give the server's address.".into());
        return;
    }
    let company = join.company.as_ref().map(|c| trimmed(&c.text).to_owned());
    if company.as_deref() == Some("") {
        join.problem = Some("Name your company, please.".into());
        return;
    }
    let server = match server_url(&join.address.text) {
        Ok(server) => server,
        Err(e) => {
            join.problem = Some(e.to_string());
            return;
        }
    };
    join.problem = None;
    let kept = join
        .kept
        .take()
        .filter(|(at, _)| *at == server)
        .map(|k| k.1);
    let (cancel, cancelled) = oneshot::channel();
    let (tell, answer) = mpsc::channel();
    join.signing = Some(Signing {
        cancel: Some(cancel),
        answer,
    });
    thread::spawn(move || {
        let answer = run_sign_in(&root, server, kept, company.as_deref(), cancelled);
        let _ = tell.send(answer);
        if let Some(wake) = wake {
            wake();
        }
    });
}

fn run_sign_in(
    root: &Path,
    server: String,
    kept: Option<Login>,
    company: Option<&str>,
    cancelled: oneshot::Receiver<()>,
) -> Answer {
    let nothing = |words: Option<&str>| Answer {
        result: Err(words.map(str::to_owned)),
        needs_company: false,
        kept: None,
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return nothing(Some(JOIN));
    };
    let done = runtime.block_on(async {
        let login = match kept {
            Some(login) => Ok(login),
            None => {
                let start = Login::start(&server, |url| {
                    Command::new("/usr/bin/open")
                        .arg(url.as_str())
                        .status()
                        .is_ok_and(|s| s.success())
                        .then_some(())
                        .ok_or(Error::Unavailable)
                });
                tokio::select! {
                    _ = cancelled => return None,
                    login = start => login,
                }
            }
        };
        // Cancel ends the browser wait. Once the server can issue a key, finish the join.
        Some(match login {
            Ok(login) => {
                let result = login.join(company).await;
                (Some(login), result)
            }
            Err(e) => (None, Err(e)),
        })
    });
    // The keychain call makes a runtime of its own, so it waits for this one to end.
    drop(runtime);
    let Some((login, result)) = done else {
        return nothing(None);
    };
    let needs_company = matches!(result, Err(Error::Company(_)));
    let login = login.filter(|_| !matches!(result, Err(Error::Expired(_))));
    let result = match result {
        Ok(account) => keep(root, account).map_err(|words| Some(words.to_owned())),
        Err(Error::Unanswered(_)) => Err(Some(Error::Unanswered(server.clone()).to_string())),
        Err(e) => Err(Some(e.to_string())),
    };
    Answer {
        result,
        needs_company,
        kept: login.map(|login| (server, login)),
    }
}

/// The key is kept and the workspace is the one the app comes back to.
fn keep(root: &Path, account: Account) -> Result<PathBuf> {
    let path = save_shared(root, account)?;
    if let Some(id) = crate::local::marker(&path) {
        let _ = save_last(root, &id);
    }
    Ok(path)
}

fn root_of(s: &State) -> PathBuf {
    match &s.navigation.finder {
        Some((root, _)) => root.clone(),
        None if s.navigation.welcome.is_some() => s.profile.clone(),
        None => s.profile.parent().unwrap_or(&s.profile).to_owned(),
    }
}

/// True when the page changed.
pub fn poll_join(s: &mut State, tx: &mut Tx) -> bool {
    let Some(signing) = &s.join.signing else {
        return false;
    };
    let answer = match signing.answer.try_recv() {
        Ok(answer) => answer,
        Err(mpsc::TryRecvError::Empty) => return false,
        Err(mpsc::TryRecvError::Disconnected) => Answer {
            result: Err(Some("That did not work.".into())),
            needs_company: false,
            kept: None,
        },
    };
    s.join.signing = None;
    s.join.kept = answer.kept;
    match answer.result {
        Ok(path) => {
            s.join = Default::default();
            if s.navigation.welcome.is_none() {
                let root = root_of(s);
                let left = s.profile.clone();
                let stop = !s.pending && crate::workspaces::unstarted(&left);
                switch(s, tx, root.clone());
                if stop {
                    thread::spawn(move || {
                        let _ = stop_with(&root, &left, |p| {
                            crate::workspaces::unstarted(p) && launcher("stop", p)
                        });
                    });
                }
            }
            open(s, Choice::Existing(path));
        }
        Err(Some(words)) => {
            if answer.needs_company && s.join.company.is_none() {
                s.join.company = Some(Default::default());
            }
            s.join.problem = Some(words);
        }
        Err(None) => {}
    }
    true
}

pub fn join_view(s: &State) -> El {
    let join = &s.join;
    let mut parts = vec![
        first::lead("Join a company that already runs on a server."),
        first::field(
            "Server address",
            first::input(
                "Server address",
                &join.address,
                "address",
                "e.g. team.example.com",
            )
            .bind_field(|s: &mut State| Some(&mut s.join.address)),
        ),
        first::note("Your browser opens to sign in. Whoever runs the server lets you in there."),
    ];
    if let Some(company) = &join.company {
        parts.push(first::field(
            "Name your company",
            first::input("Name your company", company, "join-company", "e.g. Acme")
                .bind_field(|s: &mut State| Some(s.join.company.get_or_insert_default())),
        ));
    }
    if let Some(problem) = &join.problem {
        parts.push(first::said(problem));
    }
    let label = if join.signing.is_some() {
        "Signing in…"
    } else {
        "Sign in and join"
    };
    let mut acts = vec![
        accent("sign-in", label)
            .on_press(sign_in)
            .off(join.signing.is_some()),
    ];
    if join.signing.is_some() {
        acts.push(button("cancel", "Cancel").on_press(|s: &mut State| {
            if let Some(cancel) = s
                .join
                .signing
                .as_mut()
                .and_then(|signing| signing.cancel.take())
            {
                let _ = cancel.send(());
            }
        }));
    }
    // The buttons keep their width; the link takes what is left and wraps in it.
    acts.push(
        rune::row().grow(1.).shrink().child(
            first::other(s, "new-team", "Start a new team on this computer instead")
                .on_press(|s: &mut State| s.join.shown = false),
        ),
    );
    parts.push(first::acts(acts));
    first::page(parts)
}

#[cfg(test)]
impl Join {
    /// A sign-in under way whose answer the test sends.
    pub(crate) fn pending(&mut self) -> mpsc::Sender<Answer> {
        let (cancel, _) = oneshot::channel();
        let (tell, answer) = mpsc::channel();
        self.signing = Some(Signing {
            cancel: Some(cancel),
            answer,
        });
        tell
    }
}
