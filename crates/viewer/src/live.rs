//! A live page: the old app's `<iframe>` with the old app's rights, in a shell that has the
//! workspace server's address, so the engine itself decides what is "ours", what a sandbox refuses
//! and who may frame a page — as it did for the old app.

use crate::preview::scheme_is;
use objc2_foundation::{NSString, NSURL};
use objc2_web_kit::WKWebView;

/// A page of someone else's: its own site, with scripts and forms.
pub(crate) const OWN_SITE: &str = "allow-same-origin allow-scripts allow-forms";
/// A page of ours: scripts and forms, but no origin, so it cannot act as the person.
pub(crate) const SEALED: &str = "allow-scripts allow-forms";
/// The small picture of a page: scripts only.
pub(crate) const SCRIPTS: &str = "allow-scripts";

/// Takes away, in every frame, what would make the Mac ask the person for a permission: the old
/// app's frames had none of these. They also saved nothing: a download link to the page's own site
/// (or `data:`, `blob:`) did nothing, and one to another site was just a link, where WebKit would
/// make both downloads, which are refused here.
pub(crate) const RULES: &str = r##"(()=>{
for(const name of ["mediaDevices","getUserMedia","webkitGetUserMedia","geolocation"]){
 try{delete Navigator.prototype[name];}catch{}
 try{Object.defineProperty(navigator,name,{value:undefined,configurable:false,writable:false});}catch{}
}
for(const name of ["SpeechRecognition","webkitSpeechRecognition"]){
 try{Object.defineProperty(window,name,{value:undefined,configurable:false,writable:false});}catch{}
}
const delay=window.setTimeout;
addEventListener("click",e=>{
 if(e.defaultPrevented)return;
 const a=e.composedPath().find(el=>el instanceof Element&&el.matches("a[download],area[download]"));
 if(!a)return;
 const raw=typeof a.href==="string"?a.href:a.href?.baseVal??"";
 if(!raw)return;
 let url;
 try{url=new URL(raw,document.baseURI);}catch{return;}
 if(url.protocol==="data:"||url.protocol==="blob:"||(self.origin!=="null"&&url.origin===self.origin)){
  e.preventDefault();
  return;
 }
 const name=a.getAttribute("download");
 a.removeAttribute("download");
 delay(()=>{if(!a.hasAttribute("download"))a.setAttribute("download",name);});
},false);
})();"##;

/// A middle, Command, Shift or Option click asked the old app for a new tab or download, which its
/// sandboxes refused. WebKit would follow the link in the frame instead.
pub(crate) const NEW_TAB: &str = r##"for(const kind of ["click","auxclick"])addEventListener(kind,e=>{
 if(!(e.button===1||e.metaKey||e.shiftKey||e.altKey))return;
 const hit=e.composedPath().some(el=>el instanceof Element&&(el.matches("a[href],a[*|href],area[href]")||(el.form&&el.matches("button,input[type=submit],input[type=image]"))));
 if(hit)e.preventDefault();
},true);"##;

/// Loads `url` in the shell. `rights` is `OWN_SITE` for a preview, which turns to `SEALED` when
/// the browser finds `url` to be ours.
pub(crate) fn load(web: &WKWebView, url: &str, ours: &str, rights: &str) -> Option<()> {
    if !(scheme_is(url, "http:") || scheme_is(url, "https:")) {
        return None;
    }
    let base = NSURL::URLWithString(&NSString::from_str(ours))?;
    let quoted = |s: &str| serde_json::json!(s).to_string().replace('<', "\\u003c");
    let shell = format!(
        r#"<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><style>html,body{{margin:0;height:100%;overflow:hidden}}iframe{{display:block;width:100%;height:100%;border:0}}</style><body><script>
const url={url};
let rights={rights};
if(rights==={own}&&new URL(url,location.href).origin===location.origin)rights={sealed};
const frame=document.createElement("iframe");
frame.setAttribute("sandbox",rights);
frame.allow="microphone 'none'; camera 'none'; geolocation 'none'";
frame.src=url;
document.body.append(frame);
</script>"#,
        url = quoted(url),
        rights = quoted(rights),
        own = quoted(OWN_SITE),
        sealed = quoted(SEALED),
    );
    // SAFETY: main-thread WebKit.
    unsafe { web.loadHTMLString_baseURL(&NSString::from_str(&shell), Some(&base)) }.map(|_| ())
}
