//! Every scenario of task-page.test.ts (loop.test.ts is in `design/content_tests.rs`), then the
//! same made-up trees answered by the old functions under Node.
use super::*;

const NOW: &str = "2026-10-21T16:00:00.000Z";

fn at(day: u32) -> String {
    format!("2026-10-{day:02}T09:00:00.000Z")
}

fn val(text: &str) -> Value {
    json(text).expect(text)
}

/// A task as `open_task` gives one, with its parts. `more` overrides fields.
fn node(id: &str, more: &str, children: &[String]) -> String {
    let mut fields = vec![
        ("id".to_owned(), format!("\"{id}\"")),
        ("title".into(), format!("\"{id}\"")),
        ("ownerAgentId".into(), "\"builder\"".into()),
        ("doneWhen".into(), "[]".into()),
        ("state".into(), "\"in_progress\"".into()),
        ("createdAt".into(), format!("\"{}\"", at(7))),
        ("updatedAt".into(), format!("\"{}\"", at(20))),
        ("completedAt".into(), "null".into()),
        ("need".into(), "null".into()),
        ("paused".into(), "null".into()),
        ("dependencies".into(), "null".into()),
    ];
    for (key, value) in val(&format!("{{{more}}}")).as_object().unwrap().iter() {
        let value = value.to_string();
        match fields.iter_mut().find(|f| f.0 == key.as_str()) {
            Some(field) => field.1 = value,
            None => fields.push((key.as_str().into(), value)),
        }
    }
    let fields: String = fields
        .iter()
        .map(|(key, value)| format!("\"{key}\":{value},"))
        .collect();
    format!("{{{fields}\"children\":[{}]}}", children.join(","))
}

fn done(id: &str) -> String {
    node(
        id,
        &format!(r#""state":"done","completedAt":"{}""#, at(12)),
        &[],
    )
}

fn tree_of(root: &Value) -> Tree<'_> {
    Tree::new(root, list(root, "children"))
}

