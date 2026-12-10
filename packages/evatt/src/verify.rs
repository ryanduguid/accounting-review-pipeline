// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! The same detection as redact, never an independent completeness check.
use crate::{
    entities::{self, Entity},
    patterns::{self, Result},
    pytext, redact,
};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

static RESTORE_PLACEHOLDER: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
    fancy_regex::RegexBuilder::new(r"(?<![A-Za-z0-9_])(?:CLIENT|PERSON|STAFF|ENTITY)_[0-9]{2,}(?![A-Za-z0-9_])")
        .backtrack_limit(patterns::BACKTRACK_LIMIT)
        .build()
        .expect("restore placeholder regex compiles")
});

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub kind: String,
    pub value: String,
}

fn mentions_with(text: &str, matcher: Option<&fancy_regex::Regex>) -> Result<bool> {
    match matcher {
        Some(regex) => regex.is_match(text).map_err(patterns::runtime),
        None => Ok(false),
    }
}

fn carried(text: &str, entries: &[Entity], matchers: &[Option<fancy_regex::Regex>]) -> Result<Vec<Finding>> {
    let assigned: HashMap<_, _> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.placeholder.as_str(), i))
        .collect();
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for m in patterns::matches("CARRIED_PLACEHOLDER", text)? {
        let t = m.name("token").unwrap().as_str();
        if !seen.insert(t) {
            continue;
        }
        if !["CLIENT", "PERSON", "STAFF", "ENTITY"].contains(&t.rsplit_once('_').unwrap().0) {
            continue;
        }
        if !assigned.contains_key(t) || mentions_with(text, matchers[assigned[t]].as_ref())? {
            found.push(Finding {
                kind: "placeholder".into(),
                value: t.into(),
            });
        }
    }
    Ok(found)
}

pub fn findings(text: &str, entries: &[Entity]) -> Result<Vec<Finding>> {
    let text = pytext::nfc(&text.replace("\r\n", "\n"));
    let mut found: Vec<_> = patterns::structured_spans(&text)?
        .iter()
        .map(|s| Finding {
            kind: s.kind.clone(),
            value: s.value.clone(),
        })
        .collect();
    let mut matchers = Vec::with_capacity(entries.len());
    for e in entries {
        let matcher = if patterns::value_parts(&e.value.os_text())?.is_empty() {
            None
        } else {
            Some(entities::matcher(e)?)
        };
        if mentions_with(&text, matcher.as_ref())? {
            found.push(Finding {
                kind: e.kind.clone(),
                value: e.value.to_utf8().unwrap(),
            });
        }
        matchers.push(matcher);
    }
    found.extend(carried(&text, entries, &matchers)?);
    found.extend(
        crate::credentials::find_credentials(&text)
            .into_iter()
            .map(|value| Finding {
                kind: "credential".into(),
                value,
            }),
    );
    let sanitised = redact::redact_with_matchers(&text, entries, Some(&matchers))?.text;
    found.extend(redact::residual(&sanitised)?.iter().map(|u| Finding {
        kind: u.kind.clone(),
        value: u.value.clone(),
    }));
    Ok(found)
}

fn restored_value(entity: &Entity) -> Result<String> {
    entity
        .value
        .to_utf8()
        .ok_or_else(|| "'utf-8' codec can't encode lone surrogate in restored text".to_string())
}

fn restore_non_ascii(text: &str, eligible: &[&Entity]) -> Result<String> {
    let mut text = text.to_string();
    for e in eligible {
        let escaped: String = e
            .placeholder
            .chars()
            .map(|ch| format!("\\x{{{:X}}}", ch as u32))
            .collect();
        let expression = format!("(?<![A-Za-z0-9_]){escaped}(?![A-Za-z0-9_])");
        let regex = fancy_regex::RegexBuilder::new(&expression)
            .backtrack_limit(patterns::BACKTRACK_LIMIT)
            .build()
            .map_err(patterns::runtime)?;
        let mut out = String::with_capacity(text.len());
        let mut cursor = 0;
        for m in regex.find_iter(&text) {
            let m = m.map_err(patterns::runtime)?;
            out.push_str(&text[cursor..m.start()]);
            out.push_str(&restored_value(e)?);
            cursor = m.end();
        }
        out.push_str(&text[cursor..]);
        text = out;
    }
    Ok(text)
}

pub fn restore(text: &str, entries: &[Entity]) -> Result<String> {
    let mut eligible: Vec<&Entity> = Vec::new();
    let mut map: HashMap<&str, &Entity> = HashMap::new();
    for e in entries {
        if !patterns::full("PLACEHOLDER", &e.placeholder)?
            || !["CLIENT", "PERSON", "STAFF", "ENTITY"].contains(&e.placeholder.rsplit_once('_').unwrap().0)
            || patterns::has("PLACEHOLDER", &e.value.os_text())?
        {
            continue;
        }
        eligible.push(e);
        map.entry(e.placeholder.as_str()).or_insert(e);
    }
    if map.is_empty() {
        return Ok(text.to_string());
    }
    if !map.keys().all(|k| k.is_ascii()) {
        return restore_non_ascii(text, &eligible);
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for m in RESTORE_PLACEHOLDER.find_iter(text) {
        let m = m.map_err(patterns::runtime)?;
        if let Some(e) = map.get(m.as_str()) {
            out.push_str(&text[cursor..m.start()]);
            out.push_str(&restored_value(e)?);
            cursor = m.end();
        }
    }
    out.push_str(&text[cursor..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restore_completes_a_long_answer_of_near_miss_placeholders() {
        // 400,000 near misses exceeded fancy-regex's default budget of 1,000,000
        // backtracks; Python restores it, so restore must use evatt's own budget.
        let entity = Entity {
            value: "Sample Holdings Pty Ltd".into(),
            placeholder: "CLIENT_01".into(),
            kind: "client".into(),
            added: "2026-09-09".into(),
        };
        let text = "XCLIENT_01 ".repeat(400_000) + "CLIENT_01\n";
        let restored = restore(&text, &[entity]).expect("restore completes");
        assert!(restored.ends_with("XCLIENT_01 Sample Holdings Pty Ltd\n"));
    }

    #[test]
    fn restore_preserves_trailing_unicode_digits_and_handles_non_ascii_placeholders() {
        let ascii = Entity {
            value: "Sample Holdings Pty Ltd".into(),
            placeholder: "CLIENT_01".into(),
            kind: "client".into(),
            added: "2026-09-09".into(),
        };
        assert_eq!(
            restore("CLIENT_01\u{0660}", &[ascii]).unwrap(),
            "Sample Holdings Pty Ltd\u{0660}"
        );

        let non_ascii = Entity {
            value: "Harbour Trust".into(),
            placeholder: "CLIENT_\u{0660}\u{0661}".into(),
            kind: "client".into(),
            added: "2026-09-09".into(),
        };
        assert_eq!(
            restore("For CLIENT_\u{0660}\u{0661} only", &[non_ascii]).unwrap(),
            "For Harbour Trust only"
        );
    }
}
