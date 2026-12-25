use super::*;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Meta {
    pub(super) archived: bool,
    position: i64,
    at: String,
    pub(super) fresh: bool,
    pub(super) child: bool,
}

impl Meta {
    #[cfg(test)]
    pub(super) fn for_test(archived: bool) -> Self {
        Self {
            archived,
            ..Default::default()
        }
    }
    pub(super) fn parse(v: &Value) -> Option<Self> {
        Some(Self {
            archived: match v.get("archivedAt") {
                None | Some(Value::Null) => false,
                Some(Value::String(s)) => non_empty(s).map(|_| true)?,
                _ => return None,
            },
            position: v.get("position").map_or(Some(0), Value::as_i64)?,
            at: nullable_text(v, "updatedAt")?.unwrap_or_default(),
            child: nullable_id(v, "parentTaskId")?.is_some(),
            fresh: false,
        })
    }
}

#[derive(Default)]
pub(super) struct Order {
    pub custom: bool,
    pub expanded: bool,
    pub(super) limit: usize,
    pub(super) uncertain: bool,
    pub(super) loaded_query: String,
    pub(super) restore_focus: Option<String>,
}

impl Order {
    pub(super) fn filtered(&self) -> bool {
        !self.loaded_query.is_empty()
    }
}

fn rank(t: &TaskSummary) -> u8 {
    if t.order.fresh {
        0
    } else if t.paused.is_none()
        && (t.need.is_some() || matches!(t.state, TaskState::Blocked | TaskState::Review))
    {
        1
    } else if t.paused.is_none() && t.state == TaskState::Done {
        3
    } else {
        2
    }
}

pub(super) fn sorted(p: &Panel) -> Vec<&TaskSummary> {
    let mut rows: Vec<_> = p
        .rows
        .iter()
        .filter(|t| p.order.filtered() || (!t.order.child && t.state != TaskState::Killed))
        .collect();
    rows.sort_by(|a, b| {
        a.order.archived.cmp(&b.order.archived).then_with(|| {
            if p.order.custom {
                let ord = if a.order.archived {
                    std::cmp::Ordering::Equal
                } else {
                    a.order.position.cmp(&b.order.position)
                };
                ord.then_with(|| b.order.at.cmp(&a.order.at))
            } else {
                rank(a).cmp(&rank(b))
            }
        })
    });
    rows
}

pub(super) fn reveal(p: &mut Panel, id: &str) -> bool {
    let rows = sorted(p);
    let Some(task) = rows.iter().find(|t| t.id == id) else {
        return false;
    };
    if task.order.archived && !p.order.custom {
        let idx = rows
            .iter()
            .filter(|t| t.order.archived)
            .position(|t| t.id == id);
        p.order.expanded = true;
        p.order.limit = p.order.limit.max((idx.unwrap_or(0) / 20 + 1) * 20);
    }
    true
}

pub(super) fn restore_focus(p: &mut Panel, tx: &mut Tx) {
    let Some(key) = p.order.restore_focus.take() else {
        return;
    };
    let ok = match key.strip_prefix("work-task-") {
        Some(id) => reveal(p, id),
        None => {
            key == "work-archived" && !p.order.custom && sorted(p).iter().any(|t| t.order.archived)
        }
    };
    if ok {
        tx.focus(key.clone(), false);
        tx.scroll_into_view(key);
    }
}

fn changes(rows: &[&TaskSummary], from: usize, to: usize) -> Option<Vec<(String, i64)>> {
    if from == to || from >= rows.len() || to >= rows.len() {
        return Some(Vec::new());
    }
    let mut next = rows.to_vec();
    let moved = next.remove(from);
    next.insert(to, moved);
    let (mut prev, mut out) = (-1i64, Vec::new());
    for (i, t) in next.iter().enumerate() {
        prev = prev.checked_add(1)?.max(rows[i].order.position);
        if prev != t.order.position {
            out.push((t.id.clone(), prev));
        }
    }
    Some(out)
}

struct Write(Vec<Value>);
impl Request for Write {
    type Output = Output;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<Output> {
        for body in self.0 {
            match action(client, &session.link, "edit_task", body) {
                Ok(_) => {}
                Err(ApiError::Access) => return Ok(Output::AccessDenied),
                Err(_) => {
                    return Err("Task update incomplete or unknown. Refresh before editing again.");
                }
            }
        }
        Ok(Output::Written)
    }
}

