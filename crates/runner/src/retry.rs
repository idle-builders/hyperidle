//! Pure failure classification and retry policy for agent runs.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Crashed,
    NotReturned,
}

#[derive(Clone, Copy, Debug)]
pub struct FailureInput<'a> {
    pub outcome: Outcome,
    pub error_name: Option<&'a str>,
    pub error_message: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    Account,
    RateLimit,
    Network(NetworkSubkind),
    Agent,
    Run,
    NotReturned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkSubkind {
    Runner,
    Provider,
}

#[derive(Clone, Copy, Debug)]
pub struct RetryInput<'a> {
    pub failure: FailureInput<'a>,
    pub agent_id: &'a str,
    pub harness_type: Option<&'a str>,
    pub attempt_count: i64,
    pub previous_error: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseScope<'a> {
    Account(Option<&'a str>),
    NetworkRunner,
    NetworkProvider(&'a str),
    Agent(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    Account,
    Agent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetryDecision<'a> {
    Pause {
        scope: PauseScope<'a>,
        backoff_ms: u64,
        notice: Option<Notice>,
    },
    Requeue {
        backoff_ms: u64,
        previous_error: Option<&'a str>,
    },
    GiveUp {
        failure_reason: Option<&'static str>,
    },
}

pub fn classify(input: FailureInput<'_>) -> FailureKind {
    if input.outcome == Outcome::NotReturned {
        return FailureKind::NotReturned;
    }

    let message = input.error_message.unwrap_or_default().to_lowercase();
    if matches!(
        input.error_name,
        Some("NoAvailableHarnessError" | "NoEligibleHarnessError" | "TargetAgentNotRunnableError")
    ) || message.contains("is not supported when using codex")
    {
        return FailureKind::Agent;
    }

    // A later auth error can identify the cause of an earlier connection failure.
    if contains_any(
        &message,
        &[
            "not logged in",
            "not signed in",
            "invalid api key",
            "unauthorized",
            "insufficient_quota",
            "out of credit",
        ],
    ) {
        return FailureKind::Account;
    }

    if contains_any(
        &message,
        &[
            "rate_limit_error",
            "rate limit",
            "overloaded_error",
            "retry-after",
            "too many requests",
        ],
    ) {
        return FailureKind::RateLimit;
    }

    if message.contains("failed to connect") {
        return FailureKind::Network(NetworkSubkind::Provider);
    }

    if contains_any(
        &message,
        &[
            "econnrefused",
            "econnreset",
            "etimedout",
            "ehostunreach",
            "enotfound",
            "fetch failed",
            "connection refused",
            "network error",
            "socket hang up",
        ],
    ) {
        return FailureKind::Network(NetworkSubkind::Runner);
    }

    FailureKind::Run
}

pub fn is_run_no_retry(error_message: Option<&str>) -> bool {
    contains_any(
        &error_message.unwrap_or_default().to_lowercase(),
        &[
            "context_length_exceeded",
            "prompt is too long",
            "input too large",
        ],
    )
}

pub fn decide(input: RetryInput<'_>) -> RetryDecision<'_> {
    let kind = classify(input.failure);
    let attempt = input.attempt_count;
    let error_message = input.failure.error_message;

    match kind {
        FailureKind::Account | FailureKind::RateLimit => RetryDecision::Pause {
            scope: PauseScope::Account(input.harness_type),
            backoff_ms: backoff([30_000, 120_000, 300_000], attempt),
            notice: (kind == FailureKind::Account).then_some(Notice::Account),
        },
        FailureKind::Network(subkind) => RetryDecision::Pause {
            scope: match (subkind, input.harness_type) {
                (NetworkSubkind::Provider, Some(harness)) if !harness.is_empty() => {
                    PauseScope::NetworkProvider(harness)
                }
                _ => PauseScope::NetworkRunner,
            },
            backoff_ms: backoff([30_000, 60_000, 120_000, 300_000], attempt),
            notice: None,
        },
        FailureKind::Agent => RetryDecision::Pause {
            scope: PauseScope::Agent(input.agent_id),
            backoff_ms: 3_600_000,
            notice: Some(Notice::Agent),
        },
        FailureKind::NotReturned if attempt >= 1 => RetryDecision::GiveUp {
            failure_reason: Some("It ran but did not finish. I stopped retrying."),
        },
        FailureKind::NotReturned => RetryDecision::Requeue {
            backoff_ms: 30_000,
            previous_error: None,
        },
        FailureKind::Run => {
            let same_error =
                input.previous_error.is_some() && input.previous_error == error_message;
            if same_error || is_run_no_retry(error_message) || attempt >= 2 {
                RetryDecision::GiveUp {
                    failure_reason: None,
                }
            } else {
                RetryDecision::Requeue {
                    backoff_ms: backoff([30_000, 120_000, 600_000], attempt),
                    previous_error: error_message,
                }
            }
        }
    }
}

fn contains_any(message: &str, patterns: &[&str]) -> bool {
    patterns.iter().any(|pattern| message.contains(pattern))
}

fn backoff<const N: usize>(ladder: [u64; N], attempt: i64) -> u64 {
    let last = N - 1;
    let index = usize::try_from(attempt).unwrap_or(last).min(last);
    ladder[index]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crashed<'a>(
        error_name: Option<&'a str>,
        error_message: Option<&'a str>,
    ) -> FailureInput<'a> {
        FailureInput {
            outcome: Outcome::Crashed,
            error_name,
            error_message,
        }
    }

    fn retry_input<'a>(
        failure: FailureInput<'a>,
        harness_type: Option<&'a str>,
        attempt_count: i64,
        previous_error: Option<&'a str>,
    ) -> RetryInput<'a> {
        RetryInput {
            failure,
            agent_id: "worker",
            harness_type,
            attempt_count,
            previous_error,
        }
    }

    #[test]
    fn classify_not_returned_overrides_error_name_and_message() {
        assert_eq!(
            classify(FailureInput {
                outcome: Outcome::NotReturned,
                error_name: None,
                error_message: None,
            }),
            FailureKind::NotReturned
        );
        assert_eq!(
            classify(FailureInput {
                outcome: Outcome::NotReturned,
                error_name: Some("NoAvailableHarnessError"),
                error_message: Some("Not logged in · Please run /login"),
            }),
            FailureKind::NotReturned
        );
    }

    #[test]
    fn classify_agent_errors_and_case_sensitivity() {
        for name in [
            "NoAvailableHarnessError",
            "NoEligibleHarnessError",
            "TargetAgentNotRunnableError",
        ] {
            assert_eq!(
                classify(crashed(Some(name), None)),
                FailureKind::Agent,
                "{name}"
            );
        }

        // error_name matching is exact and case-sensitive, matching TS === checks.
        assert_eq!(
            classify(crashed(Some("noavailableharnesserror"), None)),
            FailureKind::Run
        );
        assert_eq!(
            classify(crashed(Some("NoAvailableHarnessError: extra"), None)),
            FailureKind::Run
        );

        // Real codex capture (case-insensitive substring match).
        assert_eq!(
            classify(crashed(
                None,
                Some(
                    "The 'gpt-nonexistent-model-x' model is not supported when using Codex with a ChatGPT account."
                )
            )),
            FailureKind::Agent
        );
    }

    #[test]
    fn classify_all_account_patterns() {
        for message in [
            "Not logged in · Please run /login",
            "User is NOT SIGNED IN to provider",
            "Invalid API key · Fix external API key",
            "unexpected status 401 Unauthorized: Missing bearer or basic authentication in header",
            "API error: INSUFFICIENT_QUOTA",
            "Account is out of credits",
        ] {
            assert_eq!(
                classify(crashed(None, Some(message))),
                FailureKind::Account,
                "{message}"
            );
        }
    }

    #[test]
    fn classify_all_rate_limit_patterns() {
        for message in [
            "rate_limit_error: too many requests",
            "RATE_LIMIT_ERROR: slow down",
            "Hit Rate Limit on upstream",
            "overloaded_error: API overloaded",
            "Header Retry-After: 30",
            "HTTP 429: TOO MANY REQUESTS",
        ] {
            assert_eq!(
                classify(crashed(None, Some(message))),
                FailureKind::RateLimit,
                "{message}"
            );
        }
    }

    #[test]
    fn classify_network_provider_and_runner_patterns() {
        assert_eq!(
            classify(crashed(
                None,
                Some("FAILED TO CONNECT to Responses WebSocket stage=Unknown")
            )),
            FailureKind::Network(NetworkSubkind::Provider)
        );

        for message in [
            "connect ECONNREFUSED 127.0.0.1:3001",
            "fetch failed: ECONNREFUSED",
            "socket error: ECONNRESET",
            "request ETIMEDOUT",
            "connect EHOSTUNREACH",
            "getaddrinfo ENOTFOUND api.example.com",
            "TypeError: Fetch Failed",
            "Connection Refused by peer",
            "Network Error while reading stream",
            "Error: Socket Hang Up",
        ] {
            assert_eq!(
                classify(crashed(None, Some(message))),
                FailureKind::Network(NetworkSubkind::Runner),
                "{message}"
            );
        }
    }

    #[test]
    fn classify_run_fallbacks_including_context_too_large() {
        assert_eq!(classify(crashed(None, None)), FailureKind::Run);
        assert_eq!(classify(crashed(Some("ENOENT"), None)), FailureKind::Run);
        assert_eq!(
            classify(crashed(None, Some("server error 500"))),
            FailureKind::Run
        );
        assert_eq!(
            classify(crashed(
                None,
                Some("prompt is too long: context_length_exceeded")
            )),
            FailureKind::Run
        );
    }

    #[test]
    fn classify_precedence_matches_ts_order() {
        // Agent beats Account, RateLimit, Network.
        assert_eq!(
            classify(crashed(
                Some("NoAvailableHarnessError"),
                Some("401 Unauthorized\nrate_limit_error\nfailed to connect\nECONNREFUSED")
            )),
            FailureKind::Agent
        );
        assert_eq!(
            classify(crashed(
                None,
                Some("model is not supported when using Codex\n401 Unauthorized")
            )),
            FailureKind::Agent
        );

        // Account beats RateLimit and Network (including codex ws-fail \n 401 capture).
        assert_eq!(
            classify(crashed(
                None,
                Some(
                    "failed to connect to Responses WebSocket stage=Unknown\nunexpected status 401 Unauthorized\nrate limit"
                )
            )),
            FailureKind::Account
        );

        // RateLimit beats Network(Provider) and Network(Runner).
        assert_eq!(
            classify(crashed(
                None,
                Some("failed to connect: HTTP 429 too many requests (ECONNRESET)")
            )),
            FailureKind::RateLimit
        );

        // Network(Provider) beats Network(Runner).
        assert_eq!(
            classify(crashed(None, Some("failed to connect: ECONNREFUSED"))),
            FailureKind::Network(NetworkSubkind::Provider)
        );
    }

    #[test]
    fn is_run_no_retry_matches_context_too_large_patterns() {
        assert!(is_run_no_retry(Some(
            "prompt is too long: context_length_exceeded"
        )));
        assert!(is_run_no_retry(Some(
            "PROMPT IS TOO LONG (142000 > 100000)"
        )));
        assert!(is_run_no_retry(Some("Input Too Large for this model")));
        assert!(is_run_no_retry(Some("CONTEXT_LENGTH_EXCEEDED")));
        assert!(!is_run_no_retry(Some("some unknown error")));
        assert!(!is_run_no_retry(Some("")));
        assert!(!is_run_no_retry(None));
    }

    #[test]
    fn account_precedes_provider_and_context_errors() {
        let failure = FailureInput {
            outcome: Outcome::Crashed,
            error_name: None,
            error_message: Some("Failed to connect\n401 Unauthorized\ninput too large"),
        };
        assert_eq!(classify(failure), FailureKind::Account);
        assert_eq!(
            decide(RetryInput {
                failure,
                agent_id: "agent-1",
                harness_type: Some("codex"),
                attempt_count: 8,
                previous_error: failure.error_message,
            }),
            RetryDecision::Pause {
                scope: PauseScope::Account(Some("codex")),
                backoff_ms: 300_000,
                notice: Some(Notice::Account),
            }
        );
    }

    #[test]
    fn decide_pause_scopes_notices_and_backoff_ladders() {
        let cases = [
            (
                "not logged in",
                Some("claude"),
                2,
                PauseScope::Account(Some("claude")),
                300_000,
                Some(Notice::Account),
            ),
            (
                "rate limit",
                None,
                99,
                PauseScope::Account(None),
                300_000,
                None,
            ),
            (
                "not logged in",
                Some("claude"),
                0,
                PauseScope::Account(Some("claude")),
                30_000,
                Some(Notice::Account),
            ),
            (
                "not logged in",
                None,
                1,
                PauseScope::Account(None),
                120_000,
                Some(Notice::Account),
            ),
            (
                "not logged in",
                Some(""),
                2,
                PauseScope::Account(Some("")),
                300_000,
                Some(Notice::Account),
            ),
            (
                "not logged in",
                Some("claude"),
                -1,
                PauseScope::Account(Some("claude")),
                300_000,
                Some(Notice::Account),
            ),
            (
                "rate limit",
                None,
                0,
                PauseScope::Account(None),
                30_000,
                None,
            ),
            (
                "rate limit",
                Some("codex"),
                99,
                PauseScope::Account(Some("codex")),
                300_000,
                None,
            ),
            (
                "failed to connect",
                Some("codex"),
                0,
                PauseScope::NetworkProvider("codex"),
                30_000,
                None,
            ),
            (
                "failed to connect",
                None,
                1,
                PauseScope::NetworkRunner,
                60_000,
                None,
            ),
            (
                "failed to connect",
                Some(""),
                1,
                PauseScope::NetworkRunner,
                60_000,
                None,
            ),
            (
                "ECONNREFUSED",
                Some("codex"),
                2,
                PauseScope::NetworkRunner,
                120_000,
                None,
            ),
            (
                "ECONNREFUSED",
                Some("codex"),
                3,
                PauseScope::NetworkRunner,
                300_000,
                None,
            ),
            (
                "ECONNREFUSED",
                Some("codex"),
                99,
                PauseScope::NetworkRunner,
                300_000,
                None,
            ),
            (
                "ECONNREFUSED",
                Some("codex"),
                i64::MIN,
                PauseScope::NetworkRunner,
                300_000,
                None,
            ),
            (
                "ECONNREFUSED",
                Some("codex"),
                i64::MAX,
                PauseScope::NetworkRunner,
                300_000,
                None,
            ),
            (
                "model is not supported when using codex",
                Some("codex"),
                99,
                PauseScope::Agent("worker"),
                3_600_000,
                Some(Notice::Agent),
            ),
        ];

        for (error_message, harness_type, attempt_count, scope, backoff_ms, notice) in cases {
            assert_eq!(
                decide(retry_input(
                    crashed(None, Some(error_message)),
                    harness_type,
                    attempt_count,
                    None
                )),
                RetryDecision::Pause {
                    scope,
                    backoff_ms,
                    notice,
                },
                "msg={error_message} harness={harness_type:?} attempt={attempt_count}"
            );
        }
    }

    #[test]
    fn decide_run_requeue_and_give_up_edge_cases() {
        // Attempt 0 with no message does not treat None == None as same error twice.
        assert_eq!(
            decide(retry_input(crashed(None, None), None, 0, None)),
            RetryDecision::Requeue {
                backoff_ms: 30_000,
                previous_error: None,
            }
        );

        // Attempt 1 with a different error requeues with second ladder step.
        assert_eq!(
            decide(retry_input(
                crashed(None, Some("new crash")),
                None,
                1,
                Some("old crash")
            )),
            RetryDecision::Requeue {
                backoff_ms: 120_000,
                previous_error: Some("new crash"),
            }
        );

        // Same error comparison is case-sensitive (matches TS ===).
        assert_eq!(
            decide(retry_input(
                crashed(None, Some("Crash")),
                None,
                1,
                Some("crash")
            )),
            RetryDecision::Requeue {
                backoff_ms: 120_000,
                previous_error: Some("Crash"),
            }
        );

        // Same error twice gives up (even at attempt 0, and even for empty strings).
        for (attempt, msg) in [(1, "same crash"), (0, "same crash"), (0, "")] {
            assert_eq!(
                decide(retry_input(
                    crashed(None, Some(msg)),
                    None,
                    attempt,
                    Some(msg)
                )),
                RetryDecision::GiveUp {
                    failure_reason: None,
                },
                "attempt={attempt} msg={msg:?}"
            );
        }

        // Attempt >= 2 gives up.
        assert_eq!(
            decide(retry_input(crashed(None, Some("new crash")), None, 2, None)),
            RetryDecision::GiveUp {
                failure_reason: None,
            }
        );

        // Context-too-large gives up immediately at attempt 0.
        for msg in [
            "prompt is too long",
            "CONTEXT_LENGTH_EXCEEDED",
            "Input Too Large",
        ] {
            assert_eq!(
                decide(retry_input(crashed(None, Some(msg)), None, 0, None)),
                RetryDecision::GiveUp {
                    failure_reason: None,
                },
                "{msg}"
            );
        }

        // Negative attempt matches TS backoff(RUN_BACKOFF_MS, -1) -> ladder.at(-1) == 600_000.
        assert_eq!(
            decide(retry_input(crashed(None, Some("crash")), None, -1, None)),
            RetryDecision::Requeue {
                backoff_ms: 600_000,
                previous_error: Some("crash"),
            }
        );
    }

    #[test]
    fn decide_not_returned_requeue_once_then_give_up() {
        let failure = FailureInput {
            outcome: Outcome::NotReturned,
            error_name: Some("NoAvailableHarnessError"),
            error_message: Some("not logged in"),
        };

        for attempt in [-1, 0] {
            assert_eq!(
                decide(retry_input(
                    failure,
                    Some("claude"),
                    attempt,
                    Some("not logged in")
                )),
                RetryDecision::Requeue {
                    backoff_ms: 30_000,
                    previous_error: None,
                },
                "attempt={attempt}"
            );
        }

        for attempt in [1, 2] {
            assert_eq!(
                decide(retry_input(failure, Some("claude"), attempt, None)),
                RetryDecision::GiveUp {
                    failure_reason: Some("It ran but did not finish. I stopped retrying."),
                },
                "attempt={attempt}"
            );
        }
    }
}