fn trials() -> Value {
    let understand = node(
        "understand",
        &format!(r#""state":"done","completedAt":"{}""#, at(12)),
        &[done("numbers"), done("dropoff")],
    );
    let build = node(
        "build",
        r#""need":"input""#,
        &[
            node("card", r#""need":"input""#, &[]),
            node("layout", r#""state":"review","need":"review""#, &[]),
            node("reminder", "", &[]),
        ],
    );
    let test = node(
        "test",
        r#""state":"hold","dependencies":"[\"build\"]""#,
        &[],
    );
    val(&node("trials", "", &[understand, build, test]))
}

fn builder(_: &Value) -> String {
    "Builder".into()
}

fn set(ids: &[&'static str]) -> HashSet<&'static str> {
    ids.iter().copied().collect()
}

#[test]
fn the_tally_of_a_tasks_parts() {
    for (paused, words) in [
        (
            "null",
            "2 of 6 done · 1 needs input · 1 needs review · 1 running",
        ),
        (r#""stopped""#, "2 of 6 done · stopped"),
        (
            r#""hold""#,
            "2 of 6 done · on hold · 1 needs input · 1 needs review · 1 running",
        ),
    ] {
        let parts = trials();
        let root = val(&node(
            "trials",
            &format!(r#""paused":{paused}"#),
            &list(&parts, "children")
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>(),
        ));
        let tree = tree_of(&root);
        assert_eq!(tally(&tree, tree.root, &set(&["reminder"])), words);
    }
}

#[test]
fn the_bar_above_a_running_task_names_who_is_on_it() {
    let root = val(&node("reminder", "", &[]));
    let tree = tree_of(&root);
    assert_eq!(
        head_words(&tree, tree.root, &set(&["reminder"]), &builder),
        "Builder is on it"
    );
}

#[test]
fn starting_a_run_updates_the_header_while_held_and_blocked_work_keeps_its_own_status() {
    let root = val(&node(
        "root",
        "",
        &[
            node("start", r#""state":"accepted""#, &[]),
            node("held", r#""state":"hold""#, &[]),
            node("paused", r#""state":"accepted","paused":"hold""#, &[]),
            node("blocked", r#""state":"blocked""#, &[]),
            node("killed", r#""state":"killed""#, &[]),
            node("ended", "", &[]),
        ],
    ));
    let tree = tree_of(&root);
    let active = running_task_ids(&tree, &[], |_| true);
    assert_eq!(active, set(&["start"]));
    let start = tree.get("start").unwrap();
    assert_eq!(
        head_words(&tree, start, &active, &builder),
        "Builder is on it"
    );
    assert_eq!(tally(&tree, tree.root, &active), "0 of 6 done · 1 running");
}

#[test]
fn a_parts_chip_says_how_it_stands() {
    let root = trials();
    let tree = tree_of(&root);
    let running = set(&["reminder"]);
    for (id, words) in [
        ("numbers", "Done"),
        ("understand", "Done"),
        ("build", "0 of 3 done"),
        ("card", "Needs input"),
        ("layout", "Needs review"),
        ("reminder", "Builder is on it"),
        ("test", "Waits"),
    ] {
        let n = tree.get(id).unwrap();
        assert_eq!(chip_words(&tree, n, &running, &builder), words, "{id}");
    }
}

#[test]
fn a_part_not_done_under_a_stopped_task_says_stopped_a_done_one_stays_done() {
    let root = val(&node(
        "root",
        r#""paused":"stopped""#,
        &[
            node("a", r#""paused":"stopped","need":"input""#, &[]),
            done("b"),
        ],
    ));
    let tree = tree_of(&root);
    let words: Vec<_> = ["a", "b"]
        .into_iter()
        .map(|id| chip_words(&tree, tree.get(id).unwrap(), &set(&[]), &builder))
        .collect();
    assert_eq!(words, ["Stopped", "Done"]);
}

#[test]
fn the_stand_line() {
    let root = trials();
    let tree = tree_of(&root);
    let running = set(&["reminder"]);
    let now = parse_iso_ms(NOW).unwrap();
    for (id, line) in [
        (
            "trials",
            "Two of six parts are done. One needs input, one needs a review, one is running.",
        ),
        ("understand", "Done 9 days ago. Both parts are finished."),
        (
            "test",
            "Waits for “build”. It starts by itself when that is done.",
        ),
        (
            "layout",
            "The work is finished. It closes once it is reviewed.",
        ),
        (
            "card",
            "Builder stopped to ask a question, and waits for the answer.",
        ),
        ("reminder", "Builder is working on this."),
        ("numbers", "Done 9 days ago. It closed by itself."),
    ] {
        let n = tree.get(id).unwrap();
        assert_eq!(stand_line(&tree, n, &running, &builder, now), line, "{id}");
    }
    for (more, line) in [
        (
            r#""paused":"stopped""#,
            "Stopped. The agents stopped where they were; nothing they did is undone. Start again, and they pick up from there.",
        ),
        (
            r#""state":"in_progress""#,
            "Builder is on this. Nothing is running right now.",
        ),
    ] {
        let x = val(&node("x", more, &[]));
        let tree = tree_of(&x);
        assert_eq!(stand_line(&tree, tree.root, &set(&[]), &builder, now), line);
    }
}

#[test]
fn a_finished_task_says_how_it_closed() {
    for (lines, words) in [
        ("[]", "Closed by itself"),
        (
            r#"[{"id":"r","what":"Looked at","by":"review","state":"met","how":null}]"#,
            "Was reviewed before it closed",
        ),
    ] {
        let x = val(&node(
            "x",
            &format!(r#""state":"done","doneWhen":{lines}"#),
            &[],
        ));
        assert_eq!(closing(&x), words);
    }
}

#[test]
fn came_from_a_conversation_that_was_there_first() {
    for (thread, came) in [(19, true), (20, false)] {
        let task = val(&node("x", &format!(r#""createdAt":"{}""#, at(20)), &[]));
        let thread = val(&format!(r#"{{"createdAt":"{}"}}"#, at(thread)));
        assert_eq!(came_from(&task, &thread), came);
    }
}

#[test]
fn an_ask_found_from_several_parts_shows_once_where_it_says_it_belongs() {
    let plain = val(r#"{"id":"r1","payload":{}}"#);
    let named = val(r#"{"id":"r2","payload":{"taskId":"part-2"}}"#);
    let asks = [
        ("root", &plain),
        ("part-1", &plain),
        ("root", &named),
        ("part-2", &named),
    ];
    let shown: Vec<_> = one_per_ask(&asks)
        .into_iter()
        .map(|(task, message)| (task, id(message)))
        .collect();
    assert_eq!(shown, [("root", "r1"), ("part-2", "r2")]);
}

const PEOPLE: [(&str, &str, bool); 4] = [
    ("agent-a", "Claude for Finn", true),
    ("agent-b", "Codex for Maya", true),
    ("run-1", "Claude for Alex", true),
    ("human-1", "Alex Johnson", false),
];

fn people() -> People<'static> {
    PEOPLE
        .into_iter()
        .map(|(id, name, run)| {
            let person = Sender {
                name,
                run,
                ..Sender::default()
            };
            (id, person)
        })
        .collect()
}

fn session(id: &str, agent: &str, more: &str) -> Value {
    let fields = [
        ("state", r#""ended""#),
        ("outcome", r#""completed""#),
        ("failureReason", "null"),
        ("handoverNotes", "null"),
        ("queuedAt", r#""2026-10-01T08:00:00.000Z""#),
        ("startedAt", r#""2026-10-01T08:01:00.000Z""#),
        ("endedAt", r#""2026-10-01T09:00:00.000Z""#),
    ];
    let given = val(&format!("{{{more}}}"));
    let fields: String = fields
        .into_iter()
        .map(|(key, value)| {
            let value = given
                .get(key)
                .map_or_else(|| value.to_owned(), Value::to_string);
            format!(r#","{key}":{value}"#)
        })
        .collect();
    val(&format!(r#"{{"id":"{id}","agentId":"{agent}"{fields}}}"#))
}

#[test]
fn runs_use_the_full_name_and_show_a_failure_only_for_a_failed_outcome() {
    let sessions = [
        session(
            "s1",
            "agent-a",
            r#""handoverNotes":"All done.","failureReason":"Retry finished.""#,
        ),
        session(
            "s2",
            "agent-b",
            r#""outcome":"failed","failureReason":"Timeout.""#,
        ),
    ];
    let people = people();
    let runs: Vec<_> = runs_of(&sessions, &people)
        .iter()
        .map(|r| (r.name, r.notes, r.failure))
        .collect();
    assert_eq!(
        runs,
        [
            ("Claude for Finn", Some("All done."), None),
            ("Codex for Maya", None, Some("Timeout.")),
        ]
    );
}

#[test]
fn runs_are_ordered_by_their_latest_activity() {
    let sessions = [
        session("ended", "agent-b", &format!(r#""endedAt":"{}""#, at(2))),
        session(
            "queued",
            "agent-a",
            &format!(
                r#""state":"queued","startedAt":null,"endedAt":null,"queuedAt":"{}""#,
                at(4)
            ),
        ),
        session(
            "running",
            "agent-a",
            &format!(
                r#""state":"running","endedAt":null,"startedAt":"{}""#,
                at(3)
            ),
        ),
    ];
    let people = people();
    let runs: Vec<_> = runs_of(&sessions, &people)
        .iter()
        .map(|r| (r.id, r.when.map(str::to_owned)))
        .collect();
    assert_eq!(
        runs,
        [
            ("queued", Some(at(4))),
            ("running", Some(at(3))),
            ("ended", Some(at(2))),
        ]
    );
}

#[test]
fn the_owners_name() {
    let run = |state| Run {
        id: "r",
        name: "Claude for Alex",
        state,
        notes: None,
        failure: None,
        when: None,
    };
    let people = people();
    for (owner, runs, expected) in [
        (r#""run-1""#, vec![], "Claude for Alex"),
        (r#""human-1""#, vec![], "Alex"),
        (r#""unknown""#, vec![], ""),
        ("null", vec![], "Nobody"),
        ("null", vec![run("ended")], "Claude for Alex"),
        ("null", vec![run("queued")], "Nobody"),
        ("null", vec![run("running")], "Claude for Alex"),
    ] {
        let task = val(&format!(r#"{{"ownerAgentId":{owner}}}"#));
        assert_eq!(owner_name(&task, &people, &runs), expected, "{owner}");
    }
}

#[test]
fn dependency_ids_are_read_without_breaking() {
    for (dependencies, expected) in [
        (r#""[\"a\",\"b\"]""#, &["a", "b"][..]),
        (r#""[""#, &[]),
        (r#""{}""#, &[]),
    ] {
        let part = val(&node(
            "part",
            &format!(r#""dependencies":{dependencies}"#),
            &[],
        ));
        assert_eq!(waits_for(&part), expected);
    }
}

/// Made-up trees answered by the old functions under Node, as of [`NOW`].
#[test]
fn made_up_trees_answer_as_the_old_functions_did() {
    let cases = val(include_str!("task_page_fixture.json"));
    let people: People = [
        ("run", "Claude for Finn", true),
        ("man", "Alex Johnson", false),
        ("bot", "Builder", false),
    ]
    .into_iter()
    .map(|(id, name, run)| {
        let person = Sender {
            name,
            run,
            ..Sender::default()
        };
        (id, person)
    })
    .collect();
    let now = parse_iso_ms(NOW).unwrap();
    let words = |v: &Value| v.as_str().unwrap().to_owned();
    for case in cases.as_array().unwrap() {
        let root = &case["root"];
        let tree = tree_of(root);
        let sessions = list(case, "sessions");
        let live: Vec<Value> = sessions
            .iter()
            .filter(|s| string(s, "state") == Some("running"))
            .cloned()
            .collect();
        let running = running_task_ids(&tree, &live, |id| people.get(id).is_some_and(|p| p.run));
        let mut ids: Vec<_> = running.iter().copied().collect();
        ids.sort_unstable();
        assert_eq!(
            ids,
            list(case, "running").iter().map(words).collect::<Vec<_>>(),
            "{root}"
        );
        for expected in list(case, "tasks") {
            let task = tree.get(expected[0].as_str().unwrap()).unwrap();
            let mine: Vec<Value> = sessions
                .iter()
                .filter(|s| string(s, "taskId") == Some(id(task)))
                .cloned()
                .collect();
            let runs = runs_of(&mine, &people);
            let owner = |t: &Value| {
                let runs = if id(t) == id(task) { &runs[..] } else { &[] };
                owner_name(t, &people, runs)
            };
            let said = [
                tally(&tree, task, &running),
                chip_words(&tree, task, &running, &owner),
                head_words(&tree, task, &running, &owner),
                stand_line(&tree, task, &running, &owner, now),
                closing(task).into(),
                owner(task),
            ];
            let old: Vec<_> = (1..7).map(|i| words(&expected[i])).collect();
            assert_eq!(said.to_vec(), old, "{task}");
            assert_eq!(
                waits_for(task),
                list_at(expected, 7).iter().map(words).collect::<Vec<_>>(),
                "{task}"
            );
            let below = [Need::Input, Need::Review]
                .map(|k| tree.needs_below(task, k) as u64)
                .to_vec();
            assert_eq!(
                below,
                list_at(expected, 8)
                    .iter()
                    .map(|n| n.as_u64().unwrap())
                    .collect::<Vec<_>>(),
                "{task}"
            );
            let updated = string(task, "updatedAt").unwrap();
            assert_eq!(ago(updated, now), words(&expected[9]), "{task}");
            let runs: Vec<_> = runs
                .iter()
                .map(|r| {
                    [
                        Some(r.id),
                        Some(r.name),
                        Some(r.state),
                        r.notes,
                        r.failure,
                        r.when,
                    ]
                })
                .collect();
            let old: Vec<Vec<_>> = list_at(expected, 10)
                .iter()
                .map(|r| r.as_array().unwrap().iter().map(Value::as_str).collect())
                .collect();
            assert_eq!(
                runs.iter().map(|r| r.to_vec()).collect::<Vec<_>>(),
                old,
                "{task}"
            );
        }
    }
}

fn list_at(value: &Value, at: usize) -> &[Value] {
    value[at].as_array().unwrap()
}

#[test]
fn ago_rounds_half_hours_half_days_and_future_times_as_js_did() {
    let now = parse_iso_ms(NOW).unwrap();
    for (iso, expected) in [
        ("2026-10-31T16:00:00.000Z", "1 min ago"), // future 10d
        ("2026-10-21T16:00:30.000Z", "1 min ago"), // future 30s
        ("2026-10-21T16:00:00.000Z", "1 min ago"), // now
        ("2026-10-21T15:58:31.000Z", "1 min ago"), // 89s
        ("2026-10-21T15:58:30.000Z", "2 min ago"), // 90s
        ("2026-10-21T15:00:31.000Z", "59 min ago"),
        ("2026-10-21T15:00:30.000Z", "1h ago"), // 59.5m -> 60m
        ("2026-10-21T14:31:00.000Z", "1h ago"),
        ("2026-10-21T14:30:00.000Z", "2h ago"), // exact 1.5h
        ("2026-10-21T13:30:00.000Z", "3h ago"), // exact 2.5h
        ("2026-10-20T16:31:00.000Z", "23h ago"),
        ("2026-10-20T16:30:00.000Z", "yesterday"), // 23.5h -> 24h
        ("2026-10-20T05:00:00.000Z", "yesterday"), // 35h
        ("2026-10-20T04:30:00.000Z", "2 days ago"), // 35.5h -> 36h -> 2d
        ("2026-10-20T04:00:00.000Z", "2 days ago"), // exact 1.5d
        ("2026-10-19T04:00:00.000Z", "3 days ago"), // exact 2.5d
        ("2026-10-08T05:00:00.000Z", "13 days ago"),
        ("2026-10-08T04:00:00.000Z", "2 weeks ago"), // exact 13.5d -> 14d
        ("2026-10-04T16:00:00.000Z", "2 weeks ago"), // 17d
        ("2026-10-04T04:00:00.000Z", "3 weeks ago"), // 17.5d -> 18d
        ("2026-10-21T16:30:00+02:00", "2h ago"),
        ("2026-10-21T09:00:00-05:30", "2h ago"),
        ("not-a-date", "NaN weeks ago"),
        ("", "NaN weeks ago"),
    ] {
        assert_eq!(ago(iso, now), expected, "{iso}");
    }
}

#[test]
fn odd_trees_missing_fields_part_counts_and_non_ascii_titles() {
    let now = parse_iso_ms(NOW).unwrap();
    // 0, 1, 2, 12, 13 parts: words up to twelve, digits past twelve.
    let parts = |n: usize, done_n: usize| {
        let kids: Vec<_> = (0..n)
            .map(|i| {
                if i < done_n {
                    done(&format!("p{i}"))
                } else {
                    node(&format!("p{i}"), "", &[])
                }
            })
            .collect();
        val(&node("r", "", &kids))
    };
    let check = |root: &Value, expected: &str| {
        let tree = tree_of(root);
        assert_eq!(
            stand_line(&tree, tree.root, &set(&[]), &builder, now),
            expected
        );
    };
    check(
        &parts(0, 0),
        "Builder is on this. Nothing is running right now.",
    );
    check(&parts(1, 0), "No of one parts are done.");
    check(&parts(1, 1), "Done yesterday. All one parts are finished.");
    check(&parts(2, 1), "One of two parts are done.");
    check(&parts(2, 2), "Done yesterday. Both parts are finished.");
    check(&parts(12, 5), "Five of twelve parts are done.");
    check(
        &parts(12, 12),
        "Done yesterday. All twelve parts are finished.",
    );
    check(&parts(13, 0), "0 of 13 parts are done.");
    check(&parts(13, 1), "1 of 13 parts are done.");
    check(&parts(13, 13), "Done yesterday. All 13 parts are finished.");

    // Non-ASCII titles, missing wait target, unknown state, malformed dependencies.
    let odd = val(
        r#"{"id":"odd","title":"Äpfel 日本語","state":"mystery","dependencies":"not json","children":[
            {"id":"c1","title":"Überprüfung","state":"hold","dependencies":"[\"missing\",\"c2\",3,null]","children":[]},
            {"id":"c2","title":"Öffnen 🎉","state":"in_progress","dependencies":"123","children":[]},
            {"id":"c3","title":"Ghost wait","state":"hold","dependencies":"[\"gone\"]","children":[]}
        ]}"#,
    );
    let tree = tree_of(&odd);
    assert_eq!(waits_for(tree.root), Vec::<String>::new());
    assert_eq!(waits_for(tree.get("c1").unwrap()), ["missing", "c2"]);
    assert_eq!(waits_for(tree.get("c2").unwrap()), Vec::<String>::new());
    assert_eq!(
        stand_line(&tree, tree.get("c1").unwrap(), &set(&[]), &builder, now),
        "Waits for “Öffnen 🎉”. It starts by itself when that is done."
    );
    assert_eq!(
        stand_line(&tree, tree.get("c3").unwrap(), &set(&[]), &builder, now),
        "Not started."
    );
    assert_eq!(
        chip_words(&tree, tree.get("c1").unwrap(), &set(&[]), &builder),
        "Waits"
    );

    // Empty-string ownerAgentId is falsy like null in JS, and empty taskId never matches.
    let people = people();
    let empty_owner = val(r#"{"id":"","ownerAgentId":"","state":"in_progress","children":[{}]}"#);
    assert_eq!(owner_name(&empty_owner, &people, &[]), "Nobody");
    let blank_tree = tree_of(&empty_owner);
    assert!(!blank_tree.finished(blank_tree.root));
    assert_eq!(
        running_task_ids(&blank_tree, &[val(r#"{"taskId":""}"#)], |_| true),
        set(&[])
    );
}