impl State {
    pub(super) fn write_work(&mut self, bodies: Vec<Value>) {
        if self.navigation.destination != Destination::Work {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return;
        }
        let p = &mut self.navigation.work;
        if bodies.is_empty()
            || p.selected.is_some()
            || p.pending.is_some()
            || p.order.uncertain
            || p.query.preedit().is_some()
        {
            return;
        }
        p.notice = None;
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            p.pending = navigation::dispatch(commands, session, Write(bodies));
        }
        if p.pending.is_some() {
            p.order.uncertain = true;
        } else {
            p.notice = Some(UNAVAILABLE);
        }
    }

    pub(super) fn move_work(&mut self, id: &str, down: bool) {
        let p = &self.navigation.work;
        if !p.order.custom || p.capped || p.order.filtered() {
            return;
        }
        let rows: Vec<_> = sorted(p)
            .into_iter()
            .filter(|t| !t.order.archived)
            .collect();
        let Some(from) = rows.iter().position(|t| t.id == id) else {
            return;
        };
        let to = if down {
            from.checked_add(1).filter(|i| *i < rows.len())
        } else {
            from.checked_sub(1)
        };
        let Some(edits) = to
            .and_then(|to| changes(&rows, from, to))
            .filter(|e| !e.is_empty())
        else {
            return;
        };
        self.navigation.work.order.restore_focus = Some(format!("work-task-{id}"));
        let bodies = edits
            .into_iter()
            .map(|(id, pos)| object([("id", id.into()), ("position", pos.into())]))
            .collect();
        self.write_work(bodies);
    }

    pub(super) fn archive_work(&mut self, id: &str, archived: bool) {
        let ok = self.navigation.work.rows.iter().any(|t| {
            t.id == id
                && !t.order.child
                && if archived {
                    t.state == TaskState::Done && !t.order.archived
                } else {
                    t.order.archived
                }
        });
        if !ok {
            return;
        }
        let focus = if archived {
            "work-archived".into()
        } else {
            format!("work-task-{id}")
        };
        self.navigation.work.order.restore_focus = Some(focus);
        self.write_work(vec![object([
            ("id", id.into()),
            ("archived", archived.into()),
        ])]);
    }
}

pub(super) fn controls(p: &Panel) -> El {
    let mut bar = row().gap(6.);
    for (key, label, custom) in [
        ("work-inbox", "Inbox", false),
        ("work-order", "My order", true),
    ] {
        let on = p.order.custom == custom;
        bar = bar.child(
            filter_button(key.into(), label, on)
                .press_on_return()
                .on_press(move |s: &mut State, _: &mut Tx| {
                    if s.navigation.work.query.preedit().is_none() {
                        s.navigation.work.order.custom = custom;
                    }
                }),
        );
    }
    bar
}

fn archived_row(task: &TaskSummary, writable: bool) -> El {
    let line = col().gap(4.).child(task_button(
        "work-task",
        task,
        true,
        Some("Archived".into()),
    ));
    if !(writable && !task.order.child) {
        return line;
    }
    let id = task.id.clone();
    line.child(
        button(format!("work-unarchive-{id}"), "Unarchive")
            .label(format!("Unarchive {}", task.title))
            .press_on_return()
            .on_press(move |s: &mut State, _: &mut Tx| s.archive_work(&id, false)),
    )
}

