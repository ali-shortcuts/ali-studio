//! Native CLI for one guest website-chat round-trip through the
//! website crate's CDP client. Additive to the unified binary (its
//! MCP `website_chat` tool uses the same library path).
//!
//! Usage:
//!   website-chat models            guest routes + commands (JSON)
//!   website-chat sites             all sites with mapped state
//!   website-chat <site|website:site> <prompt...>
//!                [--debug-port=9222] [--evidence-dir=DIR]
//!                [--reply-timeout-secs=120]
//!
//! Guest models are `website:duckai` and `website:gemma` (no
//! account). Expects the one already-open (or dedicated-profile)
//! Chromium reachable over loopback CDP (`--remote-debugging-port`,
//! default 9222); never start a second browser/profile. Prints
//! evidence JSON; exit 0 only when a reply was proven, 1 on any
//! fail-closed or site-refused outcome, 2 on usage errors.
use std::path::PathBuf;
use std::time::Duration;
use unified_website::ops::{
    resolve_guest_model_route, website_command_discovery, website_discovery_help,
};
use unified_website::{sites, website_chat_evidence, ChatOptions};

fn print_help() {
    println!("website-chat models");
    println!("website-chat sites");
    println!(
        "website-chat <site|website:site> <prompt...> \
         [--debug-port=9222] [--evidence-dir=DIR] [--reply-timeout-secs=120]"
    );
    print!("{}", website_discovery_help());
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "help" | "--help" | "-h") {
        print_help();
        return;
    }
    match args[0].as_str() {
        "models" | "routes" | "commands" => {
            println!(
                "{}",
                serde_json::to_string_pretty(&website_command_discovery()).unwrap()
            );
            return;
        }
        "sites" => {
            println!("{}", serde_json::to_string_pretty(&sites()).unwrap());
            return;
        }
        _ => {}
    }
    // Accept a model id (website:duckai) or bare site; known
    // fail-closed sites refuse with their exact code/reason instead
    // of a bare unknown-model error, before any browser contact.
    let route = match resolve_guest_model_route(&args[0]) {
        Ok(route) => route,
        Err(refusal) => {
            eprintln!("website-chat: {refusal}");
            std::process::exit(if refusal.known_site.is_some() { 1 } else { 2 });
        }
    };
    let site = route.site.to_string();
    let mut options = ChatOptions::default();
    let mut prompt_parts: Vec<String> = Vec::new();
    for arg in &args[1..] {
        if let Some(v) = arg.strip_prefix("--debug-port=") {
            options.debug_port = v.parse().unwrap_or_else(|_| {
                eprintln!("invalid --debug-port: {v}");
                std::process::exit(2);
            });
        } else if let Some(v) = arg.strip_prefix("--evidence-dir=") {
            options.evidence_dir = Some(PathBuf::from(v));
        } else if let Some(v) = arg.strip_prefix("--reply-timeout-secs=") {
            let secs: u64 = v.parse().unwrap_or_else(|_| {
                eprintln!("invalid --reply-timeout-secs: {v}");
                std::process::exit(2);
            });
            options.reply_timeout = Duration::from_secs(secs);
        } else {
            prompt_parts.push(arg.clone());
        }
    }
    let prompt = prompt_parts.join(" ");
    if prompt.trim().is_empty() {
        eprintln!("website-chat: no prompt given\n");
        print_help();
        std::process::exit(2);
    }
    match website_chat_evidence(&site, &prompt, None, &options) {
        Ok(evidence) => {
            println!("{}", serde_json::to_string_pretty(&evidence).unwrap());
        }
        Err(e) => {
            // Evidence JSON (if an evidence dir was given) is already
            // written by the library; surface the exact failure.
            eprintln!("website-chat failed: {e}");
            std::process::exit(1);
        }
    }
}
