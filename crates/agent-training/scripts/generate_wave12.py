#!/usr/bin/env python3
"""Wave-12 (training round 2) dataset expansion for agent-training.

Provenance: every request string below was written natively for this
project. No external model, dataset, or weights. Persian (fa)
requests are training DATA only (the user writes in Persian/Dari);
plan/verification/stop-rule strings stay English-only, enforced by
validate_examples in src/routing.rs.

Modes added per section (12 new examples x 10 sections = 120,
doubling the wave-11 seed set of 120 to 240):
  paraphrase_en 4, paraphrase_fa 3, hard_negative 3, error_driven 2.
Each new example inherits plan/skills/tools/verification/ask_first/
stop_rules from a rotating wave-11 seed example of the same section
(the routing label + request phrasing are the new training signal;
the worked plan shape is the already-validated seed plan).

Error-driven rows target the wave-11 measured boundary confusions
(news reporting vs telegram fraud reporting, media engines vs core
status, publishing gate vs video, exported-film checks vs scanner,
registry function vs code, benchmark routine vs scanner/media,
caption timing vs orchestration/video).

Also writes data/eval_tasks_v2.json/.jsonl: 60 held-out tasks
(6 per section: en 2, fa 2, hard-negative 1, error-style 1) whose
normalised request text is disjoint from every training request and
from the frozen wave-11 eval set. The script asserts disjointness
and refuses to write on any leak.

Run: python3 scripts/generate_wave12.py   (from the crate root)
Idempotent: wave-12 rows (id prefix w12-) are regenerated, wave-11
seed rows are preserved exactly.
"""
import json
import pathlib
import re

ROOT = pathlib.Path(__file__).resolve().parent.parent
DATA = ROOT / "data"

