//! Shared strict JSON validation for server actions.
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub(crate) enum Rule {
    String,
    Nonempty,
    Nullable(&'static Rule),
    TextLimit(usize, bool),
    Boolean,
    Enum(&'static [&'static str]),
    Object(&'static [Field], bool),
    Array(&'static Rule, bool),
    Integer { min: i64, max: Option<i64> },
    Positive,
}

use Rule::*;

pub(crate) struct Field(pub &'static str, pub Rule, pub bool);

fn invalid_type(expected: &str, input: Option<&Value>, path: &[Value]) -> Value {
    let received = match input {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    };
    json!({
        "expected": expected, "code": "invalid_type", "path": path,
        "message": format!("Invalid input: expected {expected}, received {received}")
    })
}

pub(crate) fn validate(
    rule: Rule,
    input: Option<&Value>,
    path: &mut Vec<Value>,
    issues: &mut Vec<Value>,
) {
    match rule {
        Nullable(inner) => {
            if !input.is_some_and(Value::is_null) {
                validate(*inner, input, path, issues)
            }
        }
        TextLimit(max, nonempty) => {
            validate(
                if nonempty { Nonempty } else { String },
                input,
                path,
                issues,
            );
            if input
                .and_then(Value::as_str)
                .is_some_and(|s| s.chars().count() > max)
            {
                issues.push(json!({"origin":"string","code":"too_big","maximum":max,"inclusive":true,"path":path,"message":format!("Too big: expected string to have <={max} characters")}));
            }
        }
        String | Nonempty => match input.and_then(Value::as_str) {
            None => issues.push(invalid_type("string", input, path)),
            Some("") if matches!(rule, Nonempty) => issues.push(json!({
                "origin": "string", "code": "too_small", "minimum": 1, "inclusive": true,
                "path": path, "message": "Too small: expected string to have >=1 characters"
            })),
            _ => {}
        },
        Boolean => {
            if input.and_then(Value::as_bool).is_none() {
                issues.push(invalid_type("boolean", input, path));
            }
        }
        Enum(values) => {
            if !input
                .and_then(Value::as_str)
                .is_some_and(|value| values.contains(&value))
            {
                let options = values
                    .iter()
                    .map(|value| format!("{value:?}"))
                    .collect::<Vec<_>>()
                    .join("|");
                issues.push(json!({
                    "code": "invalid_value", "values": values, "path": path,
                    "message": format!("Invalid option: expected one of {options}")
                }));
            }
        }
        Object(fields, strict) => {
            let Some(object) = input.and_then(Value::as_object) else {
                issues.push(invalid_type("object", input, path));
                return;
            };
            for &Field(key, rule, required) in fields {
                let value = object.get(key);
                if required || value.is_some() {
                    path.push(json!(key));
                    validate(rule, value, path, issues);
                    path.pop();
                }
            }
            if !strict {
                return;
            }
            let mut keys: Vec<_> = object
                .keys()
                .filter(|key| !fields.iter().any(|field| field.0 == key.as_str()))
                .collect();
            // JavaScript enumerates array-index keys first, in numeric order.
            keys.sort_by_key(|key| {
                key.parse::<u32>()
                    .ok()
                    .filter(|index| index.to_string() == **key)
                    .unwrap_or(u32::MAX)
            });
            if !keys.is_empty() {
                let names = keys
                    .iter()
                    .map(|key| format!("\"{key}\""))
                    .collect::<Vec<_>>()
                    .join(", ");
                let suffix = if keys.len() == 1 { "" } else { "s" };
                issues.push(json!({
                    "code": "unrecognized_keys", "keys": keys, "path": path,
                    "message": format!("Unrecognized key{suffix}: {names}")
                }));
            }
        }
        Array(item, nonempty) => {
            let Some(array) = input.and_then(Value::as_array) else {
                issues.push(invalid_type("array", input, path));
                return;
            };
            for (index, value) in array.iter().enumerate() {
                path.push(json!(index));
                validate(*item, Some(value), path, issues);
                path.pop();
            }
            if nonempty && array.is_empty() {
                issues.push(json!({
                    "origin": "array", "code": "too_small", "minimum": 1, "inclusive": true,
                    "path": path, "message": "Too small: expected array to have >=1 items"
                }));
            }
        }
        Integer { min, max } => validate_integer(input, min, true, max, path, issues),
        Positive => validate_integer(input, 0, false, None, path, issues),
    }
}

fn validate_integer(
    input: Option<&Value>,
    min: i64,
    min_inclusive: bool,
    max: Option<i64>,
    path: &[Value],
    issues: &mut Vec<Value>,
) {
    const SAFE_MAX: i64 = 9_007_199_254_740_991;
    let Some(number) = input.and_then(Value::as_f64) else {
        issues.push(invalid_type("number", input, path));
        return;
    };
    if number.fract() != 0.0 {
        let mut issue = invalid_type("int", input, path);
        issue["format"] = json!("safeint");
        issues.push(issue);
        return;
    }

    for (minimum, bound, inclusive, origin) in [
        (true, Some(-SAFE_MAX), true, "int"),
        (false, Some(SAFE_MAX), true, "int"),
        (true, Some(min), min_inclusive, "number"),
        (false, max, true, "number"),
    ] {
        let Some(bound) = bound else { continue };
        let (size, key, comparison, failed) = if minimum {
            (
                "small",
                "minimum",
                if inclusive { ">=" } else { ">" },
                if inclusive {
                    number < bound as f64
                } else {
                    number <= bound as f64
                },
            )
        } else {
            ("big", "maximum", "<=", number > bound as f64)
        };
        if failed {
            let mut issue = json!({
                "origin": origin, "code": format!("too_{size}"), "inclusive": inclusive,
                "path": path, "message": format!("Too {size}: expected {origin} to be {comparison}{bound}")
            });
            issue[key] = json!(bound);
            if origin == "int" {
                issue["note"] = json!("Integers must be within the safe integer range.");
            }
            issues.push(issue);
        }
    }
}

pub fn by_id(input: Value) -> Result<Value, Vec<Value>> {
    let mut issues = vec![];
    validate(
        Object(&[Field("id", Nonempty, true)], true),
        Some(&input),
        &mut vec![],
        &mut issues,
    );
    if issues.is_empty() {
        Ok(input)
    } else {
        Err(issues)
    }
}
