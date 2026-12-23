use std::{fs::File, io::Read};

pub struct Point {
    pub selector: String,
    pub label: String,
}

pub fn nonce() -> Option<String> {
    const HEX: &[u8] = b"0123456789abcdef";
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom")
        .ok()?
        .read_exact(&mut bytes)
        .ok()?;
    let mut out = String::with_capacity(32);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    Some(out)
}

pub fn valid(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control) && s.encode_utf16().count() <= max
}

pub fn parse(report: &str) -> Option<Point> {
    if report.len() > 4096 {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(report).ok()?;
    let obj = v.as_object()?;
    if obj.len() != 2 {
        return None;
    }
    let selector = obj.get("selector")?.as_str()?;
    let label = obj.get("label")?.as_str()?;
    (valid(selector, 512) && valid(label, 128)).then(|| Point {
        selector: selector.into(),
        label: label.into(),
    })
}

pub fn receive(token: &str) -> String {
    let quoted = serde_json::to_string(token)
        .unwrap()
        .replace('<', "\\u003c");
    r#"<script>
addEventListener("message",e=>{
  const inner=frames[0]&&frames[0].frames&&frames[0].frames[0];
  if(e.origin!=="null" || !inner || e.source!==inner || !e.data || typeof e.data!=="object" || e.data.type!=="point" || e.data.token!==TOKEN)return;
  const {selector,label}=e.data;
  if(typeof selector==="string" && selector.length<=512 && typeof label==="string" && label.length<=128)
    document.title=JSON.stringify({selector,label});
});
</script>"#
        .replace("TOKEN", &quoted)
}

pub const PICK_STYLE: &str = "<style>*{cursor:crosshair!important}</style>";

pub fn script(target: &str, token: Option<&str>) -> String {
    let quoted_target = serde_json::to_string(target)
        .unwrap()
        .replace('<', "\\u003c");
    let quoted_token = serde_json::to_string(token.unwrap_or(""))
        .unwrap()
        .replace('<', "\\u003c");
    let script = r##"(()=>{
 if(window===top || parent===top || parent.parent!==top)return;
 const target=TARGET;
 const token=TOKEN;
 const topWin=top;
 const post=topWin.postMessage;
 const apply=Reflect.apply;
 const addEv=window.addEventListener.bind(window);
 const Elem=Element;
 const escapeCss=CSS.escape.bind(CSS);
 const qs=Document.prototype.querySelector;
 const qsa=Document.prototype.querySelectorAll;
 const getAttr=Element.prototype.getAttribute;
 const scroll=Element.prototype.scrollIntoView;
 const setProp=CSSStyleDeclaration.prototype.setProperty;
 const remProp=CSSStyleDeclaration.prototype.removeProperty;
 const getPropVal=CSSStyleDeclaration.prototype.getPropertyValue;
 const getPropPrio=CSSStyleDeclaration.prototype.getPropertyPriority;
 const prevent=Event.prototype.preventDefault;
 const stopImm=Event.prototype.stopImmediatePropagation;
 const isTrustedGet=Object.getOwnPropertyDescriptor(Event.prototype,"isTrusted")?.get;
 const textGet=Object.getOwnPropertyDescriptor(Node.prototype,"textContent")?.get;
 function mark(el){
   apply(setProp,el.style,["outline","3px solid #c15121","important"]);
   apply(setProp,el.style,["outline-offset","2px","important"]);
   apply(scroll,el,[{block:"center",inline:"nearest"}]);
 }
 if(target){
   const run=()=>{try{const el=apply(qs,document,[target]);if(el)mark(el);}catch{}};
   if(document.readyState==="complete")run();
   else addEv("load",run,{once:true});
   return;
 }
 let selected;
 let prevOutline;
 function restore(){
   if(!selected || !prevOutline)return;
   const [ov,op,fv,fp]=prevOutline;
   if(ov)apply(setProp,selected.style,["outline",ov,op]);
   else apply(remProp,selected.style,["outline"]);
   if(fv)apply(setProp,selected.style,["outline-offset",fv,fp]);
   else apply(remProp,selected.style,["outline-offset"]);
 }
 addEv("click",e=>{
   if(TRUST && !(isTrustedGet && apply(isTrustedGet,e,[])))return;
   apply(prevent,e,[]);
   apply(stopImm,e,[]);
   const el=e.target;
   if(!(el instanceof Elem))return;
   let selector;
   if(el===document.documentElement){
     selector="html";
   }else if(el===document.body){
     selector="body";
   }else{
     const path=[];
     let anchored=false;
     for(let n=el;n && n!==document.body && n!==document.documentElement;n=n.parentElement){
       if(n.id && apply(qsa,document,["#"+escapeCss(n.id)]).length===1){
         path.unshift("#"+escapeCss(n.id));
         anchored=true;
         break;
       }
       if(!n.parentElement)break;
       const same=[...n.parentElement.children].filter(c=>c.localName===n.localName);
       path.unshift(escapeCss(n.localName)+(same.length>1?":nth-of-type("+(same.indexOf(n)+1)+")":""));
     }
     if(!anchored)path.unshift("body");
     selector=path.join(" > ");
   }
   if(!selector || selector.length>512 || apply(qs,document,[selector])!==el)return;
   const raw=apply(getAttr,el,["aria-label"])||(textGet?apply(textGet,el,[]):"")||"";
   const words=String(raw).replace(/[\u0000-\u001f\u007f-\u009f]/g," ").replace(/\s+/g," ").trim();
   const label=[...(words||el.localName)].slice(0,64).join("");
   restore();
   prevOutline=[
     apply(getPropVal,el.style,["outline"]),
     apply(getPropPrio,el.style,["outline"]),
     apply(getPropVal,el.style,["outline-offset"]),
     apply(getPropPrio,el.style,["outline-offset"]),
   ];
   mark(el);
   selected=el;
   apply(post,topWin,[{type:"point",token,selector,label},"*"]);
 },true);
})();"##;
    script
        .replace("TRUST", if cfg!(test) { "false" } else { "true" })
        .replace("TARGET", &quoted_target)
        .replace("TOKEN", &quoted_token)
}

#[cfg(test)]
pub(super) fn verify() {
    let ok = parse(r##"{"selector":"#btn","label":"Save"}"##).unwrap();
    assert_eq!(ok.selector, "#btn");
    assert_eq!(ok.label, "Save");

    let long_selector = format!(r##"{{"selector":"{}","label":"Save"}}"##, "😀".repeat(257));
    let long_label = format!(r##"{{"selector":"#btn","label":"{}"}}"##, "😀".repeat(65));
    let huge = format!(
        r##"{{"selector":"#btn","label":"Save","pad":"{}"}}"##,
        "x".repeat(4100)
    );
    for bad in [
        "",
        "not json",
        "[]",
        r##"{"selector":"#btn"}"##,
        r##"{"label":"Save"}"##,
        r##"{"selector":"#btn","label":"Save","extra":1}"##,
        r##"{"selector":"   ","label":"Save"}"##,
        r##"{"selector":"#btn","label":"  \t "}"##,
        r##"{"selector":"#btn\u0007","label":"Save"}"##,
        r##"{"selector":"#btn","label":"Save\nnow"}"##,
        r##"{"selector":123,"label":"Save"}"##,
        &long_selector,
        &long_label,
        &huge,
    ] {
        assert!(parse(bad).is_none(), "expected reject for {bad}");
    }
}
