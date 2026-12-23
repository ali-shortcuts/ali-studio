//! Native CLI for one guest website-chat round-trip through the
//! website crate's CDP client. Additive to the unified binary (its
//! MCP `website_chat` tool uses the same library path).
//!
//! Usage:
//!   website-chat <site> <prompt...> [--debug-port=9222]
//!                [--evidence-dir=DIR] [--reply-timeout-secs=120]
//!   website-chat sites
//!
//! Expects Chromium already running headless with
//! `--remote-debugging-port=<debug-port>`. Prints evidence JSON;
//! exit 0 only when a reply was proven, 1 on any fail-closed or
//! site-refused outcome (evidence JSON still printed).
use std::path::PathBuf;
use std::time::Duration;
use unified_website::{sites, website_chat_evidence, ChatOptions};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "help" || args[0] == "--help" {
        println!("website-chat <site> <prompt...> [--debug-port=9222] [--evidence-dir=DIR] [--reply-timeout-secs=120]");
        println!("website-chat sites");
        return;
    }
    if args[0] == "sites" {
        println!("{}", serde_json::to_string_pretty(&sites()).unwrap());
        return;
    }
    let site = args[0].clone();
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
