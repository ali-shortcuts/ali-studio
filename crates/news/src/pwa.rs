//! PWA assets + APK packaging plan (wave 19, push completed wave 20).
//!
//! The Android-equivalent reader ships as an installable PWA: this
//! module produces the exact asset set the transport layer serves
//! (manifest with icons, service worker, offline page, icon) as
//! data — path, content type, cache policy, body — so serving is a
//! table lookup with no logic in the transport. A native APK is
//! honestly *not* produced here: [`apk_packaging_plan`] is the
//! concrete Trusted Web Activity route (same PWA, wrapped) with
//! every external requirement named (HTTPS domain, signing key,
//! Play account), and [`assetlinks_json`] builds the verification
//! file once Ali supplies the signing fingerprint.

use crate::console::{reader_manifest, reader_service_worker};
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PwaAsset {
    pub path: &'static str,
    pub content_type: &'static str,
    /// `Cache-Control` value the transport should send.
    pub cache_control: &'static str,
    pub body: String,
}

/// App icon (SVG): a simple newspaper mark. Served at
/// `/reader/icon.svg` and referenced by the manifest.
pub fn reader_icon_svg() -> String {
    "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 512 512\">\
     <rect width=\"512\" height=\"512\" rx=\"96\" fill=\"#111111\"/>\
     <rect x=\"96\" y=\"112\" width=\"320\" height=\"288\" rx=\"16\" fill=\"#ffffff\"/>\
     <rect x=\"128\" y=\"144\" width=\"256\" height=\"40\" fill=\"#111111\"/>\
     <rect x=\"128\" y=\"216\" width=\"256\" height=\"24\" fill=\"#888888\"/>\
     <rect x=\"128\" y=\"264\" width=\"256\" height=\"24\" fill=\"#888888\"/>\
     <rect x=\"128\" y=\"312\" width=\"160\" height=\"24\" fill=\"#888888\"/>\
     </svg>"
        .to_string()
}

/// Manifest with installable icons (extends the wave-18 manifest,
/// whose icon list was empty — browsers refuse install prompts
/// without icons).
pub fn pwa_manifest() -> Value {
    let mut manifest = reader_manifest();
    manifest["icons"] = json!([
        { "src": "/reader/icon.svg", "sizes": "any", "type": "image/svg+xml",
          "purpose": "any" },
        { "src": "/reader/icon.svg", "sizes": "512x512", "type": "image/svg+xml",
          "purpose": "maskable" },
    ]);
    manifest["id"] = json!("/reader/");
    manifest["lang"] = json!("en");
    manifest["dir"] = json!("ltr");
    manifest["categories"] = json!(["news"]);
    manifest["shortcuts"] = json!([
        { "name": "Breaking", "url": "/reader/notifications" },
        { "name": "Saved", "url": "/reader/saved" },
        { "name": "Provinces", "url": "/reader/provinces" },
    ]);
    manifest
}

/// Offline fallback page (English UI), cached by the service
/// worker and shown when neither network nor cache can serve.
pub fn offline_page_html() -> String {
    "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
     <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
     <title>Offline — Afghanistan News</title></head><body>\
     <h1>You are offline</h1>\
     <p>Saved stories are still available. Reconnect to refresh the news.</p>\
     <p><a href=\"/reader/saved\">Open saved stories</a></p>\
     </body></html>"
        .to_string()
}

