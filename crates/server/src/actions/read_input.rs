use super::*;
fn string(v: Option<&Value>, key: &str, path: &mut Vec<Value>, issues: &mut Vec<Value>) {
    path.push(json!(key));
    let (min, max) = match key {
        "clientKey" => (8, 128),
        "createdAt" => (0, usize::MAX),
        _ => (1, usize::MAX),
    };
    match v{
 Some(Value::String(s))=>{
 let n=s.encode_utf16().count();
 if n<min{issues.push(json!({"origin":"string","code":"too_small","minimum":min,"inclusive":true,"path":path,"message":format!("Too small: expected string to have >={min} characters")}))}
 if n>max{issues.push(json!({"origin":"string","code":"too_big","maximum":max,"inclusive":true,"path":path,"message":format!("Too big: expected string to have <={max} characters")}))}
 if key=="clientKey"&&(s.is_empty()||!s.bytes().all(|b|b.is_ascii_alphanumeric()||b"_-:.".contains(&b))){
 let pattern=r"/^[A-Za-z0-9_\-:.]+$/";
 issues.push(json!({"origin":"string","code":"invalid_format","format":"regex","pattern":pattern,"path":path,"message":format!("Invalid string: must match pattern {pattern}")}))
 }
 if key=="createdAt"&&!date(s){issues.push(json!({"origin":"string","code":"invalid_format","format":"datetime","path":path,"message":"Invalid ISO datetime"}))}
 },
 Some(v)=>issues.push(invalid_type("string",json!(path),v)),
 None=>issues.push(json!({"code":"invalid_type","expected":"string","path":path,"message":"Invalid input: expected string, received undefined"}))
 }
    path.pop();
}
fn digits(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(bytes).ok()?.parse().ok()
}
fn date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[b.len() - 1] != b'Z'
    {
        return false;
    }
    let (Some(y), Some(m), Some(d), Some(hh), Some(mm), Some(ss)) = (
        digits(&b[0..4]),
        digits(&b[5..7]),
        digits(&b[8..10]),
        digits(&b[11..13]),
        digits(&b[14..16]),
        digits(&b[17..19]),
    ) else {
        return false;
    };
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let max_day = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    if d < 1 || d > max_day || hh > 23 || mm > 59 || ss > 59 {
        return false;
    }
    let frac = &b[19..b.len() - 1];
    frac.is_empty()
        || (frac.len() > 1 && frac[0] == b'.' && frac[1..].iter().all(u8::is_ascii_digit))
}
fn keys(
    map: &serde_json::Map<String, Value>,
    allowed: &[&str],
    path: &[Value],
    issues: &mut Vec<Value>,
) {
    let n = issues.len();
    check_keys(map, allowed, issues);
    if issues.len() > n {
        issues[n]["path"] = json!(path)
    }
}
fn branch(input: &Value, field: &str) -> Vec<Value> {
    let Some(map) = input.as_object() else {
        return vec![invalid_type("object", json!([]), input)];
    };
    let mut issues = vec![];
    for k in ["threadId", field] {
        string(map.get(k), k, &mut vec![], &mut issues)
    }
    keys(map, &["threadId", field], &[], &mut issues);
    issues
}
pub(super) fn parse(input: &Value, single: bool) -> Result<(), Failure> {
    if single {
        let a = branch(input, "messageId");
        let b = branch(input, "clientKey");
        if a.is_empty() || b.is_empty() {
            return Ok(());
        }
        let typed = |issues: &[Value]| issues.iter().all(|v| v["code"] != "invalid_type");
        match (typed(&a), typed(&b)) {
            (true, false) => return Err(validation(a)),
            (false, true) => return Err(validation(b)),
            _ => {
                return Err(validation(vec![
                    json!({"code":"invalid_union","errors":[a,b],"path":[],"message":"Invalid input"}),
                ]));
            }
        }
    }
    let Some(map) = input.as_object() else {
        return Err(validation(vec![invalid_type("object", json!([]), input)]));
    };
    let mut issues = vec![];
    string(map.get("id"), "id", &mut vec![], &mut issues);
    if map.contains_key("around") {
        string(map.get("around"), "around", &mut vec![], &mut issues)
    }
    for k in ["before", "after"] {
        if let Some(val) = map.get(k) {
            if let Some(cursor) = val.as_object() {
                let mut path = vec![json!(k)];
                for f in ["createdAt", "id"] {
                    string(cursor.get(f), f, &mut path, &mut issues)
                }
                keys(cursor, &["createdAt", "id"], &path, &mut issues);
            } else {
                issues.push(invalid_type("object", json!([k]), val))
            }
        }
    }
    if let Some(v) = map.get("limit") {
        match v.as_f64(){
 None=>issues.push(invalid_type("number",json!(["limit"]),v)),
 Some(n) if n.fract()!=0.=>issues.push(json!({"code":"invalid_type","expected":"int","format":"safeint","path":["limit"],"message":"Invalid input: expected int, received number"})),
 Some(n) if n<1.=>issues.push(json!({"origin":"number","code":"too_small","minimum":1,"inclusive":true,"path":["limit"],"message":"Too small: expected number to be >=1"})),
 Some(n) if n>80.=>issues.push(json!({"origin":"number","code":"too_big","maximum":80,"inclusive":true,"path":["limit"],"message":"Too big: expected number to be <=80"})),
 _=>{}
 }
    }
    keys(
        map,
        &["id", "around", "before", "after", "limit"],
        &[],
        &mut issues,
    );
    if issues.is_empty()
        && ["around", "before", "after"]
            .iter()
            .filter(|&&k| map.contains_key(k))
            .count()
            > 1
    {
        issues.push(json!({"code":"custom","path":[],"message":"Choose at most one of around, before, or after"}))
    }
    if issues.is_empty() {
        Ok(())
    } else {
        Err(validation(issues))
    }
}
