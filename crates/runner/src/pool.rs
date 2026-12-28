//! How many runs each program takes at once, and which program the next run gets.
use crate::Program;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

struct Adapter {
    program: Program,
    limit: usize,
    load: Arc<AtomicUsize>,
}

/// The programs found when the runner started, Claude Code first.
pub(crate) struct Pool(Vec<Adapter>);

/// One run's place in a program's limit, given back when dropped.
pub(crate) struct Slot {
    pub program: Program,
    load: Arc<AtomicUsize>,
}
impl Drop for Slot {
    fn drop(&mut self) {
        self.load.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) enum Refusal {
    /// Every program that could take the run is busy. It waits.
    Full,
    /// No program here can take the run: the error's name and words.
    Never(&'static str, String),
}

impl Pool {
    /// `setting` is `HYPERIDLE_LOCAL_MAX_CONCURRENT`.
    pub fn new(installed: &[Program], setting: Option<&str>) -> Self {
        let adapter = |program: Program| {
            let default = match program {
                Program::Claude => 4,
                Program::Codex => 2,
            };
            Adapter {
                program,
                limit: setting.map_or(default, limit),
                load: Arc::default(),
            }
        };
        Self(
            [Program::Claude, Program::Codex]
                .into_iter()
                .filter(|program| installed.contains(program))
                .map(adapter)
                .collect(),
        )
    }
    /// The programs on this computer now, with the setting from the environment.
    pub fn discover() -> Self {
        let installed: Vec<_> = [Program::Claude, Program::Codex]
            .into_iter()
            .filter(|program| on_path(program.binary()))
            .collect();
        let setting = std::env::var_os("HYPERIDLE_LOCAL_MAX_CONCURRENT");
        Self::new(
            &installed,
            setting.as_ref().map(|s| s.to_string_lossy()).as_deref(),
        )
    }
    /// Takes a place in the least busy program that can do the run.
    pub fn select(&self, harness: Option<&str>, provider: Option<&str>) -> Result<Slot, Refusal> {
        let typed: Vec<_> = self
            .0
            .iter()
            .filter(|a| harness.is_none_or(|h| a.program.harness() == h))
            .collect();
        // Claude Code takes Anthropic's models only, and Codex can't be told which.
        let able: Vec<_> = typed
            .iter()
            .filter(|a| provider.is_none_or(|p| a.program == Program::Claude && p == "anthropic"))
            .collect();
        let free = able
            .iter()
            .filter(|a| a.load.load(Ordering::SeqCst) < a.limit)
            .min_by_key(|a| a.load.load(Ordering::SeqCst));
        if let Some(adapter) = free {
            adapter.load.fetch_add(1, Ordering::SeqCst);
            return Ok(Slot {
                program: adapter.program,
                load: adapter.load.clone(),
            });
        }
        if able.iter().any(|a| a.limit > 0) {
            return Err(Refusal::Full);
        }
        let reason = if self.0.is_empty() {
            "no harness adapters are registered — no local harness was discovered on this host"
                .into()
        } else if typed.is_empty() {
            let available: Vec<_> = self.0.iter().map(|a| a.program.harness()).collect();
            format!(
                "no harness adapter of type \"{}\" is available (available: {})",
                harness.unwrap_or_default(),
                available.join(", ")
            )
        } else if able.is_empty() {
            let subject = match harness {
                Some(h) => format!("harness adapter of type \"{h}\""),
                None => "harness adapter".into(),
            };
            format!(
                "no {subject} supports the required model providers ({})",
                provider.unwrap_or_default()
            )
        } else {
            "all matching harness adapters are disabled".into()
        };
        Err(match harness {
            Some(h) => Refusal::Never(
                "NoEligibleHarnessError",
                format!(
                    "No registered adapter matches harness type '{h}' — {reason}. Sign in to an agent program on this computer (Agent programs on your page), or pick another under Runs on in the agent's Edit dialog."
                ),
            ),
            None => Refusal::Never(
                "NoAvailableHarnessError",
                format!("Could not select a harness to run this agent — {reason}"),
            ),
        })
    }
}

/// A limit as JavaScript's `parseInt` read it: leading digits count, anything else is no
/// limit, and nothing above zero turns the program off.
fn limit(setting: &str) -> usize {
    let text = setting.trim_start();
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let digits = &text[..text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len()];
    if digits.is_empty() {
        usize::MAX
    } else if negative {
        0
    } else {
        digits.parse().unwrap_or(usize::MAX)
    }
}

fn on_path(binary: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let path = crate::shell_path::search_path()
        .map(Into::into)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    std::env::split_paths(&path).any(|dir| {
        std::fs::metadata(dir.join(binary))
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Program::{Claude, Codex};

    const BOTH: [Program; 2] = [Claude, Codex];

    fn take(pool: &Pool, harness: Option<&str>, provider: Option<&str>) -> Option<Slot> {
        pool.select(harness, provider).ok()
    }

    fn fill(pool: &Pool, harness: &str) -> Vec<Slot> {
        std::iter::from_fn(|| take(pool, Some(harness), None))
            .take(100)
            .collect()
    }

    fn refusal(
        pool: &Pool,
        harness: Option<&str>,
        provider: Option<&str>,
    ) -> (&'static str, String) {
        match pool.select(harness, provider) {
            Err(Refusal::Never(name, words)) => (name, words),
            Err(Refusal::Full) => ("Full", String::new()),
            Ok(_) => ("selected", String::new()),
        }
    }

    #[test]
    fn the_setting_is_read_as_the_old_app_read_it() {
        for (setting, claude, codex) in [
            (None, 4, 2),
            (Some("1"), 1, 1),
            (Some("7"), 7, 7),
            (Some(" +3abc"), 3, 3),
            (Some("4.9"), 4, 4),
            (Some("0x10"), 0, 0),
            (Some("0"), 0, 0),
            (Some("-2"), 0, 0),
            // Not a number: no limit at all.
            (Some(""), 100, 100),
            (Some("many"), 100, 100),
            (Some("99999999999999999999999"), 100, 100),
        ] {
            let pool = Pool::new(&BOTH, setting);
            let got = (fill(&pool, "claude-code").len(), fill(&pool, "codex").len());
            assert_eq!(got, (claude, codex), "{setting:?}");
        }
    }

    #[test]
    fn the_least_busy_program_wins_and_claude_code_a_tie() {
        let pool = Pool::new(&BOTH, None);
        let taken: Vec<_> = (0..6).map(|_| take(&pool, None, None).unwrap()).collect();
        let programs: Vec<_> = taken.iter().map(|slot| slot.program).collect();
        assert_eq!(programs, [Claude, Codex, Claude, Codex, Claude, Claude]);
        assert!(matches!(pool.select(None, None), Err(Refusal::Full)));
    }

    #[test]
    fn a_dropped_slot_is_free_again() {
        let pool = Pool::new(&[Claude], Some("1"));
        let slot = take(&pool, None, None).unwrap();
        assert!(take(&pool, None, None).is_none());
        drop(slot);
        assert!(take(&pool, None, None).is_some());
    }

    #[test]
    fn a_full_program_is_passed_over() {
        let pool = Pool::new(&BOTH, Some("1"));
        let _claude = take(&pool, None, None).unwrap();
        assert_eq!(take(&pool, None, None).unwrap().program, Codex);
    }

    #[test]
    fn a_named_program_and_a_model_provider_narrow_the_choice() {
        let pool = Pool::new(&BOTH, None);
        assert_eq!(take(&pool, Some("codex"), None).unwrap().program, Codex);
        let held: Vec<_> = (0..4)
            .map(|_| take(&pool, None, Some("anthropic")).unwrap())
            .collect();
        assert!(held.iter().all(|slot| slot.program == Claude));
        assert_eq!(refusal(&pool, None, Some("anthropic")).0, "Full");
    }

    #[test]
    fn a_refusal_says_why() {
        let both = Pool::new(&BOTH, None);
        for harness in ["aider", "nonexistent-type", "claude_code"] {
            let (name, words) = refusal(&both, Some(harness), None);
            assert_eq!(name, "NoEligibleHarnessError");
            assert!(words.contains(harness));
        }
        let named = |harness: &str, reason: &str| {
            format!(
                "No registered adapter matches harness type '{harness}' — {reason}. Sign in to an agent program on this computer (Agent programs on your page), or pick another under Runs on in the agent's Edit dialog."
            )
        };
        let auto =
            |reason: &str| format!("Could not select a harness to run this agent — {reason}");
        let none =
            "no harness adapters are registered — no local harness was discovered on this host";
        for (pool, harness, provider, name, words) in [
            (
                Pool::new(&[], None),
                Some("codex"),
                None,
                "NoEligibleHarnessError",
                named("codex", none),
            ),
            (
                Pool::new(&[], None),
                None,
                None,
                "NoAvailableHarnessError",
                auto(none),
            ),
            (
                Pool::new(&[Claude], None),
                Some("codex"),
                None,
                "NoEligibleHarnessError",
                named(
                    "codex",
                    "no harness adapter of type \"codex\" is available (available: claude-code)",
                ),
            ),
            (
                Pool::new(&BOTH, None),
                Some("codex"),
                Some("openai"),
                "NoEligibleHarnessError",
                named(
                    "codex",
                    "no harness adapter of type \"codex\" supports the required model providers (openai)",
                ),
            ),
            (
                both,
                None,
                Some("openai"),
                "NoAvailableHarnessError",
                auto("no harness adapter supports the required model providers (openai)"),
            ),
            (
                Pool::new(&BOTH, Some("0")),
                None,
                None,
                "NoAvailableHarnessError",
                auto("all matching harness adapters are disabled"),
            ),
        ] {
            assert_eq!(refusal(&pool, harness, provider), (name, words));
        }
    }
}