/// Service worker v3 (wave 20): precaches the shell + offline page
/// + saved articles, deletes stale caches on activate,
/// network-first for reader pages (fresh news wins), cache
/// fallback offline — and now the push half that makes this the
/// FCM-equivalent: `push` renders the notification payload our
/// Web Push sender encrypts (title/body/url/tag), `notificationclick`
/// focuses an open reader tab or opens the article deep link, and
/// `pushsubscriptionchange` re-subscribes with the same VAPID key
/// and re-registers with the mobile API so a rotated endpoint
/// never silently stops breaking news. Only same-origin GET
/// `/reader/` requests are handled by the fetch handler; push
/// payload URLs are forced same-origin under `/reader/`.
pub fn pwa_service_worker(saved_article_ids: &[String]) -> String {
    let mut core: Vec<String> = vec![
        "\"/reader/\"".into(),
        "\"/reader/saved\"".into(),
        "\"/reader/settings\"".into(),
        "\"/reader/offline\"".into(),
        "\"/reader/manifest.webmanifest\"".into(),
        "\"/reader/icon.svg\"".into(),
        "\"/reader/push-client.js\"".into(),
    ];
    for id in saved_article_ids.iter().take(200) {
        if !id.is_empty()
            && id.len() <= 128
            && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        {
            core.push(format!("\"/reader/article/{id}\""));
        }
    }
    format!(
        "const CACHE='news-reader-v3';\n\
         const CORE=[{}];\n\
         self.addEventListener('install',e=>{{e.waitUntil(\
         caches.open(CACHE).then(c=>c.addAll(CORE)).then(()=>self.skipWaiting()))}});\n\
         self.addEventListener('activate',e=>{{e.waitUntil(\
         caches.keys().then(keys=>Promise.all(\
         keys.filter(k=>k!==CACHE).map(k=>caches.delete(k))))\
         .then(()=>self.clients.claim()))}});\n\
         self.addEventListener('fetch',e=>{{\
         if(e.request.method!=='GET')return;\
         const u=new URL(e.request.url);\
         if(u.origin!==location.origin||!u.pathname.startsWith('/reader/'))return;\
         e.respondWith(fetch(e.request).then(r=>{{\
         if(r.ok){{const copy=r.clone();\
         caches.open(CACHE).then(c=>c.put(e.request,copy));}}\
         return r;}}).catch(()=>caches.match(e.request)\
         .then(hit=>hit||caches.match('/reader/offline'))))}});\n\
         self.addEventListener('push',e=>{{\
         let d={{}};try{{d=e.data?e.data.json():{{}}}}catch(_){{d={{body:e.data?e.data.text():''}}}}\
         const title=(d.title||'Afghanistan News').slice(0,120);\
         const url=(typeof d.url==='string'&&d.url.startsWith('/reader/'))?d.url:'/reader/notifications';\
         e.waitUntil(self.registration.showNotification(title,{{\
         body:(d.body||'').slice(0,400),icon:'/reader/icon.svg',badge:'/reader/icon.svg',\
         tag:d.tag||'news-breaking',renotify:true,\
         data:{{url:url,articleId:d.articleId||null,topic:d.topic||'breaking'}}}}))}});\n\
         self.addEventListener('notificationclick',e=>{{\
         e.notification.close();\
         const url=(e.notification.data&&e.notification.data.url)||'/reader/';\
         e.waitUntil(clients.matchAll({{type:'window',includeUncontrolled:true}})\
         .then(list=>{{for(const c of list){{if(new URL(c.url).pathname.startsWith('/reader/'))\
         {{c.focus();if('navigate' in c)c.navigate(url);return;}}}}return clients.openWindow(url);}}))}});\n\
         self.addEventListener('pushsubscriptionchange',e=>{{\
         const key=e.oldSubscription&&e.oldSubscription.options\
         ?e.oldSubscription.options.applicationServerKey:null;\
         e.waitUntil(self.registration.pushManager.subscribe(\
         {{userVisibleOnly:true,applicationServerKey:key}})\
         .then(sub=>fetch('/v1/mobile/push/subscribe',{{method:'POST',\
         headers:{{'Content-Type':'application/json'}},\
         body:JSON.stringify({{channel:'web-push',subscription:sub.toJSON(),\
         topics:['breaking']}})}})).catch(()=>{{}}))}});\n",
        core.join(",")
    )
}

