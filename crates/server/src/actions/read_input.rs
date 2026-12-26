use super::*;
fn string(v: Option<&Value>, key: &str, issues: &mut Vec<Value>) {
    let path = [key];
    let (min, max) = match key {
        "clientKey" => (8, 128),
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
 },
 Some(v)=>issues.push(invalid_type("string",json!(path),v)),
 None=>issues.push(json!({"code":"invalid_type","expected":"string","path":path,"message":"Invalid input: expected string, received undefined"}))
 }
}
fn branch(input: &Value, field: &str) -> Vec<Value> {
    let Some(map) = input.as_object() else {
        return vec![invalid_type("object", json!([]), input)];
    };
    let mut issues = vec![];
    for k in ["threadId", field] {
        string(map.get(k), k, &mut issues)
    }
    check_keys(map, &["threadId", field], &mut issues);
    issues
}
pub(super) fn parse(input: &Value) -> Result<(), Failure> {
    let a = branch(input, "messageId");
    let b = branch(input, "clientKey");
    if a.is_empty() || b.is_empty() {
        return Ok(());
    }
    let typed = |issues: &[Value]| issues.iter().all(|v| v["code"] != "invalid_type");
    Err(match (typed(&a), typed(&b)) {
        (true, false) => validation(a),
        (false, true) => validation(b),
        _ => validation(vec![
            json!({"code":"invalid_union","errors":[a,b],"path":[],"message":"Invalid input"}),
        ]),
    })
}
