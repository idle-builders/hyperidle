//! Which runs wait because an account, the network or an agent is in trouble. Kept in
//! memory, as before: a restarted runner starts with no pauses.
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

struct Pause {
    retry_at: Instant,
    /// The request trying the scope again, while it runs.
    probe: Option<String>,
    /// When the trouble began; a new wait for the same scope keeps it.
    since: Instant,
    /// People were told of this pause.
    told: bool,
}

/// A network that is only briefly away is not worth telling anyone about.
const NETWORK_NOTICE_AFTER: Duration = Duration::from_secs(120);

#[derive(Default)]
pub(crate) struct Pauses(HashMap<String, Pause>);

impl Pauses {
    /// Starts a new wait, with no probe out.
    pub fn pause(&mut self, scope: &str, wait: Duration, now: Instant) {
        let old = self.0.get(scope);
        let pause = Pause {
            retry_at: now + wait,
            probe: None,
            since: old.map_or(now, |p| p.since),
            told: old.is_some_and(|p| p.told),
        };
        self.0.insert(scope.to_owned(), pause);
    }
    /// Whether this request may run. A scope whose wait is over lets one request through
    /// to try it. Nothing is marked unless every scope lets the request through.
    pub fn check_and_open_probe(&mut self, scopes: &[&str], request: &str, now: Instant) -> bool {
        let blocks = |pause: &Pause| {
            now < pause.retry_at || pause.probe.as_deref().is_some_and(|probe| probe != request)
        };
        if scopes.iter().any(|s| self.0.get(*s).is_some_and(blocks)) {
            return false;
        }
        for scope in scopes {
            if let Some(pause) = self.0.get_mut(*scope) {
                pause.probe = Some(request.to_owned());
            }
        }
        true
    }
    pub fn release_probe(&mut self, request: &str) {
        for pause in self.0.values_mut() {
            if pause.probe.as_deref() == Some(request) {
                pause.probe = None;
            }
        }
    }
    /// The probe ran well: lift what it proved, and let another request try the rest.
    pub fn probe_succeeded(&mut self, request: &str, harness: &str) {
        let account = format!("account:{harness}");
        let provider = format!("network:provider:{harness}");
        self.0.retain(|scope, pause| {
            pause.probe.as_deref() != Some(request)
                || !(scope == "network:runner" || *scope == account || *scope == provider)
        });
        self.release_probe(request);
    }
    pub fn delete(&mut self, scope: &str) {
        self.0.remove(scope);
    }
    /// True once for each pause: the caller is the one to tell people.
    pub fn tell(&mut self, scope: &str) -> bool {
        self.0
            .get_mut(scope)
            .is_some_and(|p| !std::mem::replace(&mut p.told, true))
    }
    /// The network scopes that have been paused long enough to tell of, each once.
    pub fn network_due(&mut self, now: Instant) -> Vec<String> {
        self.0
            .iter_mut()
            .filter(|(scope, p)| {
                scope.starts_with("network:")
                    && !p.told
                    && now.saturating_duration_since(p.since) >= NETWORK_NOTICE_AFTER
            })
            .map(|(scope, p)| {
                p.told = true;
                scope.clone()
            })
            .collect()
    }
    /// How long until one of them is due.
    pub fn next_network_notice(&self, now: Instant) -> Option<Duration> {
        self.0
            .iter()
            .filter(|(scope, p)| scope.starts_with("network:") && !p.told)
            .map(|(_, p)| (p.since + NETWORK_NOTICE_AFTER).saturating_duration_since(now))
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe<'a>(pauses: &'a Pauses, scope: &str) -> Option<Option<&'a str>> {
        pauses.0.get(scope).map(|p| p.probe.as_deref())
    }

    /// A pause whose wait is already over.
    fn lapsed(scopes: &[&str]) -> (Pauses, Instant) {
        let mut pauses = Pauses::default();
        let start = Instant::now();
        for scope in scopes {
            pauses.pause(scope, Duration::ZERO, start);
        }
        (pauses, start + Duration::from_millis(1))
    }

    #[test]
    fn a_pause_is_told_of_once_until_it_is_lifted() {
        let (mut pauses, now) = lapsed(&["account:ht"]);
        assert!(pauses.tell("account:ht"));
        assert!(!pauses.tell("account:ht"));
        pauses.pause("account:ht", Duration::from_secs(30), now);
        assert!(!pauses.tell("account:ht"), "a new wait is the same pause");
        pauses.delete("account:ht");
        pauses.pause("account:ht", Duration::from_secs(30), now);
        assert!(pauses.tell("account:ht"));
        assert!(!pauses.tell("account:none"));
    }

    #[test]
    fn a_network_pause_is_due_after_two_minutes_from_its_start() {
        let start = Instant::now();
        let after = |secs| start + Duration::from_secs(secs);
        let mut pauses = Pauses::default();
        pauses.pause("account:ht", Duration::from_secs(30), start);
        assert_eq!(pauses.next_network_notice(start), None);
        pauses.pause("network:runner", Duration::from_secs(30), start);
        pauses.pause("network:runner", Duration::from_secs(60), after(90));
        assert_eq!(
            pauses.next_network_notice(after(90)),
            Some(Duration::from_secs(30))
        );
        assert!(pauses.network_due(after(119)).is_empty());
        assert_eq!(pauses.network_due(after(120)), ["network:runner"]);
        assert!(pauses.network_due(after(600)).is_empty());
        assert_eq!(pauses.next_network_notice(after(600)), None);
    }

    #[test]
    fn a_scope_still_waiting_blocks_and_opens_no_probe() {
        let (mut pauses, now) = lapsed(&["account:ht"]);
        pauses.pause("agent:id", Duration::from_secs(60), now);
        assert!(!pauses.check_and_open_probe(
            &["account:ht", "network:runner", "agent:id"],
            "req-1",
            now
        ));
        assert_eq!(probe(&pauses, "account:ht"), Some(None));
    }

    #[test]
    fn only_one_probe_goes_out_and_it_may_ask_again() {
        let (mut pauses, now) = lapsed(&["account:ht", "network:runner"]);
        let scopes = ["account:ht", "network:runner", "agent:id"];
        assert!(pauses.check_and_open_probe(&scopes, "req-1", now));
        assert_eq!(probe(&pauses, "account:ht"), Some(Some("req-1")));
        assert_eq!(probe(&pauses, "network:runner"), Some(Some("req-1")));
        assert!(!pauses.check_and_open_probe(&scopes, "req-2", now));
        assert!(pauses.check_and_open_probe(&scopes, "req-1", now));
    }

    #[test]
    fn nothing_paused_lets_a_run_through() {
        let mut pauses = Pauses::default();
        assert!(pauses.check_and_open_probe(&["account:ht", "agent:id"], "r", Instant::now()));
    }

    #[test]
    fn a_released_probe_lets_the_next_request_try() {
        let (mut pauses, now) = lapsed(&["account:ht", "network:runner"]);
        assert!(pauses.check_and_open_probe(&["account:ht", "network:runner"], "req-1", now));
        pauses.release_probe("other");
        assert_eq!(probe(&pauses, "account:ht"), Some(Some("req-1")));
        pauses.release_probe("req-1");
        assert_eq!(probe(&pauses, "account:ht"), Some(None));
        assert_eq!(probe(&pauses, "network:runner"), Some(None));
        assert!(pauses.check_and_open_probe(&["account:ht"], "req-2", now));
    }

    #[test]
    fn success_lifts_the_scopes_of_its_program() {
        for (scope, lifted) in [
            ("account:ht", true),
            ("account:other", false),
            ("network:runner", true),
            ("network:provider:ht", true),
            ("network:provider:other", false),
        ] {
            let (mut pauses, now) = lapsed(&[scope]);
            assert!(pauses.check_and_open_probe(&[scope], "req-1", now));
            pauses.probe_succeeded("req-1", "ht");
            assert_eq!(probe(&pauses, scope), (!lifted).then_some(None), "{scope}");
        }
    }

    #[test]
    fn success_of_another_request_changes_nothing() {
        let (mut pauses, now) = lapsed(&["account:ht"]);
        assert!(pauses.check_and_open_probe(&["account:ht"], "req-other", now));
        pauses.probe_succeeded("req-1", "ht");
        assert_eq!(probe(&pauses, "account:ht"), Some(Some("req-other")));
    }

    #[test]
    fn pausing_again_starts_a_new_wait_without_a_probe() {
        let (mut pauses, now) = lapsed(&["account:ht"]);
        assert!(pauses.check_and_open_probe(&["account:ht"], "req-1", now));
        pauses.pause("account:ht", Duration::from_secs(30), now);
        assert_eq!(probe(&pauses, "account:ht"), Some(None));
        let after = |secs| now + Duration::from_secs(secs);
        assert!(!pauses.check_and_open_probe(&["account:ht"], "req-2", after(29)));
        assert!(pauses.check_and_open_probe(&["account:ht"], "req-2", after(30)));
        pauses.delete("account:ht");
        assert_eq!(probe(&pauses, "account:ht"), None);
    }
}
