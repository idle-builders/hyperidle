use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use tokio_postgres::{Client, Error};

const MAX_TASK_DEPTH: i32 = 32;

pub async fn open(db: &Client, actor: &str, id: &str) -> Result<Option<Value>, Error> {
    let scope = db
        .query(
            "WITH RECURSIVE
         subtree(id, depth) AS (
             SELECT id, 0 FROM tasks WHERE id = $1
             UNION ALL
             SELECT t.id, s.depth + 1 FROM tasks t
             JOIN subtree s ON t.parent_task_id = s.id
             WHERE s.depth < $2 AND t.id <> $1
         ),
         ancestors(id, parent_task_id, depth, visited) AS (
             SELECT id, parent_task_id, 0, ARRAY[id] FROM tasks WHERE id = $1
             UNION ALL
             SELECT t.id, t.parent_task_id, a.depth + 1, array_append(a.visited, t.id)
             FROM tasks t JOIN ancestors a ON t.id = a.parent_task_id
             WHERE a.depth < $2 AND NOT (t.id = ANY(a.visited))
         )
         SELECT s.id, s.depth, true AS in_subtree,
                EXISTS(SELECT 1 FROM tasks t JOIN users u ON u.id=t.owner_agent_id
                       WHERE s.depth=0 AND t.id=s.id AND u.run AND u.status<>'retired') AS active_run_owner
         FROM subtree s
         UNION ALL
         SELECT id, depth, false, false FROM ancestors WHERE depth > 0
         ORDER BY depth DESC",
            &[&id, &MAX_TASK_DEPTH],
        )
        .await?;
    if scope.is_empty() {
        return Ok(None);
    }

    let mut ids = HashSet::new();
    let mut subtree_ids = HashSet::new();
    let mut ancestor_ids = Vec::new();
    for row in &scope {
        let task_id: &str = row.try_get("id")?;
        ids.insert(task_id);
        if row.try_get("in_subtree")? {
            subtree_ids.insert(task_id);
        } else {
            ancestor_ids.push(task_id);
        }
    }
    let mut tasks = crate::task_rows::rows(db, &json!({"ids": ids})).await?;
    if !tasks.iter().any(|task| task["id"].as_str() == Some(id)) {
        return Ok(None);
    }
    crate::task_search::annotate(db, actor, &mut tasks).await?;

    let by_id: HashMap<_, _> = tasks
        .iter()
        .filter_map(|task| Some((task["id"].as_str()?, task)))
        .collect();
    let ancestors = ancestor_ids
        .into_iter()
        .filter_map(|id| by_id.get(id).map(|task| (*task).clone()))
        .collect();
    let subtree = tasks
        .into_iter()
        .filter(|task| {
            task["id"]
                .as_str()
                .is_some_and(|id| subtree_ids.contains(id))
        })
        .collect();

    let attachments = db
        .query(
            "SELECT id FROM documents WHERE parent_kind = 'task' AND parent_id = $1
         ORDER BY position, title LIMIT 200",
            &[&id],
        )
        .await?
        .into_iter()
        .map(|row| row.try_get(0))
        .collect::<Result<_, _>>()?;

    let mut view = assemble(id, subtree, ancestors, attachments);
    if let Some(v) = &mut view
        && scope
            .iter()
            .any(|row| row.get::<_, bool>("active_run_owner"))
    {
        v["activeRunOwner"] = json!(true);
    }
    Ok(view)
}

fn assemble(
    id: &str,
    mut subtree: Vec<Value>,
    ancestors: Vec<Value>,
    attachments: Vec<String>,
) -> Option<Value> {
    let root_index = subtree
        .iter()
        .position(|task| task["id"].as_str() == Some(id))?;
    let tokens_actual_rollup = sum_tokens_actual(&subtree);
    let root = subtree.remove(root_index);
    let mut by_parent: HashMap<String, Vec<Value>> = HashMap::new();
    for task in subtree {
        if let Some(parent) = task["parentTaskId"].as_str() {
            by_parent.entry(parent.to_owned()).or_default().push(task);
        }
    }
    let (children, open_below) = build_children(&mut by_parent, id, MAX_TASK_DEPTH);
    Some(json!({
        "threadId": root["threadId"],
        "task": root,
        "ancestors": ancestors,
        "children": children,
        "openBelow": open_below.json(),
        "tokensActualRollup": tokens_actual_rollup,
        "attachments": attachments,
    }))
}

#[derive(Default)]
struct OpenBelow {
    input: usize,
    review: usize,
}

impl OpenBelow {
    fn json(&self) -> Value {
        json!({"input": self.input, "review": self.review})
    }
}

fn build_children(
    by_parent: &mut HashMap<String, Vec<Value>>,
    parent: &str,
    remaining: i32,
) -> (Vec<Value>, OpenBelow) {
    let mut below = OpenBelow::default();
    let mut children = Vec::new();
    if remaining > 0 {
        for mut task in by_parent.remove(parent).into_iter().flatten() {
            let id = task["id"].as_str().expect("projected task ID");
            let (descendants, descendant_needs) = build_children(by_parent, id, remaining - 1);
            below.input += descendant_needs.input + usize::from(task["need"] == "input");
            below.review += descendant_needs.review + usize::from(task["need"] == "review");
            task["children"] = Value::Array(descendants);
            task["openBelow"] = descendant_needs.json();
            children.push(task);
        }
    }
    (children, below)
}

