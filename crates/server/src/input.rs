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
    Literal(&'static str),
    Object(&'static [Field], bool),
    /// Strict as these actions always answered, not as zod: unknown keys sorted, names escaped.
    Closed(&'static [Field]),
    Array(&'static Rule, bool),
    Integer {
        min: i64,
        max: Option<i64>,
    },
    /// A page size from 1: these actions never named the safe-integer bounds a huge one breaks.
    Limit(i64),
    /// `true` counts its length as JavaScript does (UTF-16), as reading does; sending counts characters.
    ClientKey(bool),
    Uuid,
    Datetime,
    /// `"all"` or what the rule takes.
    AllOr(&'static Rule),
    Positive,
    Fraction,
    List(&'static Rule, usize, usize),
    Discriminated(&'static str, &'static [(&'static str, Rule)]),
}

use Rule::*;

pub(crate) struct Field(pub &'static str, pub Rule, pub bool);

fn literal_issue(expected: &str, path: &[Value]) -> Value {
    json!({
        "code": "invalid_value", "values": [expected], "path": path,
        "message": format!("Invalid input: expected {expected:?}")
    })
}

fn too_big_string(max: usize, path: &[Value]) -> Value {
    json!({"origin":"string","code":"too_big","maximum":max,"inclusive":true,"path":path,"message":format!("Too big: expected string to have <={max} characters")})
}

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

fn validate(rule: Rule, input: Option<&Value>, path: &mut Vec<Value>, issues: &mut Vec<Value>) {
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
                issues.push(too_big_string(max, path));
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
        Literal(expected) => {
            if input.and_then(Value::as_str) != Some(expected) {
                issues.push(literal_issue(expected, path));
            }
        }
        Object(fields, _) | Closed(fields) => {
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
            if !matches!(rule, Object(_, true) | Closed(_)) {
                return;
            }
            let mut keys: Vec<_> = object
                .keys()
                .filter(|key| !fields.iter().any(|field| field.0 == key.as_str()))
                .collect();
            let zod = matches!(rule, Object(..));
            if zod {
                // JavaScript enumerates array-index keys first, in numeric order.
                keys.sort_by_key(|key| {
                    key.parse::<u32>()
                        .ok()
                        .filter(|index| index.to_string() == **key)
                        .unwrap_or(u32::MAX)
                });
            }
            if !keys.is_empty() {
                let names = keys
                    .iter()
                    .map(|&key| {
                        if zod {
                            format!("\"{key}\"")
                        } else {
                            json!(key).to_string()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let suffix = if keys.len() == 1 { "" } else { "s" };
                issues.push(json!({
                    "code": "unrecognized_keys", "keys": keys, "path": path,
                    "message": format!("Unrecognized key{suffix}: {names}")
                }));
            }
        }
        ClientKey(utf16) => {
            let Some(key) = input.and_then(Value::as_str) else {
                issues.push(invalid_type("string", input, path));
                return;
            };
            let length = if utf16 {
                key.encode_utf16().count()
            } else {
                key.chars().count()
            };
            if length < 8 {
                issues.push(json!({"origin":"string","code":"too_small","minimum":8,"inclusive":true,"path":path,"message":"Too small: expected string to have >=8 characters"}));
            }
            if length > 128 {
                issues.push(too_big_string(128, path));
            }
            if key.is_empty()
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-:.".contains(&b))
            {
                let pattern = r"/^[A-Za-z0-9_\-:.]+$/";
                issues.push(json!({"origin":"string","code":"invalid_format","format":"regex","pattern":pattern,"path":path,"message":format!("Invalid string: must match pattern {pattern}")}));
            }
        }
        Uuid => match input.and_then(Value::as_str) {
            None => issues.push(invalid_type("string", input, path)),
            Some(s) if !is_uuid(s) => issues.push(json!({"code":"invalid_format","format":"uuid","origin":"string","path":path,"message":"Invalid UUID","pattern":UUID_PATTERN})),
            _ => {}
        },
        Datetime => match input.and_then(Value::as_str) {
            None => issues.push(invalid_type("string", input, path)),
            Some(s) if !is_iso_datetime(s) => issues.push(json!({"code":"invalid_format","origin":"string","format":"datetime","message":"Invalid ISO datetime","path":path})),
            _ => {}
        },
        AllOr(other) => {
            if input.and_then(Value::as_str) == Some("all") {
                return;
            }
            let mut own = Vec::new();
            validate(*other, input, &mut Vec::new(), &mut own);
            // Zod surfaces the other branch directly when only its length checks fail.
            if own.iter().any(|issue| issue["code"] == "invalid_type") {
                issues.push(json!({
                    "code": "invalid_union", "errors": [[literal_issue("all", &[])], own],
                    "path": path, "message": "Invalid input"
                }));
            } else {
                issues.extend(own.into_iter().map(|mut issue| {
                    let mut full = path.clone();
                    full.append(issue["path"].as_array_mut().expect("issue has a path"));
                    issue["path"] = json!(full);
                    issue
                }));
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
        Integer { min, max } => validate_integer(input, min, true, max, true, path, issues),
        Limit(max) => validate_integer(input, 1, true, Some(max), false, path, issues),
        Positive => validate_integer(input, 0, false, None, true, path, issues),
    }
}

fn validate_integer(
    input: Option<&Value>,
    min: i64,
    min_inclusive: bool,
    max: Option<i64>,
    safe: bool,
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
        (true, safe.then_some(-SAFE_MAX), true, "int"),
        (false, safe.then_some(SAFE_MAX), true, "int"),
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

const UUID_PATTERN: &str = "/^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$/";

fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
        && (matches!(b[14], b'1'..=b'8')
            && matches!(b[19].to_ascii_lowercase(), b'8' | b'9' | b'a' | b'b')
            || s == "00000000-0000-0000-0000-000000000000"
            || s == "ffffffff-ffff-ffff-ffff-ffffffffffff")
}

fn is_iso_datetime(s: &str) -> bool {
    s.as_bytes().get(10) == Some(&b'T')
        && !s.ends_with('z')
        && s.as_bytes().get(17..19) != Some(b"60")
        && hyperidle_domain::dates::parse_rfc3339(s).is_some()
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
    check(rule, &value)?;
    project(rule, &mut value, None);
    Ok(value)
}
/// Checks the input and leaves it as it came.
pub(crate) fn check(rule: Rule, input: &Value) -> Result<(), Vec<Value>> {
    let mut issues = vec![];
    validate(rule, Some(input), &mut vec![], &mut issues);
    if issues.is_empty() {
        Ok(())
    } else {
        Err(issues)
    }
}
pub fn by_id(input: Value) -> Result<Value, Vec<Value>> {
    check(Object(&[Field("id", Nonempty, true)], true), &input).map(|()| input)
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

    #[test]
    fn a_literal_and_an_unknown_tag_are_refused_in_zods_words() {
        assert_eq!(
            check(True, &json!(false)).unwrap_err()[0]["message"],
            "Invalid input: expected true"
        );
        const WHO: Rule = Discriminated("type", &[("a", String), ("b", String)]);
        assert_eq!(
            check(WHO, &json!({"type":"c"})).unwrap_err()[0],
            json!({"code":"invalid_union","errors":[],"note":"No matching discriminator",
                "discriminator":"type","options":["a","b"],"path":["type"],
                "message":"Invalid discriminator value. Expected 'a' | 'b'"})
        );
    }

    #[test]
    fn unknown_keys_are_named_in_zods_order_or_as_held() {
        let input = json!({"10":1,"2":1,"01":1,"a\"":1});
        let named = |rule| check(rule, &input).unwrap_err()[0]["message"].clone();
        assert_eq!(
            named(Object(&[], true)),
            "Unrecognized keys: \"2\", \"10\", \"01\", \"a\"\""
        );
        assert_eq!(
            named(Closed(&[])),
            "Unrecognized keys: \"01\", \"10\", \"2\", \"a\\\"\""
        );
    }

    #[test]
    fn a_union_with_all_wraps_only_a_type_mismatch() {
        const SEEN: Rule = AllOr(&Array(&Nonempty, false));
        assert_eq!(check(SEEN, &json!("all")), Ok(()));
        let short = check(SEEN, &json!(["ok", ""])).unwrap_err();
        assert_eq!(short[0]["code"], "too_small");
        assert_eq!(short[0]["path"], json!([1]));
        let wrong = check(SEEN, &json!(["", 1])).unwrap_err();
        assert_eq!(wrong[0]["code"], "invalid_union");
        assert_eq!(
            wrong[0]["errors"][0][0]["message"],
            "Invalid input: expected \"all\""
        );
        assert_eq!(wrong[0]["errors"][1][1]["path"], json!([1]));
    }

    #[test]
    fn huge_numbers_break_the_safe_bounds_except_in_a_page_size() {
        let huge = json!(9_007_199_254_740_992_i64);
        let problems = |rule| check(rule, &huge).unwrap_err();
        let unbounded = problems(Integer { min: 0, max: None });
        assert_eq!(unbounded.len(), 1);
        assert_eq!(unbounded[0]["origin"], "int");
        let bounded = problems(Integer {
            min: 1,
            max: Some(5),
        });
        assert_eq!(bounded.len(), 2);
        let page = problems(Limit(5));
        assert_eq!(page.len(), 1);
        assert_eq!(page[0]["origin"], "number");
    }

    #[test]
    fn a_client_key_is_counted_two_ways() {
        let key = json!("😀😀😀😀");
        let codes = |rule| {
            let problems = check(rule, &key).unwrap_err();
            problems
                .iter()
                .map(|p| p["code"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(codes(ClientKey(false)), ["too_small", "invalid_format"]);
        assert_eq!(codes(ClientKey(true)), ["invalid_format"]);
    }
}