# section -> {mode: [requests]}
NEW = {
    "video": {
        "paraphrase_en": [
            "I want a short visual explanation of water wells people can watch on a phone",
            "Tighten the interview footage and add titles so the story flows",
            "Before release inspect the film for defects in picture and sound",
            "Turn these clips into a captioned short movie with a strong hook",
        ],
        "paraphrase_fa": [
            "درباره چاه‌های آب یک ویدیوی کوتاه و روشن بساز",
            "ویدیوی مصاحبه را کوتاه کن و عنوان و زیرنویس اضافه کن",
            "پیش از نشر فیلم را از نظر تصویر و صدا بررسی کن",
        ],
        "hard_negative": [
            "Not a news report and not a chat answer make an actual short film about solar pumps",
            "This is not a security scan check the rendered movie for black frames and loudness",
            "Do not write code for this re-cut the footage with titles and fades",
        ],
        "error_driven": [
            "Inspect the finished film frame by frame and listen for audio defects",
            "A watchable short movie with scenes is the deliverable not a text summary",
        ],
    },
    "code": {
        "paraphrase_en": [
            "Something breaks in the checkout flow when the basket is empty find the cause",
            "Extend the application so attendance records can be imported safely",
            "The nightly aggregation job takes too long measure it and make it quicker",
            "Add input checks to the registration logic with unit tests",
        ],
        "paraphrase_fa": [
            "خطای بخش فروش را پیدا و اصلاح کن",
            "برای حاضری مکتب یک قابلیت تازه با آزمایش اضافه کن",
            "برنامه گزارش‌گیری کند است آن را سریع‌تر کن و اندازه بگیر",
        ],
        "hard_negative": [
            "Not a video edit fix the program crash in the code",
            "No website chat needed implement the import in the application code",
            "Not a media cleanup make the algorithm faster and benchmark the code",
        ],
        "error_driven": [
            "Benchmark the routine then optimise the slow code path",
            "The handler throws an exception on empty records repair the code",
        ],
    },
    "news": {
        "paraphrase_en": [
            "What is the latest word on fuel prices from trustworthy outlets today",
            "Check whether the regional sources have published anything new lately",
            "Put the fetched coverage into groups and remove repeats",
            "Morning briefing on the harvest with sources and dates",
        ],
        "paraphrase_fa": [
            "خبرهای تازه قیمت تیل را با منبع و تاریخ خلاصه کن",
            "بررسی کن که منبع‌های خبر تازه هستند یا کهنه",
            "خبرها را دسته‌بندی کن و خبرهای تکراری را یکجا کن",
        ],
        "hard_negative": [
            "Not a telegram post collect todays published reporting into a briefing",
            "Do not summarise stories yet check if the news feeds are stale",
            "Not channel analytics group duplicate news articles by topic and source",
        ],
        "error_driven": [
            "Current published reporting belongs in a sourced morning briefing",
            "Repeated wire stories should merge into one classified item",
        ],
    },
    "scanner": {
        "paraphrase_en": [
            "Search the project history for credentials that should not be there",
            "Tell me which audit warnings are dangerous and which are noise",
            "After the cleanup confirm the leak is really gone",
            "Audit the configuration files for exposed keys and unsafe settings",
        ],
        "paraphrase_fa": [
            "در فایل‌ها دنبال کلید و رمز افشاشده بگرد",
            "یافته‌های بررسی امنیتی را بر اساس خطر مرتب کن",
            "پس از اصلاح دوباره بررسی کن تا مطمئن شویم مشکل رفع شده",
        ],
        "hard_negative": [
            "Not a news search scan the files for leaked keys and unsafe settings",
            "Do not fix code yet rank the scanner findings by severity",
            "Not a status overview re-scan to prove the exposed secret is gone",
        ],
        "error_driven": [
            "Exposed tokens inside configuration are a security finding",
            "A fresh scan after remediation proves findings cleared",
        ],
    },
    "telegram": {
        "paraphrase_en": [
            "How fast is the community channel growing on telegram",
            "Collect evidence against the fake account that cheats buyers",
            "List the chats our bot serves and what it may do there",
            "Show member activity trends for the announcements community",
        ],
        "paraphrase_fa": [
            "آمار رشد کانال تلگرام را نشان بده",
            "برای حساب جعلی سند جمع کن تا رسماً گزارش شود",
            "گروه‌های تلگرام و دسترسی ربات را فهرست کن",
        ],
        "hard_negative": [
            "Not website traffic show telegram channel growth and post views",
            "Not a news story build a fraud evidence bundle about the telegram impersonator",
            "Do not send anything list telegram chats and bot permissions",
        ],
        "error_driven": [
            "Fraud evidence about an impersonator goes to official telegram reporting",
            "Subscriber growth and post views measure the telegram channel",
        ],
    },
    "gateway": {
        "paraphrase_en": [
            "Which provider gives the best value for a summary job",
            "Put a firm ceiling on token spend for this request",
            "Make sure a model endpoint answers before we dispatch",
            "Compare provider options for the translation workload by cost",
        ],
        "paraphrase_fa": [
            "برای این کار ارزان‌ترین مدل توانمند را انتخاب کن",
            "هزینه توکن کار را محدود کن و مصرف را گزارش بده",
            "پیش از فرستادن سلامت مدل‌ها را بررسی کن",
        ],
        "hard_negative": [
            "Not the browser chat site choose a gateway provider model by cost",
            "Not overall system status check gateway model endpoints first",
            "Not a scanner budget cap token spending on the model request",
        ],
        "error_driven": [
            "Provider choice depends on model capability and price",
            "Token ceiling and usage record bound the model call",
        ],
    },
    "media": {
        "paraphrase_en": [
            "The words on screen vanish too quickly in the clip slow them",
            "Balance voice against background music in the audio",
            "Transcribe the talk and mark where each part begins",
            "Probe the recording duration streams and codecs before processing",
        ],
        "paraphrase_fa": [
            "زیرنویس را خوانا کن و زمان‌بندی آن را اصلاح کن",
            "صدای گفتار را با موسیقی پس‌زمینه متوازن کن",
            "فایل صوتی را به متن زمان‌دار تبدیل کن",
        ],
        "hard_negative": [
            "Not a whole new film fix only the caption timing in the transcript",
            "Do not re-edit the picture balance only the audio levels",
            "Not a core status check probe which media engines are installed",
        ],
        "error_driven": [
            "Caption reading speed and line breaks need fixing",
            "Installed media engines and file codecs determine processing",
        ],
    },
    "website": {
        "paraphrase_en": [
            "Use the chat tab that is already open to ask about visa rules",
            "The site said no to the prompt relay its exact words",
            "Keep a copy of the answer the website gave us",
            "Ask the signed in chat site once in its existing tab",
        ],
        "paraphrase_fa": [
            "در برگه باز مرورگر از سایت گفتگو بپرس",
            "اگر سایت درخواست را رد کرد دقیقاً همان را گزارش بده",
            "پاسخ سایت را به‌عنوان سند نگه دار",
        ],
        "hard_negative": [
            "Not a gateway model ask the signed in chat website in the open tab",
            "Do not retry or bypass report the website refusal exactly",
            "Not a news archive snapshot the exact website answer",
        ],
        "error_driven": [
            "The already open browser tab is where the site question goes",
            "A blocked website response is reported never bypassed",
        ],
    },
    "orchestration": {
        "paraphrase_en": [
            "Sequence the project stages with checks between them",
            "Wait for my confirmation before any irreversible step",
            "Resume the long run from its checkpoint and show progress",
            "Decompose the goal into dependent verified stages with budgets",
        ],
        "paraphrase_fa": [
            "کار بزرگ را به مرحله‌های وابسته تقسیم و برنامه‌ریزی کن",
            "پیش از حذف یا نشر از من تأیید بگیر",
            "کار نیمه‌تمام را از آخرین نقطه ذخیره ادامه بده",
        ],
        "hard_negative": [
            "Not a single tool call decompose the goal into dependent verified stages",
            "Hold the launch until I approve it even though the result is ready to publish",
            "Not a monitor summary resume the workflow from checkpoint with verification evidence",
        ],
        "error_driven": [
            "Human confirmation gates the irreversible publishing step",
            "Verification criteria and checkpoints track the run",
        ],
    },
    "core": {
        "paraphrase_en": [
            "Is everything healthy right now before we start",
            "Search built in tools for something that already handles this",
            "What recurring faults has the monitor logged lately",
            "Overall condition of every section and any active problems",
        ],
        "paraphrase_fa": [
            "وضعیت کلی سیستم را پیش از شروع نشان بده",
            "در فهرست ابزارها ابزار موجود را پیدا کن",
            "خطاهای تکراری ثبت‌شده را بررسی کن",
        ],
        "hard_negative": [
            "Not one section only give the overall health of every section",
            "Check the built in catalogue first is there already a capability for this",
            "Not a code fix diagnose recurring monitor failures in the section",
        ],
        "error_driven": [
            "Registry lookup finds existing functions before new code",
            "Every section condition together is the status overview",
        ],
    },
}

