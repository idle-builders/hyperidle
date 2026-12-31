//! The words of the people, plugin and workflow pages against the old app: every scenario of its
//! tests, the answers `tools/parity/record-pages.mjs` recorded from its code, and what People.tsx
//! says from data.

use crate::design::icons::Need;
use crate::local::json;
use crate::people::words::*;
use crate::plugins::words as plugin;
use crate::reader::{list, object, string};
use crate::sidebar_lists::{Clock, Names, Team, short_name};
use crate::workflows::words::*;
use serde_json::Value;
use std::collections::HashSet;

/// 2026-10-21 12:00 UTC.
const NOW: i64 = 1_792_584_000_000;
const UTC: Clock<'static> = Clock {
    now_ms: NOW,
    utc_offset_secs: &|_| 0,
};

fn value(text: &str) -> Value {
    json(text).unwrap_or_else(|| panic!("not JSON: {text}"))
}

fn rows(text: &str) -> Vec<Value> {
    value(text).as_array().expect("a list").to_vec()
}

/// The moment so many hours before now.
fn ago(hours: f64) -> String {
    stamp(NOW - (hours * 3_600_000.) as i64)
}

/// An ISO time, for the few dates the scenarios need around October 2026.
fn stamp(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rest = ms.rem_euclid(86_400_000);
    let (month, day) = crate::sidebar_lists::month_and_day(days);
    // Every date here is in 2025 or 2026.
    let year = if days < 20_454 { 2025 } else { 2026 };
    format!(
        "{year}-{:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        month + 1,
        rest / 3_600_000,
        rest / 60_000 % 60,
        rest / 1000 % 60,
        rest % 1000
    )
}

// --- The recorded answers. ---

fn canon(v: &Value) -> String {
    match v {
        Value::Object(fields) => {
            let mut fields: Vec<String> = fields
                .iter()
                .map(|(k, v)| format!("{k:?}:{}", canon(v)))
                .collect();
            fields.sort();
            format!("{{{}}}", fields.join(","))
        }
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(canon).collect::<Vec<_>>().join(",")
        ),
        Value::String(text) => format!("{text:?}"),
        other => other.to_string(),
    }
}

fn s(text: impl Into<String>) -> Value {
    Value::String(text.into())
}

fn maybe(text: Option<impl Into<String>>) -> Value {
    text.map_or(Value::Null, s)
}