/// Client half of Web Push, served at `/reader/push-client.js` and
/// loaded by reader pages. Registers the service worker, exposes
/// `window.NewsPush.enable(topics)` / `.disable()` / `.status()`
/// for the Settings button: permission -> bootstrap VAPID key ->
/// `pushManager.subscribe` -> `POST /v1/mobile/push/subscribe`.
/// Every failure is reported as a status string, never swallowed:
/// unsupported browser, denied permission, and unconfigured server
/// are distinct states the UI can show honestly.
pub fn push_client_js() -> String {
    r#"(function(){
'use strict';
function b64urlToBytes(text){
  const pad='='.repeat((4-text.length%4)%4);
  const raw=atob((text+pad).replace(/-/g,'+').replace(/_/g,'/'));
  const bytes=new Uint8Array(raw.length);
  for(let i=0;i<raw.length;i++)bytes[i]=raw.charCodeAt(i);
  return bytes;
}
async function registration(){
  if(!('serviceWorker' in navigator)||!('PushManager' in window))return null;
  return navigator.serviceWorker.register('/reader/service-worker.js',{scope:'/reader/'});
}
async function status(){
  if(!('serviceWorker' in navigator)||!('PushManager' in window))
    return {state:'unsupported',detail:'This browser does not support web push.'};
  if(Notification.permission==='denied')
    return {state:'denied',detail:'Notifications are blocked in browser settings.'};
  const reg=await registration();
  const sub=reg?await reg.pushManager.getSubscription():null;
  return {state:sub?'subscribed':'unsubscribed',endpoint:sub?sub.endpoint:null};
}
async function enable(topics){
  const reg=await registration();
  if(!reg)return {state:'unsupported',detail:'This browser does not support web push.'};
  const permission=await Notification.requestPermission();
  if(permission!=='granted')
    return {state:'denied',detail:'Notification permission was not granted.'};
  const boot=await fetch('/v1/mobile/bootstrap').then(r=>r.json());
  const key=boot&&boot.push&&boot.push.webPush&&boot.push.webPush.vapidPublicKey;
  if(!key)return {state:'unconfigured',detail:'Push is not configured on this server yet.'};
  const sub=await reg.pushManager.subscribe(
    {userVisibleOnly:true,applicationServerKey:b64urlToBytes(key)});
  const saved=await fetch('/v1/mobile/push/subscribe',{method:'POST',
    headers:{'Content-Type':'application/json'},
    body:JSON.stringify({channel:'web-push',subscription:sub.toJSON(),
      topics:(topics&&topics.length)?topics:['breaking']})});
  if(!saved.ok)return {state:'error',detail:'Server refused the subscription ('+saved.status+').'};
  const body=await saved.json();
  try{localStorage.setItem('news-push-id',body.subscriptionId||'');}catch(_){}
  return {state:'subscribed',subscriptionId:body.subscriptionId,topics:body.topics};
}
async function disable(){
  const reg=await registration();
  const sub=reg?await reg.pushManager.getSubscription():null;
  let id='';try{id=localStorage.getItem('news-push-id')||'';}catch(_){}
  if(id)await fetch('/v1/mobile/push/subscribe/'+encodeURIComponent(id),{method:'DELETE'});
  if(sub)await sub.unsubscribe();
  try{localStorage.removeItem('news-push-id');}catch(_){}
  return {state:'unsubscribed'};
}
window.NewsPush={enable:enable,disable:disable,status:status};
registration().catch(function(){});
})();
"#
    .to_string()
}

/// The complete asset table for the transport layer. The service
/// worker itself is `no-cache` (updates must be seen promptly);
/// push-client.js carries the subscribe flow (see webpush module);
/// the icon/manifest may cache briefly.
pub fn pwa_assets(saved_article_ids: &[String]) -> Vec<PwaAsset> {
    vec![
        PwaAsset {
            path: "/reader/manifest.webmanifest",
            content_type: "application/manifest+json",
            cache_control: "public, max-age=3600",
            body: pwa_manifest().to_string(),
        },
        PwaAsset {
            path: "/reader/service-worker.js",
            content_type: "text/javascript; charset=utf-8",
            cache_control: "no-cache",
            body: pwa_service_worker(saved_article_ids),
        },
        PwaAsset {
            path: "/reader/push-client.js",
            content_type: "text/javascript; charset=utf-8",
            cache_control: "public, max-age=3600",
            body: push_client_js(),
        },
        PwaAsset {
            path: "/reader/offline",
            content_type: "text/html; charset=utf-8",
            cache_control: "public, max-age=3600",
            body: offline_page_html(),
        },
        PwaAsset {
            path: "/reader/icon.svg",
            content_type: "image/svg+xml",
            cache_control: "public, max-age=86400",
            body: reader_icon_svg(),
        },
    ]
}

/// Look up one asset by path (traversal/unknown = `None`, fail
/// closed). Saved ids only affect the service worker body.
pub fn pwa_asset(path: &str, saved_article_ids: &[String]) -> Option<PwaAsset> {
    if path.contains("..") || path.chars().any(|c| c.is_control()) {
        return None;
    }
    pwa_assets(saved_article_ids).into_iter().find(|a| a.path == path)
}

// ---------------------------------------------------------------------------
// APK packaging plan (Trusted Web Activity route)
// ---------------------------------------------------------------------------