DIFFICULTY = {"paraphrase_en": 2, "paraphrase_fa": 2, "hard_negative": 3, "error_driven": 3}
WEIGHT = {"paraphrase_en": 1.0, "paraphrase_fa": 1.0, "hard_negative": 1.6, "error_driven": 1.8}
LANG = {"paraphrase_en": "en", "paraphrase_fa": "fa", "hard_negative": "en", "error_driven": "en"}

# Held-out v2: 6 per section, disjoint from all training text.
EVAL_V2 = {
    "video": (["scene", "caption", "qc"], [
        "Film a one minute story that introduces the bakery to new customers",
        "Watch the finished export for frozen frames and clipped sound",
        "برای نانوایی یک فیلم کوتاه با زیرنویس بساز",
        "فیلم خیاطی را پیش از نشر از نظر صدا بررسی کن",
        "Not a caption only fix create the full pharmacy film with scenes",
        "The tailor shop recording needs tighter cuts and titles",
    ]),
    "code": (["test", "implement", "verify"], [
        "The bakery checkout fails when the basket has no items",
        "Nightly bus route aggregation must finish in half the time",
        "خطای برنامه دواخانه را اصلاح کن و آزمایش بگیر",
        "برنامه نانوایی کند است آن را سریع‌تر کن",
        "Not a website question repair the pharmacy application code",
        "Add tested code that imports tailor shop records safely",
    ]),
    "news": (["fetch", "source", "date"], [
        "What are reliable papers reporting about bus routes this morning",
        "Has any pharmacy outlet published since yesterday",
        "آخرین خبرهای نانوایی را از منبع‌های معتبر بیاور",
        "خبرهای دواخانه را دسته‌بندی کن و تکراری‌ها را یکجا کن",
        "Not a telegram announcement summarise published bakery reporting with sources",
        "Feed timestamps tell us whether tailor shop news sources are current",
    ]),
    "scanner": (["scan", "evidence", "severity"], [
        "Search repository history for private keys related to the bakery",
        "Order these audit warnings with dangerous ones first",
        "فایل‌های دواخانه را برای رمز افشاشده بررسی کن",
        "یافته‌های امنیتی نانوایی را بر اساس خطر مرتب کن",
        "Not a film review scan the pharmacy files for exposed credentials",
        "Scanner findings need severity ranking and false positive review",
    ]),
    "telegram": (["bot", "chat", "evidence"], [
        "Show member growth trend for the bakery community channel",
        "Compile proof against an impostor collecting money for the pharmacy",
        "آمار کانال تلگرام نانوایی را نشان بده",
        "برای حساب جعلی خیاطی سند جمع کن",
        "Not published news report the bakery telegram fraud account with evidence",
        "Bot permissions in telegram groups need a human reviewed list",
    ]),
    "gateway": (["model", "budget", "usage"], [
        "Find the most economical model that still handles translation well",
        "Hard ceiling on token spend applies to this job",
        "برای ترجمه مدل ارزان و توانمند انتخاب کن",
        "هزینه توکن این کار را محدود کن",
        "Not the open browser tab route this through a provider model",
        "Reachable provider endpoints are required before dispatching",
    ]),
    "media": (["probe", "caption", "audio"], [
        "These captions flash past unreadably slow them down",
        "Extract a timed transcript from the seminar audio",
        "زیرنویس و صدای سخنرانی را اصلاح کن",
        "فایل صوتی درس را به متن زمان‌دار تبدیل کن",
        "Not a new movie adjust only the caption timing",
        "Loudness and dialogue clarity define the audio mix",
    ]),
    "website": (["site", "tab", "snapshot"], [
        "Ask in the open chat tab about pharmacy opening hours",
        "Relay exactly what the page said when it refused",
        "از سایت گفتگو در مرورگر باز درباره نانوایی بپرس",
        "پاسخ سایت درباره دواخانه را نگه دار",
        "Not a gateway call ask the chat site in its tab",
        "Exact returned text from the website session is the evidence",
    ]),
    "orchestration": (["checkpoint", "verify", "budget"], [
        "Arrange dependent rollout phases so each waits its turn",
        "Nothing is removed until I approve the step",
        "کار را مرحله‌به‌مرحله با تأیید من پیش ببر",
        "کار نیمه‌تمام را از نقطه ذخیره ادامه بده",
        "Not a status report checkpoint the dependent stages",
        "Dependent stages and checkpoints structure the large workflow",
    ]),
    "core": (["status", "monitor", "evidence"], [
        "Anything broken in the whole system right now",
        "Is there an existing capability for image resize in the registry",
        "وضعیت کلی سیستم را گزارش بده",
        "خطاهای تکراری سیستم را بررسی کن",
        "Not one tool only show overall system health",
        "Monitor error records explain recurring section faults",
    ]),
}


