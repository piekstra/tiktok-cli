//! `tiktok social tools|call`: TikTok's Social MCP server, read-only.

use pk_cli_core::{output, CliError};
use serde_json::{json, Map, Value};

use super::{one_line, Ctx};
use crate::cli::SocialCmd;

pub fn run(ctx: &Ctx, cmd: &SocialCmd) -> Result<(), CliError> {
    match cmd {
        SocialCmd::Tools => tools(ctx),
        SocialCmd::Call { tool, data } => call(ctx, tool, data.as_deref()),
    }
}

/// Whether a tool only reads: TikTok names its reads `…_get`.
pub fn reads(tool: &str) -> bool {
    tool.ends_with("_get")
}

fn tools(ctx: &Ctx) -> Result<(), CliError> {
    let parts = ctx.parts()?;
    let social = ctx.social(&parts)?;
    let tools: Vec<Value> = social
        .tools()?
        .into_iter()
        .map(|t| {
            json!({
                "name": t["name"],
                "reads": reads(t["name"].as_str().unwrap_or("")),
                "description": t["description"],
                "input_schema": t["inputSchema"],
            })
        })
        .collect();
    output::emit(ctx.json(), "social-tools", json!({ "tools": tools }), |v| {
        for t in v["tools"].as_array().into_iter().flatten() {
            let args: Vec<&str> = t["input_schema"]["properties"]
                .as_object()
                .map(|p| p.keys().map(String::as_str).collect())
                .unwrap_or_default();
            println!(
                "{}{}  ({})",
                t["name"].as_str().unwrap_or("-"),
                if t["reads"] == true { "" } else { " [writes]" },
                args.join(", ")
            );
            if let Some(d) = t["description"].as_str() {
                println!("    {}", one_line(d, 110));
            }
        }
    });
    Ok(())
}

fn call(ctx: &Ctx, tool: &str, data: Option<&str>) -> Result<(), CliError> {
    if !reads(tool) {
        return Err(CliError::Usage(format!(
            "`{tool}` is not a read: only tools named `…_get` are called; replies go through \
             `{}`",
            crate::cmd("comments reply")
        )));
    }
    let args: Map<String, Value> = match data {
        None => Map::new(),
        Some(d) => match serde_json::from_str::<Value>(d) {
            Ok(Value::Object(m)) => m,
            _ => return Err(CliError::Usage("--data takes a JSON object".into())),
        },
    };
    let parts = ctx.parts()?;
    let social = ctx.social(&parts)?;
    let answer = social.call(tool, args)?;
    output::json(&answer);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reads_pass_through() {
        assert!(reads("account_user_comment_list_get"));
        assert!(!reads("account_user_comment_reply_create"));
        assert!(!reads("account_user_comment_like_update"));
    }
}
