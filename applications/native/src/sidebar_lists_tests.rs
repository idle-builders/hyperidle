use super::*;
use crate::design::marks;
use TaskState::{Blocked, Done, InProgress, Proposed, Review};

const NINE: &str = "2026-10-21T09:00:00.000Z";

fn utc(_: i64) -> i64 {
    0
}

/// 2026-10-21T12:00:00Z
fn clock() -> Clock<'static> {
    Clock {
        now_ms: 1_792_584_000_000,
        utc_offset_secs: &utc,
    }
}

fn names(pairs: &[(&str, &str)]) -> Names {
    pairs
        .iter()
        .map(|&(id, name)| (id.into(), name.into()))
        .collect()
}

fn ids<'a>(items: &[&'a Item]) -> Vec<&'a str> {
    items.iter().map(|i| i.id.as_str()).collect()
}

#[test]
fn the_system_sender_reads_as_hyperidle_even_though_no_user_list_returns_it() {
    assert_eq!(names_of([])[SYSTEM_ACTOR_ID], "HyperIdle");
}

#[test]
fn a_person_goes_by_their_first_name_a_run_by_its_whole_name() {
    let names = names_of([
        ("tess", "Tess Lane", false),
        ("run", "Claude for Tess", true),
    ]);
    assert_eq!(names["tess"], "Tess");
    assert_eq!(names["run"], "Claude for Tess");
}

#[test]
fn initials_are_the_first_and_last_letters_or_the_first_two() {
    for (name, letters) in [
        ("Maya Chen", "MC"),
        ("Builder", "BU"),
        ("Finn van Olsen", "FV"),
    ] {
        assert_eq!(marks::initials(name), letters);
    }
}

fn root_task() -> TaskRow<'static> {
    TaskRow {
        id: "t",
        parent_id: None,
        team_id: "team",
        owner_id: Some("builder"),
        title: "Trials",
        state: InProgress,
        need: None,
        paused: None,
        updated_at: NINE,
        archived: false,
        position: 0,
    }
}

fn one_task(task: TaskRow) -> Item {
    work_items(&[task], &Names::new(), &[], clock()).remove(0)
}

#[test]
fn a_paused_task_reads_its_pause_in_the_work_list() {
    for (paused, words, mark) in [
        (Some(Paused::Stopped), "Stopped", Mark::Stopped),
        (Some(Paused::Hold), "On hold", Mark::Run),
        (None, "Needs input", Mark::Input),
    ] {
        let item = one_task(TaskRow {
            need: Some(Need::Input),
            paused,
            ..root_task()
        });
        assert_eq!((item.state.as_str(), item.mark), (words, Some(mark)));
    }
}

#[test]
fn a_task_is_marked_by_its_state_and_need() {
    for (state, need, mark) in [
        (Proposed, None, Mark::Queued),
        (InProgress, None, Mark::Run),
        (Blocked, Some(Need::Stuck), Mark::Input),
        (Review, None, Mark::Run),
        (Done, None, Mark::Done),
        (InProgress, Some(Need::Stuck), Mark::Input),
        (InProgress, Some(Need::Review), Mark::Review),
    ] {
        let item = one_task(TaskRow {
            state,
            need,
            ..root_task()
        });
        assert_eq!(item.mark, Some(mark), "{state:?} {need:?}");
    }
}

#[test]
fn a_conversation_is_marked_by_what_it_needs() {
    for (need, mark) in [
        (Some(Need::Input), Some(Mark::Input)),
        (Some(Need::Stuck), Some(Mark::Input)),
        (Some(Need::Review), Some(Mark::Review)),
        (None, None),
    ] {
        let thread = ThreadRow {
            id: "th",
            title: "Trial pricing",
            last_active_at: NINE,
            last_sender_id: Some("maya"),
            last_message_preview: Some("Which price?"),
            need,
            ..Default::default()
        };
        let items = conversation_items(&[thread], "finn", &Names::new(), &[], clock());
        assert_eq!(items[0].mark, mark);
    }
}

