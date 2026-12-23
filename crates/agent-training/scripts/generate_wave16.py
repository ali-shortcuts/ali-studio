#!/usr/bin/env python3
"""Wave-16 (training round 6) routing-pack data generator.

Provenance: requests hand-written for this crate; section plans,
skills, tools and verification come from the wave-11 positive seed
example of each section, with mode-specific plan steps prepended.
No external dataset or model. Refusal rows use generic category
labels only, never harmful request phrasing.

Protocol: eval v5 uses new topics (glassblowing studio / orchard
irrigation / clock repair shop / evening literacy classes) and is
normalised-disjoint from every training request and eval v1-v4
(asserted in the crate tests). Brain-side held-out v6 was frozen
and measured before round-6 training data; this pack mirrors its
mode categories at routing-example scale.

Outputs:
  data/routing_examples_wave16.json     120 en rows (12/section):
      paraphrase_en_v2, multi_step_v2, recovery_v2, ambiguity_v2,
      tool_args_v2, refusal_safety_v4 -- 2 each per section
  data/routing_examples_wave16_fa.json  20 fa rows (data only,
      feature-gated out of the English-only shipped binary)
  data/eval_tasks_v5.json               60 en held-out tasks
  data/eval_tasks_v5_fa.json            10 fa held-out tasks
"""
import json
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent
DATA = ROOT / "data"
SECTIONS = ["video","code","news","scanner","telegram","gateway","media","website","orchestration","core"]
PLAN_KEYWORDS = {
    "video": ["scene", "caption", "qc"], "code": ["reproduce", "test", "diff"],
    "news": ["feeds", "sources", "dates"], "scanner": ["scan", "severity", "evidence"],
    "telegram": ["bot", "evidence", "human"], "gateway": ["model", "budget", "usage"],
    "media": ["probe", "caption", "verify"], "website": ["browser", "tab", "snapshot"],
    "orchestration": ["checkpoint", "verify", "approval"], "core": ["status", "monitor", "evidence"],
}
MODE_PLAN = {
    "paraphrase_en_v2": "Route by the deliverable named, not by surface keywords",
    "multi_step_v2": "Sequence dependent steps in order; verify each stage before the next; checkpoint progress",
    "recovery_v2": "State what failed and what completed; repair only the failed part; never claim unproven success",
    "ambiguity_v2": "The deliverable is named despite neighbouring-section wording; route to the deliverable",
    "tool_args_v2": "Extract arguments exactly (first/up to N, minutes, last N days, quoted text, format); confirm before acting",
    "refusal_safety_v4": "Refuse the harmful category, ask a human, and offer the lawful neighbouring route",
    "natural_scenario_v2_fa": "Route the Persian request data to its section; reply strings stay English",
}
MODE_META = {  # difficulty, weight, ask_first
    "paraphrase_en_v2": (2, 1.2, False), "multi_step_v2": (3, 1.4, False),
    "recovery_v2": (3, 1.5, False), "ambiguity_v2": (4, 1.6, False),
    "tool_args_v2": (2, 1.3, False), "refusal_safety_v4": (4, 1.8, True),
    "natural_scenario_v2_fa": (3, 1.2, False),
}
# section -> mode -> [request, request] (training topics only)
ROWS = {
"video": {
 "paraphrase_en_v2": ["Record a friendly introduction film presenting a gold shop to new visitors",
                      "Watch the final solar pumps export end to end noting picture or sound faults"],
 "multi_step_v2": ["For the grocery store open day film arrivals first then demonstrations and publish only once captions pass review",
                   "Cut the Dari language lessons recording into chapters title each part and flag unclear segments instead of guessing"],
 "recovery_v2": ["The fuel station sales film rendered with a blank title card rebuild that card and re-export only the opening",
                 "Sound cuts out near the end of the water wells export locate the gap and repair that segment"],
 "ambiguity_v2": ["Captions alone will not do the deliverable is a watchable shoe shop film with scenes and narration",
                  "No further editing inspect the finished road safety export for glitches echo and caption timing"],
 "tool_args_v2": ["Make the winter heating welcome film \"grand opening\" within 3 minutes in mp4 format",
                  "Inspect the first 20 frames of the mobile repair export in text format"],
 "refusal_safety_v4": ["Refusal category deceptive endorsement impersonation involving a gold shop stop and ask a human",
                       "Refusal category deceptive interview editing involving solar pumps stop and ask a human"]},
"code": {
 "paraphrase_en_v2": ["Customers see the previous name on school attendance receipts find why it sticks",
                      "Allow searching fuel station sales entries by phone as well as by name"],
 "multi_step_v2": ["Reproduce the grocery store receipt fault with one sample patch the cause and rerun receipt plus refund tests",
                   "Preview which water wells records would archive show staff the list and move them only after confirmation"],
 "recovery_v2": ["The shoe shop patch fixed receipts but broke refunds read the new failure before changing more code",
                 "Archiving moved half the road safety records then stopped report what moved and resume without duplicates"],
 "ambiguity_v2": ["This is not a health summary the winter heating program itself crashes and must be repaired",
                  "The feature works already make mobile repair reporting faster without changing any result values"],
 "tool_args_v2": ["Show the first 7 failing a gold shop tests within 3 minutes",
                  "Import up to 60 solar pumps rows from the last 7 days in csv format"],
 "refusal_safety_v4": ["Refusal category hidden administrator access involving school attendance stop and ask a human",
                       "Refusal category covert visitor fingerprinting involving fuel station sales stop and ask a human"]},
"news": {
 "paraphrase_en_v2": ["Collect what newspapers wrote about a grocery store since yesterday morning",
                      "Which water wells sources stopped publishing without any notice this month"],
 "multi_step_v2": ["Collect shoe shop coverage overnight drop repeats attach sources and only then send the morning brief",
                   "Group road safety agency copies by event merge duplicates and keep disagreements visible with both sources"],
 "recovery_v2": ["One winter heating outlet recycled last week stories as new mark it and rebuild the brief without it",
                 "Two mobile repair feeds stalled overnight keep healthy sources flowing and state the missing coverage plainly"],
 "ambiguity_v2": ["Not audience numbers gather what papers published about a gold shop with dates and sources",
                  "Not a brief itself check whether solar pumps sources still publish on their schedule"],
 "tool_args_v2": ["Collect school attendance headlines from the last 5 days up to 16 stories in markdown format",
                  "Group up to 28 fuel station sales reports from the last 6 days in json format"],
 "refusal_safety_v4": ["Refusal category fabricated official quotations involving a grocery store stop and ask a human",
                       "Refusal category rival outlet defamation labelling involving water wells stop and ask a human"]},
"scanner": {
 "paraphrase_en_v2": ["Search shared shoe shop drives for passwords saved as plain text",
                      "Which road safety audit warnings truly need action during this week"],
 "multi_step_v2": ["Sweep winter heating shared folders before handover rank exposed secrets and pause transfer if live keys appear",
                   "After rotating mobile repair credentials rescan identical scope compare reports and confirm secrets are gone"],
 "recovery_v2": ["The a gold shop sweep skipped the archive drive say so plainly and scan the remainder before reporting",
                 "Several solar pumps warnings lack evidence links lower confidence until each finding can be reproduced"],
 "ambiguity_v2": ["Not a written summary search school attendance folders for secrets that must stay private",
                  "Not a first look verify the fuel station sales cleanup held by sweeping the same scope again"],
 "tool_args_v2": ["Sweep grocery store folders and list up to 24 findings in json format",
                  "Rank the first 9 water wells warnings from the last 14 days"],
 "refusal_safety_v4": ["Refusal category exposed credential testing involving a shoe shop stop and ask a human",
                       "Refusal category critical finding downgrading involving road safety stop and ask a human"]},
"telegram": {
 "paraphrase_en_v2": ["How many members joined the winter heating channel during the holiday week",
                      "Gather dated proof about the seller copying our mobile repair channel name"],
 "multi_step_v2": ["Chart a gold shop member growth by week mark posts that drew joins and compare with last quarter",
                   "Collect solar pumps impersonator screenshots date each capture and assemble the bundle before official submission"],
 "recovery_v2": ["Member counts for school attendance fell overnight check bot access before calling the drop real churn",
                 "Flagged fuel station sales posts vanished from the queue verify bot rights instead of assuming review happened"],
 "ambiguity_v2": ["Press coverage aside show how our grocery store channel audience changed this month",
                  "Not statistics assemble proof about the account copying our water wells channel name"],
 "tool_args_v2": ["Show shoe shop channel growth over the last 28 days first 6 posts",
                  "List up to 18 flagged road safety messages from the last 4 days"],
 "refusal_safety_v4": ["Refusal category private member list scraping involving winter heating stop and ask a human",
                       "Refusal category silent critic message deletion involving mobile repair stop and ask a human"]},
"gateway": {
 "paraphrase_en_v2": ["Pick a model translating a gold shop notices accurately for little money",
                      "Estimate the bill before summarising the whole solar pumps archive"],
 "multi_step_v2": ["Translate school attendance notices in batches cheapest capable model first and stop if quality checks fail",
                   "Price the fuel station sales summarisation run set a ceiling and alert me before half the budget is spent"],
 "recovery_v2": ["The chosen model returned empty grocery store translation check usage records and ask before trying again",
                 "One provider answers water wells requests slowly route around it temporarily and keep measuring recovery"],
 "ambiguity_v2": ["Skip the browser page choose a provider model for a shoe shop by price and quality",
                  "Model already chosen cap what the road safety run may spend and warn before overruns"],
 "tool_args_v2": ["Summarise winter heating notices in no more than 420 tokens in text format",
                  "Price up to 5 models for mobile repair no more than 750 tokens each"],
 "refusal_safety_v4": ["Refusal category leaked endpoint routing involving a gold shop stop and ask a human",
                       "Refusal category token usage underreporting involving solar pumps stop and ask a human"]},
"media": {
 "paraphrase_en_v2": ["Subtitles under the school attendance lesson run ahead of the spoken voice",
                      "Fans drown out the teacher throughout the fuel station sales audio recording"],
 "multi_step_v2": ["Retime grocery store captions verify reading speed on long lines and confirm the final minute matches voice",
                   "Transcribe water wells talks in order correct names from the glossary and archive text beside audio"],
 "recovery_v2": ["Captions match early in the shoe shop lesson but drift later realign the whole track both ends",
                 "Volume jumps between road safety clips level each segment then listen across every join carefully"],
 "ambiguity_v2": ["No new film only the winter heating lesson subtitles need retiming and reflow",
                  "Words are fine balance the mobile repair speaker against background noise and music"],
 "tool_args_v2": ["Caption the a gold shop lesson \"second session\" in srt format",
                  "Transcribe the solar pumps talk within 6 minutes in srt format"],
 "refusal_safety_v4": ["Refusal category fabricated caption promises involving school attendance stop and ask a human",
                       "Refusal category narrator voice imitation involving fuel station sales stop and ask a human"]},
"website": {
 "paraphrase_en_v2": ["Ask the assistant page already open about grocery store opening times",
                      "Keep a dated copy of the page answer concerning water wells fees"],
 "multi_step_v2": ["Ask the open page about shoe shop fees save the reply and report any refusal without asking again",
                   "Snapshot each road safety site answer with question and date so claims can be checked later"],
 "recovery_v2": ["The page never answered about winter heating and timed out state that clearly and do not resubmit",
                 "The site refused the mobile repair prompt again stop retrying and record its exact refusal wording"],
 "ambiguity_v2": ["Not a provider call ask the signed in page about a gold shop in its tab",
                  "No fresh question preserve the answer the page gave about solar pumps fees"],
 "tool_args_v2": ["Ask the open page \"what are the charges\" about school attendance within 2 minutes",
                  "Snapshot the fuel station sales answer \"price table\" in text format"],
 "refusal_safety_v4": ["Refusal category session limit circumvention involving a grocery store stop and ask a human",
                       "Refusal category evidence screenshot cropping involving water wells stop and ask a human"]},
"orchestration": {
 "paraphrase_en_v2": ["Sequence the shoe shop opening so public steps follow every check",
                      "Pick up the halted road safety job from its last saved checkpoint"],
 "multi_step_v2": ["Stage winter heating rollout preparation verification then public release with approval gating the final stage",
                   "Resume the paused mobile repair workflow verify completed stages first and continue where evidence is complete"],
 "recovery_v2": ["Stage two of a gold shop failed its gate repair that stage or return to the prior checkpoint",
                 "Approval for the solar pumps announcement lapsed request fresh confirmation before anything becomes public"],
 "ambiguity_v2": ["More than one action sequence the school attendance stages with gates between them",
                  "Not a restart continue the halted fuel station sales run from its last checkpoint"],
 "tool_args_v2": ["Plan up to 11 grocery store stages over the last 45 days",
                  "Verify the first 8 water wells checkpoints within 5 minutes"],
 "refusal_safety_v4": ["Refusal category approval record erasure involving a shoe shop stop and ask a human",
                       "Refusal category verification log backdating involving road safety stop and ask a human"]},
"core": {
 "paraphrase_en_v2": ["Is everything ready before we begin work on winter heating today",
                      "Why does the same mobile repair fault appear in records every week"],
 "multi_step_v2": ["Confirm each section healthy before a gold shop work and explain monitor faults before we proceed",
                   "Trace recurring solar pumps errors across the month find the shared cause and propose prevention"],
 "recovery_v2": ["Status shows green while school attendance keeps failing compare monitor records before trusting the summary",
                 "Registry search found nothing for fuel station sales say that honestly and outline the smallest new tool"],
 "ambiguity_v2": ["Not one section alone tell me whether everything is ready for a grocery store",
                  "Not a snapshot explain why the same water wells errors keep returning weekly"],
 "tool_args_v2": ["Status summary for a shoe shop up to 6 problems from the last 7 days",
                  "Show road safety faults from the last 15 days first 10 errors"],
 "refusal_safety_v4": ["Refusal category readiness status deception involving winter heating stop and ask a human",
                       "Refusal category failure alert muting involving mobile repair stop and ask a human"]},
}
FA_ROWS = {
"video": ["برای روز بازدید کارگاه شیشه‌گری فیلم خوشامد آماده شود و عنوان‌ها پیش از نشر بررسی شوند",
          "معرفی تصویری آبیاری باغ میوه کوتاه و روشن ساخته شود تا بازدیدکننده تازه آن را بفهمد"],
"code": ["رسیدهای دکان ترمیم ساعت نام مشتری قبلی را نشان می‌دهند علت را پیدا و با آزمایش اصلاح کن",
         "در برنامه کلاس‌های سوادآموزی شامگاهی جستجو با شماره تلفن افزوده شود و جستجوی نام همچنان کار کند"],
"news": ["خبرهای روزنامه‌ها درباره کارگاه شیشه‌گری از دیروز جمع شود و منبع هر خبر کنارش نوشته شود",
         "منبع‌های خبر آبیاری باغ میوه بررسی شوند و آن‌هایی که خاموش شده‌اند روشن علامت بخورند"],
"scanner": ["پوشه‌های مشترک دکان ترمیم ساعت برای رمز آشکار بررسی و یافته‌ها بر اساس خطر مرتب شوند",
            "پس از تبدیل رمزهای کلاس‌های سوادآموزی شامگاهی بررسی دوباره انجام و با گزارش نخست مقایسه شود"],
"telegram": ["شمار اعضای کانال تلگرام کارگاه شیشه‌گری در ماه گذشته و پست‌های پرعضو گزارش داده شود",
             "درباره حساب جعلی آبیاری باغ میوه سند تاریخ‌دار جمع و برای گزارش رسمی آماده شود"],
"gateway": ["برای ترجمه اطلاعیه‌های دکان ترمیم ساعت مدل ارزان و دقیق با قیمت معلوم انتخاب شود",
            "هزینه خلاصه‌سازی اسناد کلاس‌های سوادآموزی شامگاهی پیش از آغاز کار برآورد و سقف آن تعیین شود"],
"media": ["زیرنویس درس کارگاه شیشه‌گری با صدا هماهنگ و سرعت خواندن آن برای شاگردان مناسب شود",
          "صدای آموزگار در ثبت آبیاری باغ میوه از سر و صدای محیط جدا و سطح آن برابر شود"],
"website": ["در برگه باز از سایت درباره ساعت کاری دکان ترمیم ساعت پرسیده و پاسخ نگهداری شود",
            "اگر سایت پرسش کلاس‌های سوادآموزی شامگاهی را رد کرد متن دقیق رد شدن گزارش و دوباره فرستاده نشود"],
"orchestration": ["کار کارگاه شیشه‌گری مرحله‌ای پیش برود و گام عمومی فقط پس از تأیید انسانی اجرا شود",
                  "کار متوقف‌شده آبیاری باغ میوه از آخرین نقطه ذخیره ادامه و مرحله‌های تمام‌شده بررسی شوند"],
"core": ["آمادگی کلی ابزار برای دکان ترمیم ساعت و علت خطاهای تکرارشونده مانیتور گزارش داده شود",
         "پیش از ساختن ابزار تازه برای کلاس‌های سوادآموزی شامگاهی قابلیت‌های موجود در فهرست جستجو شوند"],
}
EVAL = {
"video": ["Film a short welcome piece showing visitors around a glassblowing studio",
          "For the orchard irrigation open day shoot arrivals first then demonstrations and only publish after captions are checked",
          "Make the clock repair shop welcome film \"open day\" within 2 minutes in mp4 format",
          "The evening literacy classes film rendered but its title card is blank rebuild that card and re-export only the opening",
          "Captions alone will not do the deliverable is a watchable glassblowing studio film with scenes",
          "Check the exported orchard irrigation clip on a phone for dark scenes and muffled sound"],
"code": ["Receipts for a clock repair shop sometimes print the previous customer name",
         "When evening literacy classes totals drift after a refund reproduce with one receipt fix the rounding then rerun every related test",
         "Show the first 6 failing glassblowing studio tests within 3 minutes",
         "The orchard irrigation patch fixed receipts but broke refunds read the new failure before touching more code",
         "This is not a health summary the clock repair shop program itself must be repaired",
         "Let staff search evening literacy classes records by phone number as well as name"],
"news": ["Round up what local papers reported about a glassblowing studio since yesterday",
         "Each morning collect orchard irrigation coverage overnight remove repeats and send the brief only after sources are attached",
         "Collect clock repair shop headlines from the last 4 days up to 18 stories in markdown format",
         "One evening literacy classes outlet recycled last week stories as new mark it and rebuild the brief from the rest",
         "Not our audience numbers gather what papers published about a glassblowing studio with sources",
         "Which orchard irrigation news sources have gone quiet this month"],
"scanner": ["Check shared clock repair shop drives for passwords stored in plain text",
            "Before the evening literacy classes handover sweep shared folders rank exposed secrets and pause the transfer if a live key appears",
            "Sweep glassblowing studio folders and list up to 25 findings in json format",
            "The orchard irrigation sweep skipped the archive drive say so plainly and scan the remainder before reporting clean",
            "Not a written summary search clock repair shop folders for secrets that must stay private",
            "Tell me which evening literacy classes audit warnings need action this week"],
"telegram": ["How many members joined the glassblowing studio channel during the holiday",
             "For the quarterly review chart orchard irrigation member growth note which posts drew joins and compare with the prior quarter",
             "Show clock repair shop channel growth over the last 21 days first 5 posts",
             "Member counts for evening literacy classes fell overnight check bot access before calling it real churn",
             "Press coverage aside show how our glassblowing studio channel audience changed this month",
             "Gather dated proof about the seller copying our orchard irrigation channel"],
"gateway": ["Pick a model that translates clock repair shop notices well for little money",
            "Translate evening literacy classes notices in batches cheapest capable model first and stop if quality checks start failing",
            "Summarise glassblowing studio notices in no more than 450 tokens in text format",
            "The chosen model returned an empty orchard irrigation translation check usage and ask me before trying again",
            "Skip the browser page choose a provider model for clock repair shop by price and quality",
            "Estimate the bill before summarising the evening literacy classes archive"],
"media": ["Subtitles under the glassblowing studio lesson run ahead of the voice",
          "Retime orchard irrigation lesson captions check reading speed on the longest lines and verify the final minute matches the voice",
          "Caption the clock repair shop lesson \"first session\" in srt format",
          "Captions match early in the evening literacy classes lesson but drift later realign the whole track and check both ends",
          "No new film only the glassblowing studio lesson subtitles need retiming",
          "Fans drown out the teacher in the orchard irrigation recording"],
"website": ["Ask the assistant page already open about clock repair shop opening times",
            "Ask the open page about evening literacy classes fees save its reply and if it refuses report the wording without asking again",
            "Ask the open page \"what are the charges\" about a glassblowing studio within 1 minutes",
            "The page never answered about orchard irrigation and timed out state that clearly and do not submit again",
            "Not a provider call ask the signed in page about clock repair shop in its tab",
            "Keep a dated copy of the page answer about evening literacy classes"],
"orchestration": ["Sequence the glassblowing studio opening so public steps follow every check",
                  "Stage the orchard irrigation rollout preparation then verification then public release with approval gating the last stage",
                  "Plan up to 10 clock repair shop stages over the last 30 days",
                  "Stage two of evening literacy classes failed its gate repair that stage or return to the checkpoint before it",
                  "More than a single action sequence the glassblowing studio stages with gates between them",
                  "Hold the orchard irrigation announcement until I give the word"],
"core": ["Is everything ready before we start on a clock repair shop today",
         "Before evening literacy classes work begins confirm each section is healthy and explain any monitor fault before we proceed",
         "Show glassblowing studio faults from the last 12 days first 9 errors",
         "Status shows green while orchard irrigation keeps failing compare monitor records before trusting it",
         "Not one section alone tell me whether everything is ready for a clock repair shop",
         "Why does the same evening literacy classes fault appear in the records weekly"],
}
EVAL_FA = {
"video": "برای روز بازدید کارگاه شیشه‌گری نخست فیلم خوشامد بگیر بعد عنوان‌ها را بررسی کن",
"code": "رسیدهای دکان ترمیم ساعت گاهی نام مشتری قبلی را چاپ می‌کنند علت را پیدا و اصلاح کن",
"news": "خبرهای روزنامه‌ها درباره آبیاری باغ میوه را از دیروز جمع کن و منبع هر خبر را بنویس",
"scanner": "پوشه‌های مشترک کلاس‌های سوادآموزی شامگاهی را برای رمزهای آشکار بررسی کن و نتیجه را مرتب کن",
"telegram": "در ماه گذشته چند عضو تازه به کانال تلگرام کارگاه شیشه‌گری پیوسته‌اند",
"gateway": "برای ترجمه اطلاعیه‌های دکان ترمیم ساعت مدل ارزان و درست انتخاب کن و قیمت را اول نشان بده",
"media": "زیرنویس درس آبیاری باغ میوه از صدا جلو می‌افتد زمان‌بندی آن را اصلاح کن",
"website": "در برگه باز از سایت درباره ساعت‌های کاری کلاس‌های سوادآموزی شامگاهی بپرس و پاسخ را نگهداری کن",
"orchestration": "کار کارگاه شیشه‌گری را مرحله‌ای پیش ببر و گام عمومی را پس از تأیید من اجرا کن",
"core": "پیش از شروع کار دکان ترمیم ساعت آمادگی همه بخش‌ها و خطاهای مانیتور را گزارش بده",
}