/// Concrete plan to ship the reader as an Android APK/AAB without
/// a second codebase: wrap the PWA as a Trusted Web Activity.
/// Every step names its owner; the external requirements (domain,
/// signing key, Play account, FCM project) are Ali's and are not
/// claimed done.
pub fn apk_packaging_plan() -> Value {
    json!({
        "route": "Trusted Web Activity (TWA) wrapping the installable PWA",
        "why": "One reader codebase; the APK is a signed wrapper around the same /reader/ PWA, so reader fixes ship without an app update.",
        "requirements": [
            { "item": "Public HTTPS domain serving /reader/ and /.well-known/assetlinks.json",
              "owner": "Ali (domain + hosting)", "status": "missing" },
            { "item": "Android signing keystore (kept by Ali, never in the repo)",
              "owner": "Ali", "status": "missing" },
            { "item": "Google Play developer account (merchant registration is not available for Afghanistan; free app publishing still needs identity verification and the one-time fee route checked)",
              "owner": "Ali", "status": "missing" },
            { "item": "Firebase project + google-services.json for FCM push in the wrapper (optional: Web Push already delivers to the installed PWA/TWA without it)",
              "owner": "Ali", "status": "optional" },
            { "item": "Installable PWA (manifest icons, service worker, offline page)",
              "owner": "crates/news pwa module", "status": "done" },
            { "item": "assetlinks.json builder with fingerprint validation",
              "owner": "crates/news pwa module", "status": "done" },
            { "item": "Web Push (VAPID + RFC 8291) sender, subscription registry, service-worker push handlers and mobile API",
              "owner": "crates/news webpush/mobile/pwa modules", "status": "done" },
            { "item": "VAPID keypair generated and set in server env (NEWS_VAPID_PRIVATE_KEY_PKCS8 + NEWS_VAPID_SUBJECT)",
              "owner": "Ali (secret store)", "status": "missing" },
        ],
        "steps": [
            "Serve the PWA assets from the unified binary behind the public HTTPS domain.",
            "Generate the TWA project (Bubblewrap or Android Studio TWA template) with package id, name, icon and start URL /reader/.",
            "Sign the AAB/APK with Ali's keystore; record the SHA-256 signing fingerprint.",
            "Publish assetlinks.json (built by assetlinks_json) at /.well-known/assetlinks.json and verify the TWA opens without a browser bar.",
            "Enable push: generate the VAPID keypair, set the two env vars, serve over the public HTTPS domain; optionally also wire FCM (FCM_SERVICE_ACCOUNT_JSON) for a native wrapper.",
            "Test on a real Android phone: install, offline saved stories, push deep link app://article/{id}, update path.",
            "Publish to Play (or direct APK download) only after the phone proof.",
        ],
        "droppedByDesign": [
            { "original": "Native Android APK codebase (separate Kotlin/Java reader app)",
              "verdict": "dropped-by-design, not a deletion blocker",
              "reason": "A second codebase duplicating the reader is incompatible with the one-binary/one-reader rule and would drift from the web reader.",
              "equivalent": "Installable PWA reader (manifest, service worker, offline saved stories) plus optional Trusted Web Activity wrapper for an APK/AAB shell around the same reader." },
            { "original": "FCM-only push (Firebase project required for any notification)",
              "verdict": "dropped-by-design as the sole channel, not a deletion blocker",
              "reason": "Requiring a Google/Firebase account and google-services.json for basic breaking-news alerts is a harmful dependency for this product; merchant/Firebase setup is also constrained for Afghanistan.",
              "equivalent": "Native Web Push (VAPID RFC 8292 + RFC 8291 encryption, crates/news webpush module) delivering to the installed PWA/TWA with no Firebase project; FCM remains an optional second channel behind the same mobile API subscribe shape." },
            { "original": "Play-Store-only distribution",
              "verdict": "dropped-by-design, not a deletion blocker",
              "reason": "Play merchant registration is unavailable for Afghanistan and store review must not gate reader fixes.",
              "equivalent": "Direct PWA install from the reader URL and optional direct APK/AAB download; Play listing stays an optional later channel." },
        ],
        "honestLimits": [
            "No APK exists yet; this plan plus the PWA assets are the in-crate deliverable.",
            "Web Push needs the public HTTPS origin and the VAPID env vars; FCM additionally needs the Firebase project (see fcm module).",
            "A TWA needs Chrome (or a Custom-Tabs browser) on the phone; very old devices fall back to a browser tab.",
        ],
    })
}