#[test]
fn a_message_reads_in_the_bell_by_what_it_does() {
    for (kind_of, you, words) in [
        ("plain", "sam", "Mentioned you · Alex"),
        ("plain", "kim", "New reply · Alex"),
        ("huddle", "kim", "Alex started a huddle"),
    ] {
        let refs = crate::local::json(r#"[{"kind":"mention","identityId":"sam"}]"#).unwrap();
        let change = Change {
            object: "thread",
            object_id: "th",
            kind: "message",
            actor: "alex",
            at: NINE,
            message_type: Some(kind_of),
            refs: Some(&refs),
            ..Default::default()
        };
        assert_eq!(note_what(&change, &names(&[("alex", "Alex")]), you), words);
    }
}

#[test]
fn while_you_focus_a_new_conversation_and_one_with_new_activity_wait() {
    let held = names(&[("quiet", NINE), ("moved", NINE)]);
    let now = [
        ("quiet", NINE),
        ("moved", "2026-10-21T09:05:00.000Z"),
        ("new", "2026-10-21T09:06:00.000Z"),
    ];
    assert_eq!(new_since(&held, now), 2);
}

#[test]
fn tasks_are_counted_in_words() {
    for (n, words) in [(1, "1 task"), (6, "6 tasks"), (0, "0 tasks")] {
        assert_eq!(count_tasks(n), words);
    }
}

#[test]
fn a_document_says_in_the_tree_that_it_is_an_app_or_a_draft() {
    for (html, proposed, note) in [
        (false, false, None),
        (false, true, Some("draft")),
        (true, false, Some("app")),
        (true, true, Some("app · draft")),
    ] {
        let doc = DocRow {
            id: "d",
            title: "Pricing",
            html,
            proposed,
            scope_id: Some("growth"),
            ..Default::default()
        };
        let teams = [Team {
            id: "growth".into(),
            name: "Growth".into(),
        }];
        assert_eq!(knowledge_tree(&[doc], &teams)[1].doc.note, note);
    }
}

#[test]
fn knowledge_opens_on_the_first_document_in_the_tree_skipping_empty_team_spaces() {
    let team = |id: &str| Team {
        id: id.into(),
        name: id.into(),
    };
    let teams = [team("growth"), team("support")];
    let refunds = DocRow {
        id: "refunds",
        title: "Refunds",
        scope_id: Some("support"),
        ..Default::default()
    };
    assert_eq!(
        first_doc(&knowledge_tree(&[refunds], &teams)),
        Some("refunds")
    );
    assert_eq!(first_doc(&knowledge_tree(&[], &teams)), None);
}

#[test]
fn a_mention_waits_on_you_until_you_have_read_it() {
    for (read, words, mark) in [
        (false, "Mentioned you", Some(Mark::Mention)),
        (true, "Maya:", None),
    ] {
        let thread = ThreadRow {
            id: "th",
            title: "Refund wording",
            last_active_at: NINE,
            last_sender_id: Some("maya"),
            last_message_preview: Some("@Finn can you read it?"),
            mentions_you: true,
            ..Default::default()
        };
        let inbox = notifications_of(&[InboxRow {
            id: "ib-1",
            read,
            change: Some(Change {
                object: "thread",
                object_id: "th",
                kind: "message",
                actor: "maya",
                at: NINE,
                ..Default::default()
            }),
        }]);
        let items = conversation_items(
            &[thread],
            "finn",
            &names(&[("maya", "Maya")]),
            &inbox,
            clock(),
        );
        assert_eq!((items[0].state.as_str(), items[0].mark), (words, mark));
    }
}

fn thread(id: &'static str) -> ThreadRow<'static> {
    ThreadRow {
        id,
        title: "Thread",
        last_active_at: NINE,
        last_sender_id: Some("maya"),
        last_message_preview: Some("hi"),
        ..Default::default()
    }
}

#[test]
fn conversations_split_resolved_threads_into_archived_unless_they_still_need_you() {
    let items = conversation_items(
        &[
            thread("open"),
            ThreadRow {
                resolved: true,
                ..thread("done")
            },
            ThreadRow {
                resolved: true,
                need: Some(Need::Review),
                ..thread("needs")
            },
        ],
        "finn",
        &Names::new(),
        &[],
        clock(),
    );
    let (open, archived) = split_inbox(&items);
    assert_eq!(ids(&open), ["needs", "open"]);
    assert_eq!(ids(&archived), ["done"]);
    assert!(open[1].can_archive);
    assert!(!open[0].can_archive);
}

#[test]
fn my_order_puts_pinned_conversations_first_by_position_and_the_rest_by_recency() {
    let items = conversation_items(
        &[
            ThreadRow {
                pinned: true,
                position: 2,
                last_active_at: "2026-10-21T12:00:00.000Z",
                ..thread("p2")
            },
            ThreadRow {
                pinned: true,
                position: 1,
                last_active_at: "2026-10-21T08:00:00.000Z",
                ..thread("p1")
            },
            ThreadRow {
                resolved: true,
                last_active_at: "2026-10-21T07:00:00.000Z",
                ..thread("old")
            },
            ThreadRow {
                last_active_at: "2026-10-21T11:00:00.000Z",
                ..thread("recent")
            },
        ],
        "finn",
        &Names::new(),
        &[],
        clock(),
    );
    let (pinned, rest) = conversations_by_order(&items);
    assert_eq!(ids(&pinned), ["p1", "p2"]);
    assert_eq!(ids(&rest), ["recent", "old"]);
}

#[test]
fn work_keeps_done_tasks_open_until_archived_and_only_those_can_be_archived() {
    let items = work_items(
        &[
            TaskRow {
                id: "run",
                position: 2,
                ..root_task()
            },
            TaskRow {
                id: "done-open",
                state: Done,
                position: 1,
                ..root_task()
            },
            TaskRow {
                id: "done-arch",
                state: Done,
                archived: true,
                position: 0,
                ..root_task()
            },
        ],
        &Names::new(),
        &[],
        clock(),
    );
    let (open, archived) = split_inbox(&items);
    assert_eq!(ids(&open), ["run", "done-open"]);
    assert_eq!(ids(&archived), ["done-arch"]);
    assert!(!open[0].can_archive);
    assert!(open[1].can_archive);
    assert_eq!(
        ids(&work_by_order(&items)),
        ["done-open", "run", "done-arch"]
    );
}

#[test]
fn dragging_keeps_gaps_for_hidden_teams_and_only_writes_changed_positions() {
    let changes = |rows: &[(&str, i64)]| position_changes(rows, "b", "a");
    assert_eq!(
        changes(&[("a", 2), ("b", 5), ("c", 7)]),
        [("b".into(), 2), ("a".into(), 5)]
    );
    assert_eq!(changes(&[("a", 0), ("b", 0)]), [("a".into(), 1)]);
}

#[test]
fn reordering_moves_an_item_to_the_target_slot() {
    assert_eq!(reorder_ids(&["a", "b", "c"], "c", "a"), ["c", "a", "b"]);
    assert_eq!(reorder_ids(&["a", "b", "c"], "a", "c"), ["b", "c", "a"]);
    assert_eq!(reorder_ids(&["a", "b"], "a", "a"), ["a", "b"]);
}

// Beyond the old tests: answers taken from the old functions under Node 24.

#[test]
fn ages_step_from_now_to_a_date() {
    for (at, words) in [
        ("", "Invalid Date"),
        ("2027-01-01T00:00:00.000Z", "now"),
        ("2026-10-21T11:59:00.001Z", "now"),
        ("2026-10-21T11:59:00.000Z", "1m"),
        ("2026-10-21T11:00:00.001Z", "59m"),
        ("2026-10-20T12:00:00.001Z", "23h"),
        ("2026-10-20T12:00:00.000Z", "yesterday"),
        ("2026-10-19T12:00:00.000Z", "Mon"),
        ("2026-10-14T12:00:00.001Z", "Wed"),
        ("2026-10-14T12:00:00.000Z", "14 Oct"),
        ("2026-09-03T12:00:00.000Z", "3 Sept"),
    ] {
        assert_eq!(age(at, clock()), words, "{at}");
    }
}

#[test]
fn the_day_of_an_age_is_the_local_one() {
    let east = |_| 2 * 3600;
    let clock = Clock {
        utc_offset_secs: &east,
        ..clock()
    };
    assert_eq!(age("2026-09-03T23:00:00.000Z", clock), "4 Sept");
}

#[test]
fn names_and_titles_sort_as_the_browser_sorts_them() {
    let teams = teams_of([
        ("1", "zebra"),
        ("2", "Ärger"),
        ("3", "apple"),
        ("4", "Apple"),
    ]);
    assert_eq!(
        teams.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
        ["apple", "Apple", "Ärger", "zebra"]
    );
}

#[test]
fn letters_are_cut_where_the_old_app_cuts_them() {
    assert_eq!(marks::initials("😀😃"), "😀");
    assert_eq!(marks::initials("🚀 Launch"), "\u{fffd}L");
    assert_eq!(marks::initials("ß"), "SS");
    assert_eq!(program_name("CODEX"), "Codex");
}

#[test]
fn drafts_of_others_come_first_then_what_was_edited() {
    let page = |id, proposed, by| DocRow {
        id,
        title: id,
        proposed,
        updated_by: by,
        updated_at: NINE,
        scope_id: Some("growth"),
        ..Default::default()
    };
    let docs = [
        page("mine", true, "finn"),
        page("theirs", true, "maya"),
        page("live", false, "maya"),
    ];
    let edited = |read, object_id| InboxRow {
        id: object_id,
        read,
        change: Some(Change {
            object: "document",
            object_id,
            kind: "changed",
            actor: "gone",
            at: "2026-10-21T11:00:00.000Z",
            ..Default::default()
        }),
    };
    let about_nothing = InboxRow {
        id: "bare",
        read: false,
        change: None,
    };
    let inbox = notifications_of(&[
        about_nothing,
        edited(false, "theirs"),
        edited(false, "live"),
        edited(false, "deleted"),
    ]);
    assert_eq!(
        inbox.iter().map(|n| n.id).collect::<Vec<_>>(),
        ["theirs", "live", "deleted"]
    );
    let teams = [Team {
        id: "growth".into(),
        name: "Growth".into(),
    }];
    let items = knowledge_items(
        &docs,
        "finn",
        &names(&[("maya", "Maya")]),
        &teams,
        &inbox,
        clock(),
    );
    let shown: Vec<_> = items
        .iter()
        .map(|i| [&i.id, &i.state, &i.who, &i.age].map(String::as_str))
        .collect();
    assert_eq!(
        shown,
        [
            ["theirs", "Publish?", "draft by Maya", "3h"],
            ["live", "Edited by someone", "Growth", "1h"],
        ]
    );
    assert!(items[0].yours && items[1].fresh);
}

#[test]
fn only_tasks_without_parts_count_as_parts() {
    let tasks = [
        TaskRow {
            id: "root",
            ..root_task()
        },
        TaskRow {
            id: "c1",
            parent_id: Some("root"),
            state: Done,
            ..root_task()
        },
        TaskRow {
            id: "c2",
            parent_id: Some("root"),
            ..root_task()
        },
        TaskRow {
            id: "gc1",
            parent_id: Some("c2"),
            state: Done,
            ..root_task()
        },
        TaskRow {
            id: "gc2",
            parent_id: Some("c2"),
            state: TaskState::Killed,
            ..root_task()
        },
        TaskRow {
            id: "killed-root",
            state: TaskState::Killed,
            ..root_task()
        },
    ];
    let items = work_items(&tasks, &Names::new(), &[], clock());
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].state, "2 of 3 done");
}

