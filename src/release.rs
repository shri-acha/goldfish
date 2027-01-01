use std::path::Path;

use anyhow::{Context, Result, ensure};
use goldfish::policy::{Policy, Release, ReleaseDate};
use serde::Deserialize;
use toml::Spanned;
use toml_edit::{DocumentMut, Item, Table, value};

use crate::repository;

#[derive(Deserialize)]
struct ReleaseHistory {
    releases: Spanned<Vec<Spanned<String>>>,
}

pub fn record(root: &Path, mut version: Release, date: Option<ReleaseDate>) -> Result<()> {
    let updated = repository::edit_policy(root, |text| {
        let policy = Policy::parse(&text)?;
        version = policy.release_line(&version);
        record_edit(text, &policy, &version, date)
    })?;
    if updated {
        println!("Recorded release {version} in goldfish.toml");
    } else {
        println!("Release {version} is already recorded in goldfish.toml");
    }
    Ok(())
}

pub fn record_edit(
    mut text: String,
    policy: &Policy,
    version: &Release,
    date: Option<ReleaseDate>,
) -> Result<Option<String>> {
    policy.validate_target(version)?;
    let published = policy.releases.contains(version);
    let existing_date = policy.release_dates.get(version).copied();
    if published {
        if let Some(recorded) = existing_date {
            ensure!(
                date.is_none_or(|date| date == recorded),
                "{version}: publication date is already recorded as {recorded}"
            );
        }
        if date.is_none() || existing_date.is_some() {
            return Ok(None);
        }
    }

    if !published {
        let history: ReleaseHistory = toml::from_str(&text)?;
        append(&mut text, &history.releases, version);
    }
    let date = date.unwrap_or_else(ReleaseDate::today);
    if policy.release_dates.is_empty()
        && !toml_edit::Document::parse(&text)?.contains_key("release_dates")
    {
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!("\n[release_dates]\n\"{version}\" = \"{date}\"\n"));
    } else {
        let newline = if text.contains("\r\n") && !text.replace("\r\n", "").contains('\n') {
            "\r\n"
        } else {
            "\n"
        };
        let mut document = text.parse::<DocumentMut>()?;
        write_date(&mut document, version, date);
        text = document.to_string().replace('\n', newline);
    }
    Policy::parse(&text).with_context(|| format!("record release {version}"))?;
    Ok(Some(text))
}

pub fn write_date(document: &mut DocumentMut, version: &Release, date: ReleaseDate) {
    if !document.contains_key("release_dates") {
        document.insert("release_dates", Item::Table(Table::new()));
    }
    let dates = &mut document["release_dates"];
    // Keep an existing spelling such as "1.2" instead of adding a second key.
    let key = dates
        .as_table_like()
        .and_then(|table| {
            table
                .iter()
                .find(|(key, _)| key.parse::<Release>().as_ref().is_ok_and(|r| r == version))
                .map(|(key, _)| key.to_owned())
        })
        .unwrap_or_else(|| version.to_string());
    let mut entry = toml_edit::Value::from(date.to_string());
    if let Some(previous) = dates.get(&key).and_then(toml_edit::Item::as_value) {
        *entry.decor_mut() = previous.decor().clone();
    }
    dates[&key] = value(entry);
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
