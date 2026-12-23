//! Shared strict JSON validation for server actions.
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub(crate) enum Rule {
    String,
    Nonempty,
    Nullable(&'static Rule),
    TextLimit(usize, bool),
    Boolean,
    True,
    Enum(&'static [&'static str]),
    Object(&'static [Field], bool),
    Array(&'static Rule, bool),
    Integer { min: i64, max: Option<i64> },
    ClientKey,
    Positive,
    Fraction,
    List(&'static Rule, usize, usize),
    Discriminated(&'static str, &'static [(&'static str, Rule)]),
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
        True => if input != Some(&Value::Bool(true)){issues.push(json!({"code":"invalid_value","values":[true],"path":path,"message":"Invalid input: expected true"}))},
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
        ClientKey => {
        let Some(key)=input.and_then(Value::as_str) else{issues.push(invalid_type("string",input,path));return};
        if key.chars().count()<8{issues.push(json!({"origin":"string","code":"too_small","minimum":8,"inclusive":true,"path":path,"message":"Too small: expected string to have >=8 characters"}))}
        validate(TextLimit(128,false),input,path,issues);
        if key.is_empty()||!key.bytes().all(|b|b.is_ascii_alphanumeric()||b"_-:.".contains(&b)){
        let pattern=r"/^[A-Za-z0-9_\-:.]+$/";
        issues.push(json!({"origin":"string","code":"invalid_format","format":"regex","pattern":pattern,"path":path,"message":format!("Invalid string: must match pattern {pattern}")}))
        }
        }
        Fraction => match input.and_then(Value::as_f64){
         None=>issues.push(invalid_type("number",input,path)),
         Some(n) if n<0.0=>issues.push(json!({"origin":"number","code":"too_small","minimum":0,"inclusive":true,"path":path,"message":"Too small: expected number to be >=0"})),
         Some(n) if n>1.0=>issues.push(json!({"origin":"number","code":"too_big","maximum":1,"inclusive":true,"path":path,"message":"Too big: expected number to be <=1"})),
         _=>{}
        },
        Discriminated(key, variants)=>{
          let Some(obj)=input.and_then(Value::as_object) else {issues.push(invalid_type("object",input,path));return;};
          let kind=obj.get(key).and_then(Value::as_str);
          if let Some((_,variant))=variants.iter().find(|(tag,_)|Some(*tag)==kind){
           validate(*variant,input,path,issues)
          }else{
           let options:Vec<_>=variants.iter().map(|(k,_)|*k).collect();
           path.push(json!(key));
           issues.push(json!({"code":"invalid_union","errors":[],"note":"No matching discriminator","discriminator":key,"options":options,"path":path,"message":format!("Invalid discriminator value. Expected '{}'", options.join("' | '"))}));
           path.pop();
          }
        }
        Array(item, _) | List(item, _, _) => {
            let (min, max) = match rule {
                List(_, lo, hi) => (lo, hi),
                Array(_, nonempty) => (usize::from(nonempty), usize::MAX),
                _ => unreachable!(),
            };
            let Some(array) = input.and_then(Value::as_array) else {
                issues.push(invalid_type("array", input, path));
                return;
            };
            if array.len() > max {
                issues.push(json!({
                    "origin": "array", "code": "too_big", "maximum": max, "inclusive": true,
                    "path": path, "message": format!("Too big: expected array to have <={max} items")
                }));
                return;
            }
            for (index, value) in array.iter().enumerate() {
                path.push(json!(index));
                validate(*item, Some(value), path, issues);
                path.pop();
            }
            if array.len() < min {
                issues.push(json!({
                    "origin": "array", "code": "too_small", "minimum": min, "inclusive": true,
                    "path": path, "message": format!("Too small: expected array to have >={min} items")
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

// Match non-strict Zod objects: validate first, then strip fields outside the schema.
fn project(rule: Rule, value: &mut Value, tagged: Option<&str>) {
    match rule {
        Discriminated(key, variants) => {
            if let Some((_, variant)) = variants.iter().find(|(tag, _)| value[key] == *tag) {
                project(*variant, value, Some(key))
            }
        }
        Object(fields, _) => value.as_object_mut().unwrap().retain(|key, v| {
            if let Some(field) = fields.iter().find(|f| f.0 == key) {
                project(field.1, v, None);
                true
            } else {
                tagged == Some(key.as_str())
            }
        }),
        Array(item, _) | List(item, _, _) => {
            for v in value.as_array_mut().unwrap() {
                project(*item, v, None)
            }
        }
        Nullable(inner) if !value.is_null() => project(*inner, value, None),
        Integer { .. } | Positive => {
            if let Some(n) = value.as_f64() {
                *value = json!(n as i64);
            }
        }
        Fraction => {
            if let Some(n) = value.as_f64() {
                if n == 0.0 {
                    *value = json!(0);
                } else if n == 1.0 {
                    *value = json!(1);
                }
            }
        }
        _ => {}
    }
}
pub fn parse_fields(rule: Rule, mut value: Value) -> Result<Value, Vec<Value>> {
    let mut issues = vec![];
    validate(rule, Some(&value), &mut vec![], &mut issues);
    if !issues.is_empty() {
        return Err(issues);
    }
    project(rule, &mut value, None);
    Ok(value)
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tagged_fields_are_projected_and_bounded() {
        const TYPED: Rule = Discriminated("type", &[("person", Object(&[], false))]);
        assert_eq!(
            parse_fields(TYPED, json!({"type":"person","kind":"other"})).unwrap(),
            json!({"type":"person"})
        );
        const VALUE: Rule = List(
            &Discriminated(
                "kind",
                &[("area", Object(&[Field("x", Fraction, true)], false))],
            ),
            1,
            2,
        );
        let valid = json!([{"kind":"area","x":0.5,"extra":true}]);
        assert_eq!(
            parse_fields(VALUE, valid).unwrap(),
            json!([{"kind":"area","x":0.5}])
        );
        let errors =
            parse_fields(VALUE, json!([{"kind":"other"},{"kind":"area","x":2}])).unwrap_err();
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0]["path"], json!([0, "kind"]));
        assert_eq!(errors[1]["code"], "too_big");
        let empty = parse_fields(VALUE, json!([])).unwrap_err();
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0]["code"], "too_small");
        assert_eq!(empty[0]["minimum"], 1);
        // Zod 4 capSize aborts oversized arrays before validating elements.
        let oversized =
            parse_fields(VALUE, json!([{"kind":"other"},{"kind":"area","x":2},false])).unwrap_err();
        assert_eq!(
            oversized,
            vec![json!({
                "origin": "array",
                "code": "too_big",
                "maximum": 2,
                "inclusive": true,
                "path": [],
                "message": "Too big: expected array to have <=2 items"
            })]
        );
    }

    #[test]
    fn normalizes_whole_floats_like_javascript_numbers() {
        const SHAPE: Rule = Object(
            &[
                Field("i", Integer { min: 0, max: None }, true),
                Field("p", Positive, true),
                Field("f0", Fraction, true),
                Field("f1", Fraction, true),
                Field("fh", Fraction, true),
            ],
            false,
        );
        let parsed = parse_fields(
            SHAPE,
            serde_json::from_str(r#"{"i":-0.0,"p":2.0,"f0":-0.0,"f1":1.0,"fh":0.5}"#).unwrap(),
        )
        .unwrap();
        assert_eq!(parsed, json!({"i": 0, "p": 2, "f0": 0, "f1": 1, "fh": 0.5}));
        assert_eq!(
            parsed.to_string(),
            r#"{"f0":0,"f1":1,"fh":0.5,"i":0,"p":2}"#
        );
    }
}