#[test]
fn ages_cross_dst_leap_days_and_year_borders() {
    // 2026-03-08T07:00Z is EDT (-4h); earlier 06:00Z is EST (-5h).
    let us_east = |at_ms: i64| {
        if at_ms >= 1_772_953_200_000 {
            -4 * 3600
        } else {
            -5 * 3600
        }
    };
    let clk = Clock {
        now_ms: 1_773_576_000_000, // 2026-03-15T12:00:00Z
        utc_offset_secs: &us_east,
    };
    assert_eq!(age("2026-03-08T04:30:00.000Z", clk), "7 Mar");
    assert_eq!(age("2026-03-08T05:30:00.000Z", clk), "8 Mar");
    assert_eq!(age("2024-02-29T12:00:00.000Z", clk), "29 Feb");
    assert_eq!(age("2025-12-31T23:30:00.000Z", clk), "31 Dec");
    assert_eq!(age("2026-01-01T04:30:00.000Z", clk), "31 Dec");
}

#[test]
fn note_what_covers_every_notification_kind() {
    let nm = names(&[("alex", "Alex")]);
    let ch = |object, kind, state, status, message_type| Change {
        object,
        object_id: "o",
        kind,
        actor: "alex",
        at: NINE,
        state,
        status,
        message_type,
        refs: None,
    };
    for (change, expected) in [
        (
            ch("task", "changed", Some("done"), None, None),
            "Task done · Alex",
        ),
        (
            ch("task", "changed", Some("blocked"), None, None),
            "Alex is stuck",
        ),
        (
            ch("document", "changed", None, Some("active"), None),
            "Published · Alex",
        ),
        (
            ch("document", "changed", None, None, None),
            "Edited by Alex",
        ),
        (
            ch("thread", "message", None, None, Some("review")),
            "Alex raised a review",
        ),
        (
            ch("thread", "message", None, None, Some("questionnaire")),
            "Alex asks",
        ),
        (ch("task", "created", None, None, None), "New task · Alex"),
        (ch("user", "changed", None, None, None), "Alex changed it"),
    ] {
        assert_eq!(note_what(&change, &nm, "sam"), expected);
    }
}

#[test]
fn a_program_has_its_own_mark() {
    assert_eq!(marks::program_mark("claude"), "CL");
    assert_eq!(marks::program_mark("codex"), "CX");
    assert_eq!(marks::program_mark("gemini"), "GE");
}