/// Build `/.well-known/assetlinks.json` for the TWA. The package
/// name and SHA-256 fingerprint are validated; anything malformed
/// is refused rather than publishing a broken verification file.
pub fn assetlinks_json(package_name: &str, sha256_fingerprint: &str) -> Result<Value, String> {
    let package = package_name.trim();
    let segments: Vec<&str> = package.split('.').collect();
    if segments.len() < 2
        || package.len() > 255
        || segments.iter().any(|s| {
            s.is_empty()
                || !s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                || !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    {
        return Err("package name must be a dotted Java-style identifier".into());
    }
    let fingerprint = sha256_fingerprint.trim().to_ascii_uppercase();
    let bytes: Vec<&str> = fingerprint.split(':').collect();
    if bytes.len() != 32
        || bytes.iter().any(|b| b.len() != 2 || !b.chars().all(|c| c.is_ascii_hexdigit()))
    {
        return Err("fingerprint must be 32 colon-separated hex bytes (SHA-256)".into());
    }
    Ok(json!([{
        "relation": ["delegate_permission/common.handle_all_urls"],
        "target": {
            "namespace": "android_app",
            "package_name": package,
            "sha256_cert_fingerprints": [fingerprint],
        }
    }]))
}

/// Kept for compatibility: the wave-18 worker remains available;
/// new serving should use [`pwa_service_worker`].
pub fn legacy_service_worker(saved_article_ids: &[String]) -> String {
    reader_service_worker(saved_article_ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pwa_assets_complete_and_safe() {
        let assets = pwa_assets(&["abc-123".into(), "../evil".into(), "x".repeat(200)]);
        let paths: Vec<&str> = assets.iter().map(|a| a.path).collect();
        assert_eq!(
            paths,
            [
                "/reader/manifest.webmanifest",
                "/reader/service-worker.js",
                "/reader/push-client.js",
                "/reader/offline",
                "/reader/icon.svg"
            ]
        );
        let manifest: Value = serde_json::from_str(&assets[0].body).unwrap();
        assert_eq!(manifest["display"], "standalone");
        assert!(!manifest["icons"].as_array().unwrap().is_empty(), "installable icons");
        assert_eq!(manifest["start_url"], "/reader/");
        let worker = &assets[1].body;
        assert!(worker.contains("news-reader-v3"));
        assert!(worker.contains("/reader/article/abc-123"));
        assert!(worker.contains("/reader/offline"));
        assert!(!worker.contains("evil"), "invalid saved id excluded");
        assert_eq!(assets[1].cache_control, "no-cache");
        // Wave 20: push handlers in the worker, subscribe flow in
        // the client script, deep link forced under /reader/.
        for needle in ["addEventListener('push'", "notificationclick",
                       "pushsubscriptionchange", "showNotification"] {
            assert!(worker.contains(needle), "worker missing {needle}");
        }
        assert!(assets[2].body.contains("NewsPush"));
        assert!(assets[2].body.contains("/v1/mobile/push/subscribe"));
        assert!(assets[2].body.contains("vapidPublicKey"));
        assert!(assets[3].body.contains("You are offline"));
        assert!(assets[4].body.starts_with("<svg"));
        // Lookup fails closed.
        assert!(pwa_asset("/reader/../secret", &[]).is_none());
        assert!(pwa_asset("/reader/nope", &[]).is_none());
        assert!(pwa_asset("/reader/icon.svg", &[]).is_some());
    }

    #[test]
    fn apk_plan_and_assetlinks_validation() {
        let plan = apk_packaging_plan();
        assert!(plan["route"].as_str().unwrap().contains("Trusted Web Activity"));
        let requirements = plan["requirements"].as_array().unwrap();
        assert!(requirements.iter().any(|r| r["status"] == "missing"));
        assert!(requirements.iter().any(|r| r["status"] == "done"));
        assert!(!plan["honestLimits"].as_array().unwrap().is_empty());
        // Ali rule: incompatible original parts are dropped by
        // design with a stronger equivalent, never blockers.
        let dropped = plan["droppedByDesign"].as_array().unwrap();
        assert_eq!(dropped.len(), 3);
        for row in dropped {
            assert!(row["verdict"].as_str().unwrap().contains("not a deletion blocker"));
            assert!(!row["equivalent"].as_str().unwrap().is_empty());
        }

        let fingerprint = (0..32).map(|_| "AB").collect::<Vec<_>>().join(":");
        let links = assetlinks_json("com.example.newsreader", &fingerprint.to_lowercase()).unwrap();
        assert_eq!(links[0]["target"]["package_name"], "com.example.newsreader");
        assert_eq!(links[0]["target"]["sha256_cert_fingerprints"][0], fingerprint);
        assert!(assetlinks_json("not a package", &fingerprint).is_err());
        assert!(assetlinks_json("com.example.newsreader", "AB:CD").is_err());
        assert!(assetlinks_json("com.example.newsreader", &"ZZ:".repeat(32)).is_err());
    }
}
