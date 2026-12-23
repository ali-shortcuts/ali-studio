#!/usr/bin/env python3
"""Wave 11 lane 4 live proof: serve the real binary on loopback with a
seeded data dir, curl every /api/v1 endpoint plus auth/Host/Origin/
pagination/method error cases, assert the envelope, and write a
transcript (token value redacted) next to this script.

Usage: python3 run.py [--no-build]
Exit code 1 on any failed check.
"""
import json
import os
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
PORT = 18787
BASE = f"http://127.0.0.1:{PORT}"
SECRET = "wave11-secret-value-must-not-leak"

checks = []
transcript = []


def log(line=""):
    transcript.append(str(line))
    print(line)


def check(name, cond, detail=""):
    checks.append((name, bool(cond)))
    log(f"{'PASS' if cond else 'FAIL'}  {name}" + (f"  ({detail})" if detail and not cond else ""))


def seed(data: Path):
    (data / "scanner").mkdir(parents=True)
    (data / "studio" / "projects").mkdir(parents=True)
    (data / "orchestration").mkdir(parents=True)

    def article(i, title, summary, cat, lang, ms):
        return {
            "id": f"art-{i}", "title": title, "summary": summary,
            "original_url": f"https://example.test/news/{i}?token={SECRET}",
            "canonical_url": f"https://example.test/news/{i}",
            "normalized_url": f"https://example.test/news/{i}",
            "source_id": "src-test", "source_name": "Test Source",
            "category_ids": [cat], "language": lang,
            "published_ms": ms, "discovered_ms": ms,
            "cluster_id": f"cluster-{i}", "is_breaking": False,
            "normalized_title": title.lower(), "title_fingerprint": f"fp-{i}",
            "content_hash": f"hash-{i}",
            "full_text": "FULLTEXT " + "x" * 500,
        }

    rows = [
        article(1, "Kabul market prices steady this week",
                "Market prices in Kabul held steady.", "economy", "en", 1_700_000_100_000),
        article(2, "New road opens in Herat province",
                "A new road opened for traffic.", "afghanistan", "en", 1_700_000_200_000),
        article(3, "Cricket team wins home match",
                "The home team won the match.", "sports", "en", 1_700_000_300_000),
    ]
    (data / "news.jsonl").write_text(
        "\n".join(json.dumps(r) for r in rows) + "\n")

    (data / "scanner" / "last-report.json").write_text(json.dumps({
        "schema_version": 1, "host": "example.test", "risk_score": 42,
        "counts": {"high": 1, "medium": 1, "low": 0, "info": 0},
        "findings": [
            {"check_id": "headers.hsts", "severity": "high",
             "evidence": f"token={SECRET}"},
            {"check_id": "headers.csp", "severity": "medium", "evidence": "missing"},
        ],
    }))

    (data / "studio" / "projects" / "demo.json").write_text(json.dumps({
        "name": "Demo Project", "language": "en",
        "scenes": [{
            "id": "s1", "title": "Intro", "narration": "Hello world narration",
            "visual": {"Color": {"hex": "0b1e3a"}}, "duration_secs": 3.0,
            "transition_in": {"kind": "Fade", "duration_secs": 0.4},
        }],
        "audio_tracks": [], "subtitle_tracks": [],
    }))
    (data / "studio" / "projects" / "broken.json").write_text("{not json")
    (data / "studio" / "queue.json").write_text(json.dumps({"jobs": [
        {"id": "job-1", "project_name": "Demo Project",
         "preset_id": "youtube-1080",
         "output_path": "/home/someone/private/out.mp4",
         "priority": 5, "status": "Queued"},
        {"id": "job-2", "project_name": "Demo Project",
         "preset_id": "shorts-1080", "output_path": "/tmp/out2.mp4",
         "priority": 1, "status": {"Failed": {"message": "encoder missing"}}},
    ]}))

    (data / "orchestration" / "checkpoint.json").write_text(json.dumps({
        "version": 1, "saved_at_ms": 1_700_000_000_000, "generation": 3,
        "memory": {"records": []},
        "tasks": [
            {"id": "plan", "title": "Plan the work", "depends_on": [],
             "status": "Done", "result": "planned"},
            {"id": "build", "title": "Build it", "depends_on": ["plan"],
             "status": "Running", "result": None},
            {"id": "check", "title": "Check it", "depends_on": ["build"],
             "status": "Pending", "result": None},
        ],
    }))

    (data / "telegram.json").write_text(json.dumps({
        "schema_version": 1,
        "chats": [{
            "chat_id": -1001, "chat_type": "supergroup", "title": "Test Group",
            "username": None, "member_count": 12, "permissions": {},
            "automation_enabled": False, "dry_run": True,
            "registered_at": 1_700_000_000,
        }],
        "cases": [],
        "review_items": [{
            "chat_id": -1001, "message_id": 55, "sender_id": 777,
            "timestamp_unix": 1_700_000_000,
            "flags": [{"rule": "gift_card_payment", "score": 30}],
            "score": 30, "state": "pending", "reviewed_by": None,
        }],
    }))