fn array(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

fn number(n: usize) -> Value {
    value(&n.to_string())
}

fn pair(p: &Pair) -> Value {
    object([("what", s(&p.what)), ("why", s(&p.why))])
}

fn start_row(p: &Pair) -> Value {
    let mut fields = vec![("what".into(), s(&p.what)), ("why".into(), s(&p.why))];
    if p.fixed {
        fields.push(("fixed".into(), true.into()));
    } else {
        fields.push(("id".into(), maybe(p.id.clone())));
        fields.push(("paused".into(), p.paused.into()));
    }
    Value::Object(fields.into_iter().collect())
}

fn job_row(j: &Job) -> Value {
    let needs = j.needs.map(|n| match n {
        Need::Input => "input",
        Need::Review => "review",
    });
    array([
        s(&j.id),
        s(&j.title),
        s(&j.words),
        maybe(needs),
        s(j.href.to_string()),
    ])
}

fn run_row(next: Option<(String, String)>) -> Value {
    next.map_or(Value::Null, |(title, when)| {
        object([("title", s(title)), ("when", s(when))])
    })
}

fn page_row(p: &plugin::Page) -> Value {
    let state = match p.state {
        plugin::Stand::On => "on",
        plugin::Stand::Off => "off",
        plugin::Stand::New => "new",
    };
    object([
        ("name", s(&p.name)),
        ("about", maybe(p.about.clone())),
        ("version", s(&p.version)),
        ("state", state.into()),
        ("stand", s(&p.stand)),
        (
            "agents",
            array(p.agents.iter().map(|a| {
                object([
                    ("id", maybe(a.id.clone())),
                    ("name", s(&a.name)),
                    ("what", maybe(a.what.clone())),
                    ("comes", s(&a.comes)),
                ])
            })),
        ),
        ("skills", array(p.skills.iter().map(pair))),
        ("reasons", array(p.reasons.iter().map(pair))),
        ("services", array(p.services.iter().map(pair))),
        ("from", s(&p.from)),
        ("forWhom", s(&p.for_whom)),
        ("installed", maybe(p.installed.clone())),
        (
            "changed",
            array(
                p.changed.iter().map(|c| {
                    object([("key", s(&c.key)), ("what", s(&c.what)), ("why", s(&c.why))])
                }),
            ),
        ),
    ])
}

/// What the Rust rules answer to one recorded input.
fn answer(name: &str, input: &Value) -> Value {
    let text = |field: &str| string(input, field).unwrap_or("");
    let opt = |field: &str| string(input, field);
    let flag = |field: &str| input.get(field).and_then(Value::as_bool) == Some(true);
    let int = |field: &str| input.get(field).and_then(Value::as_i64).unwrap_or(0);
    let many = |field: &str| list(input, field);
    let at = |field: &str| input.get(field).expect("a field");
    let offset = int("offset");
    let offsets = move |_: i64| offset;
    let clock = Clock {
        now_ms: int("now"),
        utc_offset_secs: &offsets,
    };
    let names = || -> Names {
        many("names")
            .iter()
            .filter_map(|n| {
                let n = n.as_array()?;
                Some((n[0].as_str()?.to_owned(), n[1].as_str()?.to_owned()))
            })
            .collect()
    };
    match name {
        "joinWords" => s(join_words(
            &many("words")
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>(),
        )),
        "countWords" => s(count_words(int("people") as usize, int("agents") as usize)),
        "forWords" => maybe(for_words(text("at"), int("now"))),
        "agoWords" => maybe(plugin::ago_words(text("at"), clock)),
        "sinceWords" => maybe(since_words(text("at"), clock)),
        "cronWords" => s(cron_words(text("schedule"))),
        "cronOf" => {
            let often = match text("often") {
                "day" => Often::Day,
                "week" => Often::Week,
                _ => Often::Month,
            };
            s(cron_of(often, text("day"), text("time")))
        }
        "reasonWords" => s(reason_words(input)),
        "eventChoices" => array(EVENT_CHOICES.iter().map(|(about, does)| {
            let does = array(does.iter().map(|d| {
                let mut fields = vec![
                    ("words".into(), d.words.into()),
                    ("event".into(), d.event.into()),
                ];
                if let Some(state) = d.state {
                    fields.push(("filter".into(), object([("state", state.into())])));
                }
                Value::Object(fields.into_iter().collect())
            }));
            object([("about", (*about).into()), ("does", does)])
        })),
        "workflowRows" => {
            let (steps, names) = (many("steps"), names());
            object([
                (
                    "when",
                    array(steps.iter().map(|x| s(workflow_when(x, steps)))),
                ),
                (
                    "alone",
                    array(steps.iter().map(|x| s(workflow_when(x, &[])))),
                ),
                (
                    "starts",
                    array(steps.iter().map(|x| s(starts_words(x, steps)))),
                ),
                (
                    "loops",
                    array((0..steps.len()).map(|i| s(loop_words(steps, i)))),
                ),
                ("line", s(steps_line(steps, &names))),
                (
                    "who",
                    array(
                        steps
                            .iter()
                            .map(|x| s(who_name(x.get("who").unwrap(), &names))),
                    ),
                ),
            ])
        }
        "workflowExamples" => {
            let mut n = 0;
            let mut new_id = || {
                n += 1;
                format!("id-{n}")
            };
            array(EXAMPLES.into_iter().enumerate().map(|(i, title)| {
                let add = workflow_example(i, text("team"), text("you"), &mut new_id);
                object([("title", title.into()), ("add", add)])
            }))
        }
        "pluginName" => s(plugin::plugin_name(text("name"))),
        "plugin" => {
            let team = input
                .get("team")
                .filter(|t| !matches!(t, Value::Null))
                .map(|t| Team {
                    id: string(t, "id").unwrap().into(),
                    name: string(t, "name").unwrap().into(),
                });
            let page = plugin::page(
                at("listing"),
                many("users"),
                text("you"),
                team.as_ref(),
                clock,
            );
            object([
                ("page", page_row(&page)),
                ("line", s(plugin::line(at("listing")))),
            ])
        }
        "crewOf" => {
            let crew = crew_of(many("users"), text("team"), text("you"));
            let id = |u: &&Value| s(string(u, "id").unwrap());
            object([
                (
                    "crews",
                    array(
                        crew.crews
                            .iter()
                            .map(|(p, a)| array([id(p), array(a.iter().map(id))])),
                    ),
                ),
                ("wholeTeam", array(crew.whole_team.iter().map(id))),
            ])
        }
        "jobs" => {
            let tasks = many("tasks");
            let mine = agent_jobs(tasks, text("agent"), clock);
            let asked: HashSet<&str> = many("asked").iter().filter_map(Value::as_str).collect();
            let started = started_jobs(tasks, text("person"), &names(), &asked, int("now"));
            object([
                ("on", array(mine.on.iter().map(job_row))),
                ("doneToday", number(mine.done_today.len())),
                ("started", array(started.iter().map(job_row))),
            ])
        }
        "waiting" => {
            let jobs = waiting_jobs(many("threads"), int("now"));
            object([
                ("jobs", array(jobs.iter().map(job_row))),
                ("stand", s(person_stand(needed(&jobs), flag("you")))),
            ])
        }
        "agentStand" => {
            let running = many("running");
            let running = running.first().map(|r| Running {
                title: string(r, "title").unwrap(),
                since: string(r, "startedAt").unwrap(),
                more: running.len() - 1,
            });
            let next_run = input
                .get("nextRun")
                .filter(|n| !matches!(n, Value::Null))
                .map(|n| {
                    (
                        string(n, "title").unwrap().into(),
                        string(n, "when").unwrap().into(),
                    )
                });
            let doing = Doing {
                paused: flag("paused"),
                unwritten: flag("unwritten"),
                running,
                asking: int("asking") as usize,
                next_run,
            };
            s(agent_stand(&doing, int("now")))
        }
        "nextRun" => run_row(next_run(many("workflows"), text("agent"), int("now"))),
        "startRowsForAgent" => object([
            (
                "rows",
                array(
                    start_rows_for_agent(text("name"), text("agent"), many("workflows"))
                        .iter()
                        .map(start_row),
                ),
            ),
            (
                "next",
                run_row(next_run(many("workflows"), text("agent"), int("now"))),
            ),
        ]),
        "viewerMayTake" => viewer_may_take(at("agent"), text("viewer"), many("teams")).into(),
        "runnerButtonState" => maybe(runner_button(flag("held"), flag("movedAway")).map(
            |b| match b {
                RunnerButton::MoveHere => "move-here",
                RunnerButton::MovedAway => "moved-away",
            },
        )),
        "applyMoveHere" => maybe(move_here_problem(
            input.get("held").and_then(Value::as_bool),
            text("name"),
        )),
        "assignment" => {
            let (who, place) = assignment(opt("owner"), opt("home"));
            object([("who", s(who)), ("where", s(place))])
        }
        "defaultRunnerName" => maybe(default_runner_name(opt("id"), many("users"))),
        "reportProblemUrl" => s(report_problem_url(text("version"), text("platform"))),
        "agentStateLabel" => state_label(
            flag("agent"),
            flag("paused"),
            flag("hasSessions"),
            flag("isMe"),
        )
        .into(),
        "shortNames" => array(many("users").iter().map(|u| {
            let run = u.get("run").and_then(Value::as_bool) == Some(true);
            s(short_name(string(u, "name").unwrap(), run))
        })),
        other => panic!("no rule for {other}"),
    }
}

#[test]
fn every_recorded_answer_of_the_old_app_is_given_again() {
    let cases = rows(include_str!("page_words_cases.json"));
    assert!(!cases.is_empty());
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|case| {
            let name = string(case, "fn").unwrap();
            let input = case.get("in").unwrap();
            let (got, want) = (canon(&answer(name, input)), canon(case.get("out").unwrap()));
            (got != want).then(|| format!("{name} {}\n  old {want}\n  new {got}", canon(input)))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} of {} differ:\n{}",
        wrong.len(),
        cases.len(),
        wrong[..wrong.len().min(8)].join("\n")
    );
}