fn object_values(value: &Value) -> Box<dyn Iterator<Item = &Value> + '_> {
    match value {
        Value::Array(items) => Box::new(items.iter()),
        Value::Object(fields) => Box::new(fields.values()),
        _ => Box::new(std::iter::empty()),
    }
}

fn sum_tokens_actual(tasks: &[Value]) -> Value {
    let mut total = None;
    for task in tasks {
        let Some(parsed) = task["tokensActualJson"]
            .as_str()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        else {
            continue;
        };
        for value in object_values(&parsed["byTier"]).flat_map(object_values) {
            if let Some(number) = value.as_f64() {
                *total.get_or_insert(0.0) += number;
            }
        }
    }
    match total {
        Some(n)
            if n.is_finite() && n.fract() == 0.0 && n >= i64::MIN as f64 && n < i64::MAX as f64 =>
        {
            json!(n as i64)
        }
        Some(n) => serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number),
        None => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, parent: Option<&str>, need: Option<&str>, tokens: &str) -> Value {
        json!({
            "id": id, "parentTaskId": parent, "threadId": format!("thread-{id}"),
            "need": need, "tokensActualJson": tokens,
        })
    }

    #[test]
    fn assembles_ordered_children_and_counts_needs_below_each_node() {
        let root = task(
            "root",
            Some("parent"),
            Some("review"),
            r#"{"byTier":{"high":{"input":5}}}"#,
        );
        let grandparent = task("grandparent", None, None, "");
        let parent = task(
            "parent",
            Some("grandparent"),
            Some("input"),
            r#"{"byTier":{"high":{"out":100}}}"#,
        );
        let view = assemble(
            "root",
            vec![
                task(
                    "leaf",
                    Some("second"),
                    Some("input"),
                    r#"{"byTier":[[2,"3",null]]}"#,
                ),
                task("second", Some("root"), Some("review"), "{bad"),
                root.clone(),
                task(
                    "first",
                    Some("root"),
                    None,
                    r#"{"byTier":{"low":{"output":3,"other":false}}}"#,
                ),
            ],
            vec![grandparent.clone(), parent.clone()],
            vec!["doc".into()],
        )
        .unwrap();

        assert_eq!(view["task"], root);
        assert_eq!(view["ancestors"], json!([grandparent, parent]));
        assert_eq!(view["children"][0]["id"], "second");
        assert_eq!(view["children"][1]["id"], "first");
        assert_eq!(view["children"][0]["children"][0]["id"], "leaf");
        assert_eq!(
            view["children"][0]["openBelow"],
            json!({"input":1,"review":0})
        );
        assert_eq!(view["children"][1]["children"], json!([]));
        assert_eq!(view["openBelow"], json!({"input":1,"review":1}));
        assert_eq!(view["tokensActualRollup"], json!(10));
        assert_eq!(view["threadId"], "thread-root");
        assert_eq!(view["attachments"], json!(["doc"]));
    }

    #[test]
    fn skips_cycle_back_to_root_and_distinguishes_zero_from_missing_tokens() {
        let root = task("root", Some("child"), None, "");
        let child = task(
            "child",
            Some("root"),
            None,
            r#"{"byTier":{"low":{"input":0}}}"#,
        );
        let view = assemble("root", vec![root.clone(), child], vec![], vec![]).unwrap();
        assert_eq!(view["children"][0]["children"], json!([]));
        assert_eq!(view["tokensActualRollup"], json!(0));
        let lone = assemble("root", vec![root], vec![], vec![]).unwrap();
        assert_eq!(lone["tokensActualRollup"], Value::Null);
        assert_eq!(lone["openBelow"], json!({"input":0,"review":0}));
        assert!(assemble("missing", vec![], vec![], vec![]).is_none());
    }

    #[test]
    fn formats_token_rollup_integers_fractions_and_invalid_shapes() {
        let cases = [
            (r#"{"in":9}"#, Value::Null),
            (r#"{"byTier":{"fast":9}}"#, Value::Null),
            (r#"{"byTier":{"fast":{"in":-0.0}}}"#, json!(0)),
            (r#"{"byTier":{"fast":{"in":2.5,"out":2.5}}}"#, json!(5)),
            (r#"{"byTier":{"fast":{"in":2.5,"out":3}}}"#, json!(5.5)),
            (
                r#"{"byTier":{"fast":{"in":1e308,"out":1e308}}}"#,
                Value::Null,
            ),
        ];
        for (raw, want) in cases {
            let view = assemble("r", vec![task("r", None, None, raw)], vec![], vec![]).unwrap();
            assert_eq!(view["tokensActualRollup"], want, "{raw}");
        }
    }

    #[test]
    fn limits_tree_to_32_edges() {
        let subtree = (0..=33)
            .map(|depth| {
                let id = depth.to_string();
                let parent = (depth > 0).then(|| (depth - 1).to_string());
                task(&id, parent.as_deref(), Some("input"), "")
            })
            .collect();
        let view = assemble("0", subtree, vec![], vec![]).unwrap();
        assert_eq!(view["openBelow"], json!({"input":32,"review":0}));
    }
}