def main():
    if "--no-build" not in sys.argv:
        env = dict(os.environ, CARGO_BUILD_JOBS="2")
        env["PATH"] = str(Path.home() / ".cargo" / "bin") + ":" + env["PATH"]
        log("$ CARGO_BUILD_JOBS=2 cargo build -p unified")
        r = subprocess.run(["cargo", "build", "-p", "unified"], cwd=ROOT,
                           env=env, capture_output=True, text=True)
        log("\n".join((r.stdout + r.stderr).splitlines()[-5:]))
        if r.returncode != 0:
            log("BUILD FAILED")
            (HERE / "transcript.txt").write_text("\n".join(transcript) + "\n")
            return 1
    binary = ROOT / "target" / "debug" / "unified"

    with tempfile.TemporaryDirectory(prefix="wave11-api-") as tmp:
        tmp = Path(tmp)
        data = tmp / "data"
        data.mkdir()
        seed(data)
        config = tmp / "unified.json"
        config.write_text(json.dumps({
            "port": PORT,
            "data_dir": str(data),
            "news_feeds": [f"https://example.test/feed?token={SECRET}"],
            "providers": [
                {"id": "builtin-echo", "kind": "echo", "base_url": "",
                 "models": ["echo-1"], "priority": 1000, "enabled": True},
                {"id": "mock-openai", "kind": "openai",
                 "base_url": f"https://user:{SECRET}@example.test/v1?key={SECRET}",
                 "api_key_env": "WAVE11_TEST_KEY",
                 "models": ["model-a", "model-b"], "priority": 10,
                 "enabled": True},
            ],
        }))
        env = dict(os.environ, WAVE11_TEST_KEY=SECRET)
        env.pop("UNIFIED_TELEGRAM_BOT_TOKEN", None)
        proc = subprocess.Popen(
            [str(binary), "serve", f"--config={config}", f"--port={PORT}",
             "--no-companion"],
            cwd=tmp, env=env, stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT, text=True)
        try:
            token = None
            for _ in range(100):
                tf = data / "admin-token.txt"
                if tf.exists():
                    token = tf.read_text().strip()
                    break
                if proc.poll() is not None:
                    break
                time.sleep(0.1)
            check("server started and generated admin token", bool(token))
            if not token:
                out = proc.stdout.read() if proc.stdout else ""
                log(out[-2000:])
                return finish()

            def req(method, path, auth=True, headers=None):
                h = dict(headers or {})
                if auth:
                    h["X-Unified-Token"] = token
                request = urllib.request.Request(
                    BASE + path, method=method, headers=h)
                try:
                    with urllib.request.urlopen(request, timeout=10) as resp:
                        return resp.status, resp.read().decode()
                except urllib.error.HTTPError as e:
                    return e.code, e.read().decode()

            def curl(method, path, auth=True, headers=None, show=600):
                status, body = req(method, path, auth, headers)
                shown = body if len(body) <= show else body[:show] + "...[truncated]"
                log(f"$ curl -s -X {method} {BASE}{path}"
                    + (" -H 'X-Unified-Token: <redacted>'" if auth else "")
                    + (f" -H {headers}" if headers else ""))
                log(f"HTTP {status} {shown}")
                check(f"no secret in {method} {path}", SECRET not in body
                      and token not in body)
                try:
                    return status, json.loads(body)
                except ValueError:
                    return status, {}

            def expect_ok(path, *asserts):
                status, v = curl("GET", path)
                ok = status == 200 and v.get("ok") is True \
                    and v.get("meta", {}).get("version") == "v0.1" \
                    and "data" in v
                check(f"GET {path} envelope ok", ok, f"status={status}")
                for name, cond in asserts:
                    check(f"GET {path}: {name}", cond(v.get("data", {}), v))
                return v

            # --- every endpoint ---
            v = expect_ok("/api/v1", ("18 endpoints listed",
                          lambda d, _: len(d.get("endpoints", [])) == 18))
            expect_ok("/api/v1/dashboard",
                      ("telegram card counts",
                       lambda d, _: d["cards"]["telegram"]["pending_scam_flags"] == 1
                       and d["cards"]["telegram"]["registered_chats"] == 1),
                      ("news card", lambda d, _: d["cards"]["news"]["articles"] == 3),
                      ("scanner card",
                       lambda d, _: d["cards"]["scanner"]["last_report_available"] is True
                       and d["cards"]["scanner"]["checks"] > 10),
                      ("studio card",
                       lambda d, _: d["cards"]["studio"]["projects"] == 1
                       and d["cards"]["studio"]["queue"]["queued"] == 1),
                      ("orchestration card",
                       lambda d, _: d["cards"]["orchestration"]["task_counts"]["done"] == 1))
            expect_ok("/api/v1/status",
                      ("sections present",
                       lambda d, _: d["sections"]["gateway"]["providers"] == 2
                       and d["sections"]["telegram"]["token_configured"] is False))
            expect_ok("/api/v1/models?limit=2&offset=0",
                      ("pagination meta",
                       lambda d, v: v["meta"]["pagination"]["limit"] == 2
                       and v["meta"]["pagination"]["total"] >= 2),
                      ("items bounded", lambda d, _: len(d["items"]) <= 2))
            expect_ok("/api/v1/providers",
                      ("key env name only, set boolean",
                       lambda d, _: any(p["api_key_env"] == "WAVE11_TEST_KEY"
                                        and p["api_key_env_set"] is True
                                        for p in d["items"])),
                      ("base_url scrubbed",
                       lambda d, _: all("@" not in (p["base_url"] or "")
                                        and "?" not in (p["base_url"] or "")
                                        for p in d["items"])))
            expect_ok("/api/v1/usage",
                      ("live totals present",
                       lambda d, _: "chat_requests" in d["live"]))
            expect_ok("/api/v1/monitor/timeline?limit=5",
                      ("newest first items",
                       lambda d, _: len(d["items"]) >= 1
                       and d["order"] == "newest_first"))
            expect_ok("/api/v1/monitor/timeline?section=news&limit=5",
                      ("section filter",
                       lambda d, _: all(e.get("section") == "news"
                                        for e in d["items"])))
            expect_ok("/api/v1/monitor/issues",
                      ("issue counts present",
                       lambda d, _: "open" in d["counts"]))
            expect_ok("/api/v1/telegram/status",
                      ("counts + no store path",
                       lambda d, _: d["registered_chats"] == 1
                       and d["pending_scam_flags"] == 1
                       and "store_path" not in d))
            expect_ok("/api/v1/telegram/review-queue",
                      ("review item, ids/rules only",
                       lambda d, _: len(d["items"]) == 1
                       and d["items"][0]["rules"] == ["gift_card_payment"]
                       and d["counts"]["pending_scam_flags"] == 1))
            expect_ok("/api/v1/news/headlines?limit=2",
                      ("headlines paginated newest first",
                       lambda d, v: len(d["items"]) == 2
                       and v["meta"]["pagination"]["total"] == 3
                       and v["meta"]["pagination"]["has_more"] is True
                       and d["items"][0]["title"].startswith("Cricket")),
                      ("no full text in list",
                       lambda d, _: all("feedContent" not in i for i in d["items"])))
            expect_ok("/api/v1/news/headlines?category=economy",
                      ("category filter",
                       lambda d, _: len(d["items"]) == 1))
            expect_ok("/api/v1/news/search?q=kabul%20market",
                      ("search token-AND",
                       lambda d, _: len(d["items"]) == 1
                       and "Kabul" in d["items"][0]["title"]))
            expect_ok("/api/v1/scanner/checks?category=headers&limit=3",
                      ("checks filtered+paginated",
                       lambda d, v: len(d["items"]) == 3
                       and all(i["category"] == "headers" for i in d["items"])
                       and v["meta"]["pagination"]["total"] > 3))
            expect_ok("/api/v1/scanner/last-report",
                      ("report available",
                       lambda d, _: d["available"] is True
                       and d["report"]["risk_score"] == 42))
            expect_ok("/api/v1/studio/projects",
                      ("project summary, broken counted, no narration",
                       lambda d, _: len(d["items"]) == 1
                       and d["items"][0]["name"] == "Demo Project"
                       and d["items"][0]["scenes"] == 1
                       and d["invalid_project_files"] == 1
                       and "Hello world narration" not in json.dumps(d)))
            expect_ok("/api/v1/studio/templates",
                      ("templates + presets",
                       lambda d, _: len(d["items"]) >= 3
                       and len(d["presets"]) >= 1))
            expect_ok("/api/v1/studio/queue",
                      ("queue counts, basename only",
                       lambda d, _: d["counts"] == {"queued": 1, "running": 0,
                                                    "done": 0, "failed": 1,
                                                    "cancelled": 0}
                       and d["items"][0]["output_file"] == "out.mp4"
                       and "/home/" not in json.dumps(d)))
            expect_ok("/api/v1/orchestration/runs",
                      ("run + tasks",
                       lambda d, _: d["available"] is True
                       and d["run"]["integrity_ok"] is True
                       and d["run"]["task_counts"]["running"] == 1
                       and len(d["items"]) == 3))

            # --- gates and errors (same rules as /admin/*) ---
            status, v = curl("GET", "/api/v1/dashboard", auth=False)
            check("no token -> 401 envelope",
                  status == 401 and v["error"]["code"] == "ADMIN_TOKEN_REQUIRED")
            status, v = curl("GET", "/api/v1/dashboard", auth=False,
                             headers={"X-Unified-Token": "wrong-token"})
            check("wrong token -> 401 envelope", status == 401)
            status, v = curl("GET", "/api/v1/dashboard",
                             headers={"Host": "evil.example.com"})
            check("non-loopback Host -> 403 envelope",
                  status == 403 and v["error"]["code"] == "HOST_NOT_LOOPBACK")
            status, v = curl("GET", "/api/v1/dashboard",
                             headers={"Origin": "https://evil.example.com"})
            check("cross-site Origin -> 403 envelope",
                  status == 403 and v["error"]["code"] == "ORIGIN_NOT_LOOPBACK")
            status, v = curl("POST", "/api/v1/dashboard")
            check("POST -> 405 envelope",
                  status == 405 and v["error"]["code"] == "METHOD_NOT_ALLOWED")
            status, v = curl("GET", "/api/v1/no-such-screen")
            check("unknown route -> 404 envelope",
                  status == 404 and v["error"]["code"] == "NO_API_ROUTE")
            status, v = curl("GET", "/api/v1/models?limit=0")
            check("limit=0 -> 400", status == 400
                  and v["error"]["code"] == "INVALID_PAGINATION")
            status, v = curl("GET", "/api/v1/models?limit=999")
            check("limit=999 -> 400", status == 400)
            status, v = curl("GET", "/api/v1/news/search")
            check("search without q -> 400", status == 400
                  and v["error"]["code"] == "INVALID_QUERY")
            status, v = curl("GET", "/api/v1/scanner/checks?category=nope")
            check("bad category -> 400", status == 400)
            status, v = curl("GET", "/api/v1/monitor/timeline?limit=200&offset=900")
            check("timeline window too large -> 400", status == 400
                  and v["error"]["code"] == "WINDOW_TOO_LARGE")

            # --- monitor evidence: allowlisted ops, no secrets/query ---
            time.sleep(0.3)
            bugs = (data / "bugs.jsonl").read_text() \
                if (data / "bugs.jsonl").exists() else ""
            log(f"bugs.jsonl lines: {len(bugs.splitlines())}")
            for op in ["api_dashboard", "api_news_search", "api_scanner_checks",
                       "api_studio_queue", "api_orchestration_runs",
                       "api_telegram_review_queue", "api_unknown_route"]:
                check(f"monitor recorded {op}", f'"{op}"' in bugs)
            check("no secret/token/search text in monitor",
                  SECRET not in bugs and token not in bugs
                  and "kabul" not in bugs.lower())
            # HTTP counter bucketing via /admin/live (route templates)
            status, body = req("GET", "/admin/live")
            live = json.loads(body)
            routes = [r["route"] for r in live["http"]["by_route"]]
            log(f"by_route templates: {sorted(routes)}")
            check("route-template bucketing for api routes",
                  "GET /api/v1/dashboard" in routes
                  and "GET /api/v1/<unknown>" in routes
                  and not any("no-such-screen" in r for r in routes))
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
    return finish()


def finish():
    failed = [n for n, ok in checks if not ok]
    log(f"\n{len(checks) - len(failed)}/{len(checks)} checks passed"
        + (f"; FAILED: {failed}" if failed else ""))
    (HERE / "transcript.txt").write_text("\n".join(transcript) + "\n")
    log(f"transcript: {HERE / 'transcript.txt'}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