// --- The scenarios of the old tests. ---

fn user(id: &str, rest: &str) -> Value {
    value(&format!(
        r#"{{"id":"{id}","kind":"human","name":"{id}","status":"active","ownerUserId":null,"teams":[]{rest}}}"#
    ))
}

/// The row with later fields winning over earlier ones.
fn with(mut row: Value, fields: &str) -> Value {
    let changes = value(fields);
    let changes = changes.as_object().expect("an object");
    let Value::Object(kept) = &mut row else {
        panic!("an object")
    };
    kept.extend(changes.clone());
    row
}

const PRODUCT: &str = r#"{"id":"t-product","name":"Product"}"#;
const SUPPORT: &str = r#"{"id":"t-support","name":"Support"}"#;

fn ids(rows: &[&Value]) -> Vec<String> {
    rows.iter()
        .map(|u| string(u, "id").unwrap().to_owned())
        .collect()
}

#[test]
fn a_team_lists_each_person_with_their_agents_you_last_and_no_runs() {
    let users = [
        with(
            user("finn", ""),
            &format!(r#"{{"name":"Finn","teams":[{PRODUCT},{SUPPORT}]}}"#),
        ),
        with(
            user("maya", ""),
            &format!(r#"{{"name":"Maya","teams":[{SUPPORT}]}}"#),
        ),
        with(
            user("builder", ""),
            &format!(r#"{{"kind":"ai","ownerUserId":"finn","teams":[{PRODUCT}]}}"#),
        ),
        with(
            user("designer", ""),
            &format!(r#"{{"kind":"ai","ownerUserId":"maya","teams":[{SUPPORT}]}}"#),
        ),
        with(
            user("old", ""),
            &format!(
                r#"{{"kind":"ai","ownerUserId":"finn","status":"retired","teams":[{PRODUCT}]}}"#
            ),
        ),
        with(
            user("claude-run", ""),
            &format!(r#"{{"kind":"ai","run":true,"ownerUserId":"finn","teams":[{PRODUCT}]}}"#),
        ),
    ];
    let crew = |team| {
        let c = crew_of(&users, team, "finn");
        assert!(c.whole_team.is_empty());
        assert_eq!(c.agents(), 1);
        c.crews
            .iter()
            .map(|(p, a)| (ids(&[p]).remove(0), ids(a)))
            .collect::<Vec<_>>()
    };
    let own = |p: &str, a: &[&str]| (p.to_owned(), a.iter().map(|a| (*a).to_owned()).collect());
    assert_eq!(
        crew("t-support"),
        [own("maya", &["designer"]), own("finn", &[])]
    );
    assert_eq!(crew("t-product"), [own("finn", &["builder"])]);
}

#[test]
fn a_reason_at_a_time_reads_in_words() {
    // What is no hour and minute is written so that the server refuses it.
    for time in [
        "1e1:2", "0x10:0", "+5:6", "8.30", "", "8:", ":30", "10:30:45",
    ] {
        let cron = cron_of(Often::Day, "Monday", time);
        assert!(cron.split(' ').any(|part| part == "NaN"), "{time}: {cron}");
    }
    assert_eq!(cron_of(Often::Day, "Monday", " 9 : 05 "), "5 9 * * *");
    for (cron, words) in [
        ("0 7 * * 1", "Every Monday at 07:00"),
        ("30 16 * * 5", "Every Friday at 16:30"),
        ("0 8 * * *", "Every day at 08:00"),
        ("0 8 1 * *", "Every month on day 1 at 08:00"),
        ("*/5 * * * *", "*/5 * * * *"),
    ] {
        assert_eq!(cron_words(cron), words);
    }
    for (often, time, cron) in [
        (Often::Week, "08:00", "0 8 * * 4"),
        (Often::Day, "07:30", "30 7 * * *"),
        (Often::Month, "08:00", "0 8 1 * *"),
    ] {
        assert_eq!(cron_of(often, "Thursday", time), cron);
        assert_ne!(cron_words(cron), cron);
    }
}

fn task(id: &str, rest: &str) -> Value {
    let row = value(&format!(
        r#"{{"id":"{id}","title":"{id}","parentTaskId":null,"ownerAgentId":"builder","state":"in_progress","threadId":"thr-{id}","updatedAt":"{}","completedAt":null,"paused":null,"startedBy":null,"need":null}}"#,
        ago(6.)
    ));
    with(row, rest)
}

#[test]
fn an_agents_list_is_its_unfinished_parts_and_what_it_finished_today() {
    let tasks = [
        task("trials", r#"{"ownerAgentId":"growth"}"#),
        task("build", r#"{"parentTaskId":"trials"}"#),
        task("email", r#"{"parentTaskId":"build"}"#),
        task("card", r#"{"parentTaskId":"build","need":"input"}"#),
        task("wire", r#"{"parentTaskId":"build","state":"accepted"}"#),
        task(
            "utc",
            &format!(r#"{{"state":"done","completedAt":"{}"}}"#, ago(2.)),
        ),
        task(
            "old",
            &format!(r#"{{"state":"done","completedAt":"{}"}}"#, ago(50.)),
        ),
    ];
    let jobs = agent_jobs(&tasks, "builder", UTC);
    let on: Vec<_> = jobs
        .on
        .iter()
        .map(|j| {
            (
                j.title.as_str(),
                j.words.as_str(),
                j.needs,
                j.href.to_string(),
            )
        })
        .collect();
    let at = |part: &str| format!("/work/trials?part={part}");
    assert_eq!(
        on,
        [
            ("card", "Needs input · 6h", Some(Need::Input), at("card")),
            ("email", "Under way", None, at("email")),
            ("wire", "Waits", None, at("wire")),
        ]
    );
    assert_eq!(jobs.done_today.len(), 1);
    assert_eq!(jobs.done_today[0].words, "Done · 2h ago");
    assert_eq!(jobs.done_today[0].href.to_string(), "/work/utc");
}

fn needed(jobs: &[Job]) -> impl Iterator<Item = Need> + '_ {
    jobs.iter().filter_map(|j| j.needs)
}

fn thread(id: &str, need: &str) -> Value {
    value(&format!(
        r#"{{"id":"{id}","computedTitle":"About {id}","need":{need},"lastActiveAt":"{}"}}"#,
        ago(8.)
    ))
}

#[test]
fn what_waits_on_a_person_and_the_line_that_counts_it() {
    let threads = [
        thread("a", r#""review""#),
        thread("b", "null"),
        thread("c", r#""stuck""#),
        thread("d", r#""input""#),
    ];
    let waiting = waiting_jobs(&threads, NOW);
    let got: Vec<_> = waiting
        .iter()
        .map(|j| (j.title.as_str(), j.words.as_str(), j.needs.unwrap()))
        .collect();
    assert_eq!(
        got,
        [
            ("About a", "Review · 8h", Need::Review),
            ("About c", "Question · an agent waits · 8h", Need::Input),
            ("About d", "Question · 8h", Need::Input),
        ]
    );
    assert_eq!(
        person_stand(needed(&waiting), true),
        "One review and 2 questions wait for you."
    );
    assert_eq!(person_stand(needed(&[]), false), "Nothing waits for them.");
}

fn names(pairs: &[(&str, &str)]) -> Names {
    pairs
        .iter()
        .map(|(id, name)| ((*id).into(), (*name).into()))
        .collect()
}

#[test]
fn what_a_person_started_with_whose_it_is_and_how_far() {
    let tasks = [
        task("trials", r#"{"ownerAgentId":"growth","startedBy":"finn"}"#),
        task("part-done", r#"{"parentTaskId":"trials","state":"done"}"#),
        task(
            "part-open",
            r#"{"parentTaskId":"trials","startedBy":"finn"}"#,
        ),
        task("explain", r#"{"need":"review","startedBy":"finn"}"#),
        task("utc", r#"{"state":"done","startedBy":"finn"}"#),
        task("refunds", r#"{"startedBy":"maya"}"#),
    ];
    let who = names(&[("growth", "Growth"), ("builder", "Builder")]);
    let jobs = started_jobs(&tasks, "finn", &who, &HashSet::new(), NOW);
    let got: Vec<_> = jobs
        .iter()
        .map(|j| (j.title.as_str(), j.words.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("trials", "Growth · 1 of 2 done"),
            ("explain", "Builder · needs review · 6h"),
        ]
    );
}

#[test]
fn a_task_an_agent_made_in_your_own_conversation_is_yours() {
    let tasks = [
        task("round-3", r#"{"startedBy":"builder","threadId":"asked"}"#),
        task(
            "week-view",
            r#"{"parentTaskId":"round-3","startedBy":"builder","threadId":"asked"}"#,
        ),
        task("elsewhere", r#"{"startedBy":"builder","threadId":"other"}"#),
    ];
    let threads = rows(r#"[{"id":"asked","initiatorId":"finn"},{"id":"other","initiatorId":"x"}]"#);
    let asked = started_by(&threads, "finn");
    let jobs = started_jobs(&tasks, "finn", &Names::new(), &asked, NOW);
    let got: Vec<_> = jobs.iter().map(|j| j.title.as_str()).collect();
    assert_eq!(got, ["round-3"]);
}

#[test]
fn what_an_agent_does_now() {
    let idle = || Doing {
        paused: false,
        unwritten: false,
        running: None,
        asking: 0,
        next_run: None,
    };
    let say = |d: Doing| agent_stand(&d, NOW);
    let since = ago(0.2);
    let running = Some(Running {
        title: "Reminder email",
        since: &since,
        more: 0,
    });
    assert_eq!(
        say(Doing {
            paused: true,
            ..idle()
        }),
        "Paused. It takes no new work until you let it."
    );
    assert_eq!(
        say(Doing {
            unwritten: true,
            ..idle()
        }),
        "New. It has no instructions yet."
    );
    assert_eq!(
        say(Doing { running, ..idle() }),
        "Working on “Reminder email”, 12 min in."
    );
    assert_eq!(
        say(Doing {
            next_run: Some((
                "Support themes, weekly".into(),
                "Every Monday at 07:00".into()
            )),
            ..idle()
        }),
        "Idle. Its next run is “Support themes, weekly”, every Monday at 07:00."
    );
    assert_eq!(
        say(Doing {
            asking: 1,
            ..idle()
        }),
        "Idle. It waits for an answer."
    );
}

#[test]
fn the_move_here_button_and_its_refusal() {
    assert_eq!(runner_button(false, false), Some(RunnerButton::MoveHere));
    assert_eq!(runner_button(false, true), Some(RunnerButton::MovedAway));
    assert_eq!(runner_button(true, false), None);
    let problem = Some("Could not move Claude here. Try again.".to_owned());
    assert_eq!(move_here_problem(None, "Claude"), problem);
    assert_eq!(move_here_problem(Some(false), "Claude"), problem);
    assert_eq!(move_here_problem(Some(true), "Claude"), None);
}

#[test]
fn who_may_take_an_agent() {
    let mine = rows(r#"[{"id":"t-a","name":"Alpha"}]"#);
    let agent =
        |owner: &str, team: &str| value(&format!(r#"{{"ownerUserId":{owner},"teams":[{team}]}}"#));
    let (a, b) = (r#"{"id":"t-a"}"#, r#"{"id":"t-b"}"#);
    let may = |x: Value| viewer_may_take(&x, "viewer", &mine);
    assert!(may(agent(r#""viewer""#, a)));
    assert!(may(agent("null", a)));
    assert!(!may(agent("null", b)));
    assert!(!may(agent("null", "")));
    assert!(!may(agent(r#""other""#, a)));
}

#[test]
fn an_agents_box_says_who_it_works_for_and_who_runs_a_teams_agents() {
    let say = |owner, home| assignment(owner, home);
    let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    assert_eq!(
        say(Some(""), Some("Product")),
        pair("Agent · works for ", "Team Product")
    );
    assert_eq!(
        say(Some("Finn"), Some("Product")),
        pair("Agent · works for Finn", "Team Product")
    );
    assert_eq!(
        say(Some("Finn"), None),
        pair("Agent · works for Finn", "In no team yet")
    );
    assert_eq!(
        say(None, Some("Product")),
        pair("Agent · works for the Product team", "Team Product")
    );
    assert_eq!(
        say(None, None),
        pair(
            "Agent",
            "Not assigned to anyone. Assign it to a person or a team so it can run."
        )
    );
    let users = rows(r#"[{"id":"finn","name":"Finn"}]"#);
    assert_eq!(default_runner_name(Some("finn"), &users), Some("Finn"));
    assert_eq!(default_runner_name(Some("unknown"), &users), None);
    assert_eq!(default_runner_name(None, &users), None);
}

#[test]
fn a_bug_report_is_filled_in_with_the_version_and_system() {
    let url = report_problem_url("1.0.0-rc.7+alpha", "darwin");
    assert!(url.starts_with(
        "https://github.com/idle-builders/hyperidle/issues/new?title=Bug+report&body="
    ));
    assert!(url.contains("**Version**%3A+1.0.0-rc.7%2Balpha%0A**OS**%3A+darwin"));
    assert!(url.contains("Help+%E2%86%92+Open+Logs+Folder"));
    assert!(!url.contains("labels="));
}

fn workflow(id: &str, step: &str, rest: &str) -> Value {
    let step = with(
        value(&format!(
            r#"{{"id":"{id}-1","who":{{"type":"agent","agentId":"growth"}},"event":null,"filter":null,"schedule":null,"nextRunAt":null}}"#
        )),
        step,
    );
    let row = object([
        ("id", id.into()),
        ("name", id.into()),
        ("paused", false.into()),
        ("steps", array([step])),
    ]);
    with(row, rest)
}

#[test]
fn an_agent_starts_on_two_fixed_reasons_then_its_steps() {
    let flows = [
        workflow(
            "weekly-themes",
            r#"{"schedule":"0 7 * * 1"}"#,
            r#"{"name":"Support themes, weekly"}"#,
        ),
        workflow(
            "task-done",
            r#"{"event":"task.changed","filter":{"state":"done"}}"#,
            r#"{"name":"Post-task retro"}"#,
        ),
    ];
    let got = start_rows_for_agent("Growth", "growth", &flows);
    assert_eq!(got[0].what, "Someone mentions @Growth");
    assert_eq!(got[1].what, "A task is handed to it");
    assert!(got[0].fixed && got[1].fixed);
    assert_eq!(got[2].id.as_deref(), Some("weekly-themes"));
    assert_eq!(got[2].what, cron_words("0 7 * * 1"));
    assert_eq!(got[2].why, "it starts “Support themes, weekly”");
    assert_eq!(got[3].what, "A task is done");
    assert_eq!(start_rows_for_agent("Builder", "builder", &[]).len(), 2);
    let paused = [workflow("wf-1", "{}", r#"{"paused":true}"#)];
    assert!(start_rows_for_agent("Growth", "growth", &paused)[2].paused);
}

#[test]
fn a_step_says_when_it_starts() {
    let steps = rows(r#"[{"id":"s1"},{"id":"s2"}]"#);
    for (step, words) in [
        (r#"{"schedule":"0 9 * * 1"}"#, "Every Monday at 09:00"),
        (r#"{"event":null,"filter":null,"schedule":null}"#, ""),
        (
            r#"{"event":"task.changed","filter":{"step":"s1","state":"done"}}"#,
            "Step 1 is done",
        ),
        (
            r#"{"event":"task.changed","filter":{"step":"s2","state":"killed"}}"#,
            "Step 2 is stopped",
        ),
        (
            r#"{"event":"task.changed","filter":{"step":"s2"}}"#,
            "Step 2 changes",
        ),
    ] {
        assert_eq!(workflow_when(&value(step), &steps), words);
    }
}

#[test]
fn the_next_run_is_the_soonest_scheduled_step_of_a_running_workflow() {
    let soon = stamp(NOW + 60_000);
    let later = stamp(NOW + 3_600_000);
    let at = |time: &str, cron: &str| format!(r#"{{"schedule":"{cron}","nextRunAt":"{time}"}}"#);
    assert_eq!(next_run(&[], "growth", NOW), None);
    let broken = [workflow("Daily", &at("unreadable", "0 8 * * *"), "{}")];
    assert_eq!(
        next_run(&broken, "growth", NOW),
        Some(("Daily".into(), String::new()))
    );
    let event = [workflow("event-only", r#"{"event":"task.changed"}"#, "{}")];
    assert_eq!(next_run(&event, "growth", NOW), None);
    let paused = [workflow(
        "paused",
        &at(&soon, "0 7 * * 1"),
        r#"{"paused":true}"#,
    )];
    assert_eq!(next_run(&paused, "growth", NOW), None);
    let both = [
        workflow(
            "later",
            &at(&later, "0 7 * * 1"),
            r#"{"name":"Weekly review"}"#,
        ),
        workflow("soon", &at(&soon, "0 8 * * *"), r#"{"name":"Daily check"}"#),
    ];
    assert_eq!(
        next_run(&both, "growth", NOW),
        Some(("Daily check".into(), "in 1 minute".into()))
    );
}

#[test]
fn a_task_being_done_is_a_choice_of_its_own() {
    let (_, task) = EVENT_CHOICES[0];
    assert_eq!(
        (task[2].words, task[2].event, task[2].state),
        ("is done", "task.changed", Some("done"))
    );
    assert_eq!((task[0].state, task[1].state), (None, None));
}

#[test]
fn a_person_is_offered_no_state_and_nothing_they_have() {
    let words = |offered: Vec<(&str, Vec<Choice>)>| {
        offered
            .into_iter()
            .flat_map(|(about, does)| {
                does.into_iter()
                    .map(move |d| format!("{about} {}", d.words))
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(words(offered(true, &["A task is created"])).len(), 8);
    let person = words(offered(
        false,
        &["A task is created", "Someone joins the team"],
    ));
    assert_eq!(
        person,
        [
            "A task changes",
            "A thread starts",
            "A thread gets a message",
            "A document is created",
            "A document changes",
        ]
    );
}

// --- A workflow's steps. ---

fn step(id: &str, rest: &str) -> Value {
    let row = value(&format!(
        r#"{{"id":"{id}","who":{{"type":"program","program":"claude"}},"event":null,"filter":null,"schedule":null}}"#
    ));
    with(row, rest)
}

fn ship() -> [Value; 3] {
    let after = |step: &str, state: &str| {
        format!(r#""event":"task.changed","filter":{{"step":"{step}","state":"{state}"}}"#)
    };
    [
        step("build", &format!("{{{}}}", after("check", "killed"))),
        step(
            "check",
            &format!(
                r#"{{"who":{{"type":"program","program":"codex"}},{}}}"#,
                after("build", "done")
            ),
        ),
        step(
            "look",
            &format!(
                r#"{{"who":{{"type":"person","userId":"u-finn"}},{}}}"#,
                after("check", "done")
            ),
        ),
    ]
}

#[test]
fn a_loop_a_trigger_and_the_steps_in_one_line() {
    let ship = ship();
    let loops: Vec<_> = (0..3).map(|i| loop_words(&ship, i)).collect();
    assert_eq!(loops, ["", "Back to 1 when stopped", ""]);
    let starts: Vec<_> = ship.iter().map(|s| starts_words(s, &ship)).collect();
    assert_eq!(
        starts,
        [
            "When step 2 is stopped",
            "When step 1 is done",
            "When step 2 is done"
        ]
    );
    assert_eq!(starts_words(&step("x", "{}"), &ship), "By hand");
    assert_eq!(
        steps_line(
            &ship,
            &full_names(&rows(r#"[{"id":"u-finn","name":"Finn"}]"#))
        ),
        "Claude → Codex → Finn"
    );
}

#[test]
fn a_teams_workflow_row_says_how_it_starts() {
    let end = |steps: Vec<Value>, paused: bool| {
        let row = object([("paused", paused.into()), ("steps", Value::Array(steps))]);
        workflow_row(&row, &Names::new()).1
    };
    let timed = step("a", r#"{"schedule":"0 9 * * 1"}"#);
    let called = step("b", r#"{"event":"thread.created"}"#);
    assert_eq!(end(vec![timed.clone()], true), "Paused");
    assert_eq!(end(vec![timed.clone()], false), "Every Monday at 09:00 UTC");
    assert_eq!(end(vec![timed, called], false), "Multiple triggers");
    assert_eq!(end(ship().to_vec(), false), "By hand");
}

// --- A plugin's page. ---

fn days_ago(days: i64) -> String {
    stamp(NOW - days * 86_400_000)
}

fn part(kind: &str, id: &str, label: &str, rest: &str) -> Value {
    let row = value(&format!(
        r#"{{"kind":"{kind}","entityId":"{id}","label":"{label}","key":"{id}","slot":null,"agentId":null,"detachedAt":null,"detachedBy":null}}"#
    ));
    with(row, rest)
}

fn habits(rest: &str) -> Value {
    let skill = r#""slot":"skill""#;
    let contributions = array([
        part("agent", "fa", "Facilitation", "{}"),
        part(
            "workflow",
            "r1",
            "Every Friday at 16:00",
            r#"{"agentId":"fa"}"#,
        ),
        part("workflow", "r2", "A task finishes", r#"{"agentId":"fa"}"#),
        part(
            "document",
            "id",
            "Facilitation — identity",
            &format!(
                r#"{{"slot":"agent_file","agentId":"fa","detachedAt":"{}","detachedBy":"maya"}}"#,
                days_ago(14)
            ),
        ),
        part(
            "document",
            "s1",
            "Read how a task went",
            &format!("{{{skill}}}"),
        ),
        part(
            "document",
            "s2",
            "Propose a change",
            &format!(
                r#"{{{skill},"detachedAt":"{}","detachedBy":"me"}}"#,
                days_ago(6)
            ),
        ),
        part(
            "document",
            "p1",
            "Every Friday at 16:00",
            r#"{"slot":"prompt","agentId":"fa"}"#,
        ),
    ]);
    let row = value(&format!(
        r#"{{"id":"team-habits","name":"team-habits","version":"1.2.0","description":"Keeps notes.","state":"enabled","scope":{{"kind":"team","teamId":"t1"}},"source":{{"kind":"folder","address":"/plugins/team-habits","found":true}},"installedBy":"me","installedAt":"{}"}}"#,
        days_ago(98)
    ));
    let mut row = with(row, rest);
    let Value::Object(fields) = &mut row else {
        panic!("an object")
    };
    fields.insert("contributions".into(), contributions);
    row
}

fn plugin_page(listing: &Value) -> plugin::Page {
    let users = rows(
        r#"[{"id":"fa","name":"Facilitation","what":"Keeps how we work written down.","teams":[]},{"id":"maya","name":"Maya Chen","what":null,"teams":[]}]"#,
    );
    let team = Team {
        id: "t1".into(),
        name: "Product".into(),
    };
    plugin::page(listing, &users, "me", Some(&team), UTC)
}

#[test]
fn an_installed_plugin_lists_what_it_added_and_what_the_team_changed() {
    let page = plugin_page(&habits("{}"));
    assert_eq!(
        page.stand,
        "On. It added 1 agent, 2 skills and 2 reasons to start."
    );
    assert_eq!(
        page.agents,
        [plugin::Agent {
            id: Some("fa".into()),
            name: "Facilitation".into(),
            what: Some("Keeps how we work written down.".into()),
            comes: "Instructions, 2 skills and 2 reasons to start".into(),
        }]
    );
    let skills: Vec<_> = page.skills.iter().map(|s| s.what.as_str()).collect();
    assert_eq!(skills, ["Read how a task went", "Propose a change"]);
    assert_eq!(
        page.reasons,
        [
            Pair::new("Every Friday at 16:00", "Starts Facilitation"),
            Pair::new("A task finishes", "Starts Facilitation"),
        ]
    );
    let changed: Vec<_> = page
        .changed
        .iter()
        .map(|c| (c.key.as_str(), c.what.as_str(), c.why.as_str()))
        .collect();
    assert_eq!(
        changed,
        [
            (
                "id",
                "Facilitation's instructions",
                "Maya edited them 2 weeks ago"
            ),
            ("s2", "Propose a change", "You edited this skill last week"),
        ]
    );
}

#[test]
fn where_a_plugin_came_from_who_it_is_for_and_who_installed_it() {
    for (source, words) in [
        (
            r#""kind":"bundled","address":"roles","found":true"#,
            "Comes with HyperIdle",
        ),
        (
            r#""kind":"git","address":"https://github.com/northwind/notes","found":true"#,
            "From github.com/northwind/notes",
        ),
        (
            r#""kind":"folder","address":"/plugins/team-habits","found":true"#,
            "From the folder /plugins/team-habits",
        ),
        (
            r#""kind":"folder","address":"/plugins/team-habits","found":false"#,
            "From the folder /plugins/team-habits, no longer there",
        ),
        (
            r#""kind":"zip","address":"/downloads/notes.zip","found":true"#,
            "From the zip file notes.zip",
        ),
    ] {
        let listing = habits(&format!(r#"{{"source":{{{source}}}}}"#));
        assert_eq!(plugin_page(&listing).from, words);
    }
    for (by, who) in [("me", "you"), ("maya", "Maya")] {
        let page = plugin_page(&habits(&format!(r#"{{"installedBy":"{by}"}}"#)));
        assert_eq!(page.for_whom, "For the Product team");
        assert_eq!(page.installed, Some(format!("Installed 15 July by {who}")));
    }
}

#[test]
fn a_switched_off_plugin_pauses_its_agents() {
    let page = plugin_page(&habits(r#"{"state":"disabled"}"#));
    assert_eq!(page.stand, "Off. What it added is paused, not gone.");
    assert_eq!(
        [plugin::Stand::On, page.state, plugin::Stand::New].map(plugin::Stand::words),
        ["On", "Off", "Not installed"]
    );
    assert_eq!(page.agents[0].comes, "Paused with the plugin");
}

#[test]
fn a_plugin_not_installed_says_what_installing_adds() {
    let listing = value(
        r#"{"id":"demo-agents","name":"demo-agents","version":"1.0.0","description":"A team of agents.","state":"available","adds":[
        {"kind":"agent","slot":null,"label":"Ops","agent":null,"what":"Keeps deploys healthy."},
        {"kind":"document","slot":"agent_file","label":"Ops — identity","agent":"Ops","what":null},
        {"kind":"agent","slot":null,"label":"QA","agent":null,"what":null}]}"#,
    );
    let page = plugin_page(&listing);
    assert_eq!(page.stand, "Not installed. Installing adds 2 agents.");
    let agents: Vec<_> = page
        .agents
        .iter()
        .map(|a| (a.id.as_deref(), a.name.as_str(), a.comes.as_str()))
        .collect();
    assert_eq!(agents, [(None, "Ops", "Instructions"), (None, "QA", "")]);
    assert_eq!(page.from, "Comes with HyperIdle");
    assert_eq!(page.for_whom, "For the Product team");
    assert_eq!(page.installed, None);
}

#[test]
fn how_long_ago() {
    for (days, words) in [
        (0, "today"),
        (1, "yesterday"),
        (3, "3 days ago"),
        (6, "last week"),
        (14, "2 weeks ago"),
    ] {
        assert_eq!(
            plugin::ago_words(&days_ago(days), UTC).as_deref(),
            Some(words)
        );
    }
}

// --- What People.tsx says from data. ---

#[test]
fn a_teams_page_knows_who_runs_and_asks_and_which_plugins_it_lists() {
    let tasks = [
        task("Wire", r#"{"need":"input"}"#),
        task("Ship", r#"{"need":"stuck"}"#),
        task("Look", r#"{"need":"review"}"#),
        task("", r#"{"ownerAgentId":"other"}"#),
    ];
    assert_eq!(asking(&tasks, "builder"), 2);
    let sessions = rows(&format!(
        r#"[{{"agentId":"builder","taskId":"Wire","startedAt":"{}"}},{{"agentId":"builder","taskId":"","startedAt":null,"queuedAt":"{}"}}]"#,
        ago(1.),
        ago(2.)
    ));
    let (first, then) = (ago(1.), ago(2.));
    let running = running_of(&sessions, &tasks);
    assert_eq!(
        running["builder"],
        Running {
            title: "Wire",
            since: &first,
            more: 1
        }
    );
    let queued = running_of(&sessions[1..], &tasks);
    assert_eq!(
        queued["builder"],
        Running {
            title: "a conversation",
            since: &then,
            more: 0
        }
    );
    assert!(plugin::for_team(&habits("{}"), "t1"));
    assert!(!plugin::for_team(&habits("{}"), "t2"));
    assert!(plugin::for_team(&value(r#"{"state":"available"}"#), "t2"));
    let found = [habits("{}")];
    assert!(plugin_of("fa", &found).is_some());
    assert!(plugin_of("nobody", &found).is_none());
}

#[test]
fn a_pages_box_says_who_they_are_and_when_you_last_talked() {
    let users = rows(
        r#"[{"id":"me","name":"Sam Ray","kind":"human","teams":[{"id":"a","name":"Product"},{"id":"b","name":"Support"}],"createdAt":"2026-07-03T12:00:00.000Z","discipline":null},
        {"id":"bot","name":"Ops","kind":"ai","ownerUserId":"me","teams":[{"id":"a","name":"Product"}],"createdAt":"2026-07-03T12:00:00.000Z","discipline":"ops"}]"#,
    );
    assert_eq!(
        facts(&users[0], "me", &users, UTC),
        [
            "Person · you",
            "Teams Product and Support",
            "Here since 3 July"
        ]
    );
    assert_eq!(
        facts(&users[1], "me", &users, UTC),
        [
            "Agent · works for you",
            "Team Product",
            "Here since 3 July",
            "Discipline ops · gets the documents marked ops"
        ]
    );
    assert!(may_edit(&users[0], "me") && may_edit(&users[1], "me"));
    assert!(!may_edit(&users[0], "other") && !may_edit(&users[1], "other"));
    let threads = rows(&format!(
        r#"[{{"id":"group","hostKind":"team","members":["me","bot"]}},{{"id":"three","hostKind":"user","members":["me","bot","x"]}},{{"id":"two","hostKind":"agent","members":["bot","me"],"lastActiveAt":"{}"}}]"#,
        ago(3.)
    ));
    let direct = direct_thread(&threads, "me", "bot").unwrap();
    assert_eq!(string(direct, "id"), Some("two"));
    assert_eq!(
        last_talked(direct, UTC).as_deref(),
        Some("You last talked 3h")
    );
    assert_eq!(
        last_talked(&value(r#"{"lastActiveAt":"unreadable"}"#), UTC),
        None
    );
}

#[test]
fn notifications_and_follows_read_in_order() {
    let follows = rows(
        r#"[{"id":"1","event":"task.created","objectId":null},{"id":"2","event":"review.raised_for_me","objectId":null},
        {"id":"3","event":"document.created","objectId":null},{"id":"4","event":"mention.of_me","objectId":null},
        {"id":"5","event":"task.changed","objectId":"t"},{"id":"6","event":"task.changed","objectId":"u"},
        {"id":"7","event":"thread.message","objectId":"v"},{"id":"8","event":null,"objectId":null}]"#,
    );
    let told: Vec<_> = told_rows(&follows)
        .iter()
        .map(|f| reason_words(f))
        .collect();
    assert_eq!(
        told,
        [
            "A review is raised for me",
            "Someone mentions me",
            "A document is created",
            "A task is created"
        ]
    );
    assert_eq!(
        follow_words(&follows),
        "You follow 2 tasks and 1 conversation. You follow a task or a document from its own page."
    );
    assert_eq!(
        follow_words(&[]),
        "You follow a task or a document from its own page."
    );
}

#[test]
fn a_time_that_cannot_be_read_takes_its_words_with_it() {
    let users = rows(r#"[{"id":"me","name":"Sam"}]"#);
    let doc = value(r#"{"updatedBy":"me","updatedAt":"unreadable"}"#);
    assert_eq!(edited_words(Some(&doc), &users, "me", UTC), "you edited it");
    let doing = Doing {
        paused: false,
        unwritten: false,
        running: Some(Running {
            title: "Ship",
            since: "unreadable",
            more: 0,
        }),
        asking: 0,
        next_run: None,
    };
    assert_eq!(agent_stand(&doing, 0), "Working on “Ship”.");
    assert_eq!(since_words("unreadable", UTC), None);
}

#[test]
fn an_agents_instructions_skills_and_memory() {
    let users = rows(r#"[{"id":"me","name":"Sam"},{"id":"bot","name":"Ops"}]"#);
    let agent = value(r#"{"id":"bot","name":"Ops","kind":"ai","ownerUserId":"me"}"#);
    let doc = value(&format!(
        r#"{{"id":"d1","body":"Do it.","updatedBy":"me","updatedAt":"{}"}}"#,
        ago(0.)
    ));
    let documents = rows(
        r#"[{"id":"s","title":"Deploys","scopeId":"bot","slot":"skill","parentKind":null},
        {"id":"m","title":"Note","scopeId":"bot","slot":"ordinary","parentKind":null},
        {"id":"c","title":"Child","scopeId":"bot","slot":"ordinary","parentKind":"document"}]"#,
    );
    let own = Own {
        user: &agent,
        you: "me",
        users: &users,
        file: Some("d1"),
        file_doc: Some(&doc),
        loaded: true,
        documents: &documents,
    };
    assert!(!own.unwritten());
    assert_eq!(first_names(&users)["bot"], "Ops");
    let got: Vec<_> = own
        .rows(UTC)
        .into_iter()
        .map(|r| {
            let href = r.href.map(|h| h.to_string()).unwrap_or_default();
            (r.pair.what, r.pair.why, href)
        })
        .collect();
    let row = |a: &str, b: &str, c: &str| (a.to_owned(), b.to_owned(), c.to_owned());
    assert_eq!(
        got,
        [
            row(
                "Instructions",
                "Who Ops is and how it works · you edited it just now",
                "/knowledge/d1"
            ),
            row("Skill · Deploys", "", "/knowledge/s"),
            row("Memory · 1 note", "Only you and Ops can read these", ""),
        ]
    );
    let blank = value(r#"{"id":"d1","body":"  "}"#);
    let empty = Own {
        file_doc: Some(&blank),
        documents: &[],
        ..own
    };
    assert!(empty.unwritten());
    assert_eq!(empty.rows(UTC)[0].pair.why, "Not written yet");
    assert_eq!(
        empty.rows(UTC)[0].href.as_ref().unwrap().to_string(),
        "/knowledge/d1?edit"
    );
    let person = value(r#"{"id":"other","name":"Maya Chen","kind":"human"}"#);
    let about = Own {
        user: &person,
        file_doc: Some(&doc),
        ..empty
    };
    assert_eq!(
        about.rows(UTC)[0].pair,
        Pair::new(
            "About Maya",
            "What agents should know when they work with them"
        )
    );
}

#[test]
fn a_shared_workspace_is_named_by_its_server() {
    let at = |base: &str| {
        lives(&crate::local::Endpoint::Joined {
            base: base.into(),
            person: "p".into(),
        })
    };
    assert_eq!(
        at("https://team.example.org:8443"),
        Pair::new(
            "Lives on a shared server",
            "team.example.org:8443 · everyone sees the same work"
        )
    );
    let here = Pair::new(
        "Lives on this computer",
        "only the people on it see this work",
    );
    for base in [
        "http://127.0.0.1:3001",
        "https://localhost",
        "http://[::1]:8080",
    ] {
        assert_eq!(at(base), here, "{base}");
    }
    for (base, host) in [
        ("https://team.example.org:443", "team.example.org"),
        ("https://[2001:db8::1]:8443", "[2001:db8::1]:8443"),
    ] {
        assert_eq!(
            at(base),
            Pair::new(
                "Lives on a shared server",
                format!("{host} · everyone sees the same work")
            )
        );
    }
    assert_eq!(lives(&crate::local::Endpoint::Local(3001)), here);
}
