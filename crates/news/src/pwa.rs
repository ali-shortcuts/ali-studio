//! Wave-19 PWA assets + APK packaging plan (traceability 5.14).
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

/// Service worker v2: precaches the shell + offline page + saved
/// articles, deletes stale caches on activate, network-first for
/// reader pages (fresh news wins), cache fallback offline. Only
/// same-origin GET `/reader/` requests are handled.
pub fn pwa_service_worker(saved_article_ids: &[String]) -> String {
    // Reuse the wave-18 worker's saved-id validation by extracting
    // its CORE list is fragile; rebuild with the same rule here.
    let mut core: Vec<String> = vec![
        "\"/reader/\"".into(),
        "\"/reader/saved\"".into(),
        "\"/reader/settings\"".into(),
        "\"/reader/offline\"".into(),
        "\"/reader/manifest.webmanifest\"".into(),
        "\"/reader/icon.svg\"".into(),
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
        "const CACHE='news-reader-v2';\n\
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
         .then(hit=>hit||caches.match('/reader/offline'))))}});\n",
        core.join(",")
    )
}

/// The complete asset table for the transport layer. The service
/// worker itself is `no-cache` (updates must be seen promptly);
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
            { "item": "Firebase project + google-services.json for FCM push in the wrapper",
              "owner": "Ali", "status": "missing" },
            { "item": "Installable PWA (manifest icons, service worker, offline page)",
              "owner": "crates/news pwa module", "status": "done" },
            { "item": "assetlinks.json builder with fingerprint validation",
              "owner": "crates/news pwa module", "status": "done" },
        ],
        "steps": [
            "Serve the PWA assets from the unified binary behind the public HTTPS domain.",
            "Generate the TWA project (Bubblewrap or Android Studio TWA template) with package id, name, icon and start URL /reader/.",
            "Sign the AAB/APK with Ali's keystore; record the SHA-256 signing fingerprint.",
            "Publish assetlinks.json (built by assetlinks_json) at /.well-known/assetlinks.json and verify the TWA opens without a browser bar.",
            "Wire FCM: Firebase project, service account into FCM_SERVICE_ACCOUNT_JSON, topic subscriptions breaking/province-*/jobs.",
            "Test on a real Android phone: install, offline saved stories, push deep link app://article/{id}, update path.",
            "Publish to Play (or direct APK download) only after the phone proof.",
        ],
        "honestLimits": [
            "No APK exists yet; this plan plus the PWA assets are the in-crate deliverable.",
            "FCM delivery additionally needs the Firebase project (see fcm module).",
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
                "/reader/offline",
                "/reader/icon.svg"
            ]
        );
        let manifest: Value = serde_json::from_str(&assets[0].body).unwrap();
        assert_eq!(manifest["display"], "standalone");
        assert!(!manifest["icons"].as_array().unwrap().is_empty(), "installable icons");
        assert_eq!(manifest["start_url"], "/reader/");
        let worker = &assets[1].body;
        assert!(worker.contains("news-reader-v2"));
        assert!(worker.contains("/reader/article/abc-123"));
        assert!(worker.contains("/reader/offline"));
        assert!(!worker.contains("evil"), "invalid saved id excluded");
        assert_eq!(assets[1].cache_control, "no-cache");
        assert!(assets[2].body.contains("You are offline"));
        assert!(assets[3].body.starts_with("<svg"));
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

        let fingerprint = (0..32).map(|_| "AB").collect::<Vec<_>>().join(":");
        let links = assetlinks_json("com.example.newsreader", &fingerprint.to_lowercase()).unwrap();
        assert_eq!(links[0]["target"]["package_name"], "com.example.newsreader");
        assert_eq!(links[0]["target"]["sha256_cert_fingerprints"][0], fingerprint);
        assert!(assetlinks_json("not a package", &fingerprint).is_err());
        assert!(assetlinks_json("com.example.newsreader", "AB:CD").is_err());
        assert!(assetlinks_json("com.example.newsreader", &"ZZ:".repeat(32)).is_err());
    }
}