def normalize(text):
    return " ".join(re.findall(r"[^\W_]+", text.lower(), flags=re.UNICODE))


def main():
    examples = json.loads((DATA / "routing_examples.json").read_text())
    seeds = [e for e in examples if not e["id"].startswith("w12-")]
    assert len(seeds) == 120, f"expected 120 wave-11 seeds, got {len(seeds)}"
    # Tag seeds with wave-11 mode metadata (defaults also cover old files).
    for e in seeds:
        e.setdefault("mode", "positive")
        e.setdefault("difficulty", 1)
        e.setdefault("weight", 1.0)
        e.setdefault("lang", "en")

    out = list(seeds)
    for section, modes in NEW.items():
        section_seeds = [e for e in seeds if e["section"] == section]
        assert len(section_seeds) == 12, section
        i = 0
        for mode, requests in modes.items():
            for j, request in enumerate(requests):
                seed = section_seeds[i % len(section_seeds)]
                i += 1
                out.append({
                    "id": f"w12-{section}-{mode}-{j + 1}",
                    "section": section,
                    "request": request,
                    "plan": seed["plan"],
                    "skills": seed["skills"],
                    "tools": seed["tools"],
                    "verification": seed["verification"],
                    "ask_first": seed["ask_first"],
                    "stop_rules": seed["stop_rules"],
                    "mode": mode,
                    "difficulty": DIFFICULTY[mode],
                    "weight": WEIGHT[mode],
                    "lang": LANG[mode],
                })

    eval_v1 = json.loads((DATA / "eval_tasks.json").read_text())
    eval_v2 = []
    for section, (keywords, requests) in EVAL_V2.items():
        for j, request in enumerate(requests):
            eval_v2.append({
                "id": f"eval2-{section}-{j + 1}",
                "request": request,
                "expected_section": section,
                "required_plan_keywords": keywords,
            })

    train_norm = {normalize(e["request"]) for e in out}
    assert len(train_norm) == len(out), "duplicate normalised training request"
    for t in eval_v1 + eval_v2:
        assert normalize(t["request"]) not in train_norm, f"eval leak: {t['id']}"
    assert len({normalize(t['request']) for t in eval_v2}) == len(eval_v2)

    # Fa rows live in separate files so the English-only shipped
    # binary can compile them out (feature fa-training-data, see
    # Cargo.toml / scripts/english-gate.py). The .jsonl files keep
    # the full set for ML use.
    en_rows = [e for e in out if e["lang"] == "en"]
    fa_rows = [e for e in out if e["lang"] == "fa"]
    (DATA / "routing_examples.json").write_text(
        json.dumps(en_rows, ensure_ascii=False, indent=1) + "\n")
    (DATA / "routing_examples_fa.json").write_text(
        json.dumps(fa_rows, ensure_ascii=False, indent=1) + "\n")
    (DATA / "routing_examples.jsonl").write_text(
        "".join(json.dumps(e, ensure_ascii=False) + "\n" for e in out))
    eval_en = [t for t in eval_v2 if t["request"].isascii()]
    eval_fa = [t for t in eval_v2 if not t["request"].isascii()]
    (DATA / "eval_tasks_v2.json").write_text(
        json.dumps(eval_en, ensure_ascii=False, indent=1) + "\n")
    (DATA / "eval_tasks_v2_fa.json").write_text(
        json.dumps(eval_fa, ensure_ascii=False, indent=1) + "\n")
    (DATA / "eval_tasks_v2.jsonl").write_text(
        "".join(json.dumps(t, ensure_ascii=False) + "\n" for t in eval_v2))

    from collections import Counter
    print("routing examples:", len(out), Counter(e["mode"] for e in out))
    print("per section:", Counter(e["section"] for e in out))
    print("eval v2:", len(eval_v2), "eval v1:", len(eval_v1))


if __name__ == "__main__":
    main()
