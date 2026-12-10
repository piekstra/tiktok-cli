//! `tiktok api <METHOD> <PATH> [--query k=v] [--data JSON]`: one request to
//! TikTok's API as the signed-in account. The path is relative to
//! https://open.tiktokapis.com; a full URL is refused, so the token never
//! travels elsewhere.

use pk_cli_core::transport::HttpRequest;
use pk_cli_core::{confirm, output, CliError};
use serde_json::Value;

use super::Ctx;
use crate::cli::ApiCmd;

pub fn run(ctx: &Ctx, a: &ApiCmd) -> Result<(), CliError> {
    let method = a.api.parsed_method()?.as_str().to_string();
    let body = a.api.parsed_body()?;
    if !a.api.path.starts_with('/') {
        return Err(CliError::Usage(
            "the path starts with `/` and is relative to https://open.tiktokapis.com \
             (`/v2/user/info/`)"
                .into(),
        ));
    }
    let query = a
        .query
        .iter()
        .map(|q| {
            q.split_once('=')
                .filter(|(k, _)| !k.is_empty())
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .ok_or_else(|| CliError::Usage(format!("--query `{q}` is not name=value")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if method != "GET" {
        confirm::gate(
            &ctx.common,
            a.force,
            &format!("Send {method} {}?", a.api.path),
        )?;
    }
    let parts = ctx.parts()?;
    let session = ctx.session(&parts)?;
    let url = session.url(&a.api.path);
    let text = body.as_ref().map(Value::to_string);
    let pairs: Vec<(&str, String)> = query.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    let resp = session.send(|| {
        let r = HttpRequest::new(method.clone(), url.clone()).query(&pairs);
        match &text {
            Some(t) => r
                .header("Content-Type", "application/json; charset=UTF-8")
                .body(t.clone()),
            None => r,
        }
    })?;
    match serde_json::from_str::<Value>(&resp.body) {
        Ok(v) => output::json(&v),
        Err(_) => println!("{}", resp.body),
    }
    Ok(())
}
