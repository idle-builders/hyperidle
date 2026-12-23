#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskState {
    Proposed,
    Accepted,
    Hold,
    InProgress,
    Blocked,
    Review,
    Done,
    Killed,
}

impl TaskState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Accepted => "accepted",
            Self::Hold => "hold",
            Self::InProgress => "in_progress",
            Self::Blocked => "blocked",
            Self::Review => "review",
            Self::Done => "done",
            Self::Killed => "killed",
        }
    }

    pub fn can_transition_to(self, to: Self) -> bool {
        use TaskState::*;

        match self {
            Proposed => matches!(to, Accepted | Hold | Review | Done | Killed),
            Accepted => matches!(to, InProgress | Hold | Review | Done | Killed),
            Hold => matches!(to, Accepted | Proposed | Review | Done | Killed),
            InProgress => matches!(to, Review | Blocked | Done | Killed),
            Blocked => matches!(to, InProgress | Review | Done | Killed),
            Review => matches!(to, Done | InProgress | Killed),
            Done => matches!(to, Killed),
            Killed => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TaskState::{self, *};

    const STATES: [(TaskState, &str); 8] = [
        (Proposed, "proposed"),
        (Accepted, "accepted"),
        (Hold, "hold"),
        (InProgress, "in_progress"),
        (Blocked, "blocked"),
        (Review, "review"),
        (Done, "done"),
        (Killed, "killed"),
    ];

    #[test]
    fn canonical_state_names() {
        for (state, name) in STATES {
            assert_eq!(state.as_str(), name);
        }
    }

    #[test]
    fn all_state_pairs_match_the_transition_contract() {
        // Rows and columns use STATES order. A 1 means the edge is allowed.
        let expected = [
            b"01100111", // proposed
            b"00110111", // accepted
            b"11000111", // hold
            b"00001111", // in_progress
            b"00010111", // blocked
            b"00010011", // review
            b"00000001", // done
            b"00000000", // killed
        ];

        for (row, (from, from_name)) in STATES.iter().copied().enumerate() {
            for (column, (to, to_name)) in STATES.iter().copied().enumerate() {
                assert_eq!(
                    from.can_transition_to(to),
                    expected[row][column] == b'1',
                    "{from_name} -> {to_name}",
                );
            }
        }
    }
}