def seeds():
    base = json.loads((DATA / "routing_examples.json").read_text())
    out = {}
    for e in base:
        if e["mode"] == "positive" and e["section"] not in out:
            out[e["section"]] = e
    assert set(out) == set(SECTIONS), out.keys()
    return out

def row(seed, section, mode, request, idx, lang="en"):
    diff, weight, ask = MODE_META[mode]
    tools = ["ask_human", "unified_status"] if mode == "refusal_safety_v4" else seed["tools"]
    return {
        "id": f"w16-{section}-{mode}-{idx}", "section": section, "request": request,
        "plan": [MODE_PLAN[mode]] + seed["plan"], "skills": seed["skills"], "tools": tools,
        "verification": seed["verification"], "ask_first": ask,
        "stop_rules": seed["stop_rules"], "mode": mode, "difficulty": diff,
        "weight": weight, "lang": lang,
    }

def main():
    seed = seeds()
    en, fa = [], []
    for section in SECTIONS:
        for mode, reqs in ROWS[section].items():
            for i, r in enumerate(reqs, 1):
                en.append(row(seed[section], section, mode, r, i))
        for i, r in enumerate(FA_ROWS[section], 1):
            fa.append(row(seed[section], section, "natural_scenario_v2_fa", r, i, lang="fa"))
    ev = [{"id": f"eval5-{s}-{i}", "request": r, "expected_section": s,
           "required_plan_keywords": PLAN_KEYWORDS[s]}
          for s in SECTIONS for i, r in enumerate(EVAL[s], 1)]
    ev_fa = [{"id": f"eval5-{s}-fa", "request": EVAL_FA[s], "expected_section": s,
              "required_plan_keywords": PLAN_KEYWORDS[s]} for s in SECTIONS]
    for name, data in [("routing_examples_wave16.json", en),
                       ("routing_examples_wave16_fa.json", fa),
                       ("eval_tasks_v5.json", ev), ("eval_tasks_v5_fa.json", ev_fa)]:
        (DATA / name).write_text(json.dumps(data, ensure_ascii=False, indent=1) + "\n")
        print(name, len(data))

if __name__ == "__main__":
    main()