pub(super) fn list(p: &Panel, mut body: El) -> El {
    let (open, archived): (Vec<_>, Vec<_>) = sorted(p).into_iter().partition(|t| !t.order.archived);
    let writable = p.pending.is_none() && !p.order.uncertain;
    let reorderable = writable && p.order.custom && !p.capped && !p.order.filtered();
    if open.is_empty() && archived.is_empty() {
        return if !p.capped && p.pending.is_none() && p.notice.is_none() {
            body.child(muted("No work found"))
        } else {
            body
        };
    }
    if p.order.custom && !open.is_empty() && (p.capped || p.order.filtered()) {
        let note = if p.order.filtered() {
            "Clear search to reorder."
        } else {
            "Narrow to a team under 100 tasks to reorder."
        };
        body = body.child(muted(note).key("work-reorder-notice"));
    }
    for (i, task) in open.iter().enumerate() {
        let line = col()
            .gap(4.)
            .child(task_button("work-task", task, true, None));
        let (mut acts, mut any) = (row().gap(6.), false);
        if reorderable {
            for (label, down, ok) in [("Up", false, i > 0), ("Down", true, i + 1 < open.len())] {
                if ok {
                    let id = task.id.clone();
                    let a11y = format!("Move {} {}", task.title, label.to_lowercase());
                    acts = acts.child(
                        button(format!("work-{label}-{id}"), label)
                            .label(a11y)
                            .press_on_return()
                            .on_press(move |s: &mut State, _: &mut Tx| s.move_work(&id, down)),
                    );
                    any = true;
                }
            }
        }
        if !p.order.custom && writable && !task.order.child && task.state == TaskState::Done {
            let id = task.id.clone();
            acts = acts.child(
                button(format!("work-archive-{id}"), "Archive")
                    .label(format!("Archive {}", task.title))
                    .press_on_return()
                    .on_press(move |s: &mut State, _: &mut Tx| s.archive_work(&id, true)),
            );
            any = true;
        }
        body = body.child(if any { line.child(acts) } else { line });
    }
    if open.is_empty() && !p.order.custom {
        body = body.child(muted("All caught up."));
    }
    if archived.is_empty() {
        return body;
    }
    if p.order.custom {
        return archived
            .into_iter()
            .fold(body, |b, t| b.child(archived_row(t, writable)));
    }
    let total = archived.len();
    let label = if p.order.expanded {
        format!("Hide archived ({total})")
    } else {
        format!("Archived ({total})")
    };
    body = body.child(button("work-archived", &label).press_on_return().on_press(
        |s: &mut State, _: &mut Tx| {
            if s.navigation.work.query.preedit().is_none() {
                s.navigation.work.order.expanded = !s.navigation.work.order.expanded;
            }
        },
    ));
    if !p.order.expanded {
        return body;
    }
    let limit = p.order.limit.max(20);
    body = archived
        .iter()
        .take(limit)
        .fold(body, |b, t| b.child(archived_row(t, writable)));
    if total > limit {
        let more = format!("Show more ({} left)", total - limit);
        body = body.child(
            button("work-archived-more", &more)
                .press_on_return()
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    if s.navigation.work.query.preedit().is_none() {
                        let o = &mut s.navigation.work.order;
                        o.limit = o.limit.max(20).saturating_add(20);
                        if o.limit >= total {
                            tx.focus("work-archived", false);
                        }
                    }
                }),
        );
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, pos: i64, state: TaskState, archived: bool) -> TaskSummary {
        let mut order = Meta::default();
        (order.position, order.archived) = (pos, archived);
        TaskSummary {
            id: id.into(),
            title: id.into(),
            team_id: "t".into(),
            state,
            paused: None,
            need: None,
            owner_id: None,
            order,
        }
    }

    #[test]
    fn visible_positions_keep_slots_and_break_ties() {
        let a = task("a", 10, TaskState::Accepted, false);
        let b = task("b", 10, TaskState::Accepted, false);
        let c = task("c", 30, TaskState::Accepted, false);
        assert_eq!(changes(&[&a, &b, &c], 0, 1).unwrap(), [("a".into(), 11)]);
        assert_eq!(
            changes(&[&a, &c], 0, 1).unwrap(),
            [("c".into(), 10), ("a".into(), 30)]
        );
    }

    #[test]
    fn inbox_priority_custom_order_and_meta_validation() {
        assert!(Meta::parse(&json(r#"{"archivedAt":"   "}"#).unwrap()).is_none());
        let mut p = Panel::default();
        let mut need = task("need", 20, TaskState::Accepted, false);
        let mut fresh = task("fresh", 30, TaskState::Accepted, false);
        (need.need, fresh.order.fresh) = (Some(Need::Input), true);
        p.rows = vec![
            task("plain", 10, TaskState::Accepted, false),
            task("done", 5, TaskState::Done, false),
            task("old", 0, TaskState::Done, true),
            need,
            task("blocked", 25, TaskState::Blocked, false),
            task("review", 35, TaskState::Review, false),
            fresh,
        ];
        let ids: Vec<_> = sorted(&p).iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            ids,
            ["fresh", "need", "blocked", "review", "plain", "done", "old"]
        );
        p.order.custom = true;
        let ids: Vec<_> = sorted(&p).iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            ids,
            ["done", "plain", "need", "blocked", "fresh", "review", "old"]
        );
    }
}
