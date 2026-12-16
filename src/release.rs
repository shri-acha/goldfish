use std::path::Path;

use anyhow::{Context, Result};
use goldfish::policy::{Policy, Release};
use serde::Deserialize;
use toml::Spanned;

use crate::repository;

#[derive(Deserialize)]
struct ReleaseHistory {
    releases: Spanned<Vec<Spanned<String>>>,
}

pub fn record(root: &Path, mut version: Release) -> Result<()> {
    let updated = repository::edit_policy(root, |mut text| {
        let policy = Policy::parse(&text)?;
        version = policy.release_line(&version);
        policy.validate_target(&version)?;
        if policy.releases.contains(&version) {
            return Ok(None);
        }

        let history: ReleaseHistory = toml::from_str(&text)?;
        append(&mut text, &history.releases, &version);
        Policy::parse(&text).with_context(|| format!("record release {version}"))?;
        Ok(Some(text))
    })?;
    if updated {
        println!("Recorded release {version} in goldfish.toml");
    } else {
        println!("Release {version} is already recorded in goldfish.toml");
    }
    Ok(())
}

fn append(text: &mut String, releases: &Spanned<Vec<Spanned<String>>>, version: &Release) {
    // Edit just the array using TOML's spans so other keys and comments stay in place.
    let array = releases.span();
    let close = array.end - 1;
    let last = releases.get_ref().last().map(Spanned::span);
    let after_last = last.as_ref().map_or(array.start + 1, |span| span.end);

    if let Some((before_close, closing_indent)) = text[after_last..close].rsplit_once('\n')
        && closing_indent.trim().is_empty()
    {
        let newline = if before_close.ends_with('\r') {
            "\r\n"
        } else {
            "\n"
        };
        let closing_line = close - closing_indent.len();
        let indent = last
            .as_ref()
            .and_then(|span| text[array.start..span.start].rsplit_once('\n'))
            .map(|(_, indent)| indent)
            .filter(|indent| indent.trim().is_empty())
            .map_or_else(|| format!("{closing_indent}    "), str::to_owned);
        // Only a comma outside a comment can separate the last value from the new one.
        let has_comma = before_close.lines().any(|line| {
            line.split('#')
                .next()
                .is_some_and(|code| code.contains(','))
        });
        let trailing_comma = if has_comma || last.is_none() { "," } else { "" };
        text.insert_str(
            closing_line,
            &format!("{indent}\"{version}\"{trailing_comma}{newline}"),
        );
        if last.is_some() && !has_comma {
            text.insert(after_last, ',');
        }
    } else {
        let separator = if last.is_some() { ", " } else { "" };
        text.insert_str(after_last, &format!("{separator}\"{version}\""));
    }
}
