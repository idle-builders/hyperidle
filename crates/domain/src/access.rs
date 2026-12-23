/// Checks thread access for an authenticated actor using current membership.
/// Callers resolve document host access and reject deleted threads on subscription.
pub fn can_read_thread(
    actor: &str,
    host_kind: &str,
    members: &[&str],
    document_readable: Option<bool>,
) -> bool {
    if host_kind == "document" {
        return document_readable == Some(true);
    }
    if matches!(host_kind, "team" | "factory") {
        return true;
    }
    members.contains(&actor)
}

/// Checks document access using the viewer's resolved subject IDs.
pub fn can_read_document(
    subjects: &[&str],
    parent_kind: Option<&str>,
    scope_kind: &str,
    scope_id: Option<&str>,
    slot: &str,
) -> bool {
    if matches!(parent_kind, Some("task" | "thread")) {
        return true;
    }
    scope_kind != "user" || slot != "ordinary" || scope_id.is_some_and(|id| subjects.contains(&id))
}

#[cfg(test)]
mod tests {
    use super::{can_read_document, can_read_thread};

    #[test]
    fn shared_thread_hosts_allow_nonmembers() {
        for host in ["team", "factory"] {
            assert!(can_read_thread("viewer", host, &[], None));
        }
    }

    #[test]
    fn direct_threads_follow_current_membership() {
        for host in ["user", "agent", "unknown"] {
            assert!(can_read_thread("viewer", host, &["viewer", "other"], None));
            assert!(!can_read_thread("viewer", host, &["other"], Some(true)));
        }
    }

    #[test]
    fn document_threads_follow_host_access() {
        assert!(can_read_thread("viewer", "document", &[], Some(true)));
        for document_readable in [None, Some(false)] {
            assert!(!can_read_thread(
                "viewer",
                "document",
                &["viewer"],
                document_readable,
            ));
        }
    }

    #[test]
    fn attached_documents_are_readable_even_in_private_scope() {
        for parent in ["task", "thread"] {
            assert!(can_read_document(
                &[],
                Some(parent),
                "user",
                None,
                "ordinary"
            ));
        }
    }

    #[test]
    fn other_scope_or_slot_is_readable() {
        assert!(can_read_document(&[], None, "team", None, "ordinary"));
        assert!(can_read_document(&[], None, "user", None, "profile"));
    }

    #[test]
    fn private_ordinary_documents_require_a_matching_subject() {
        let subjects = ["viewer", "owned-agent"];
        for subject in subjects {
            assert!(can_read_document(
                &subjects,
                None,
                "user",
                Some(subject),
                "ordinary",
            ));
        }
        assert!(!can_read_document(
            &subjects,
            Some("other"),
            "user",
            Some("stranger"),
            "ordinary",
        ));
        assert!(!can_read_document(
            &subjects, None, "user", None, "ordinary",
        ));
        assert!(!can_read_document(
            &[],
            None,
            "user",
            Some("viewer"),
            "ordinary",
        ));
    }
}
