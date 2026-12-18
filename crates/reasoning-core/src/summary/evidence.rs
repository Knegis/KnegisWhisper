//! A model may suggest a label, but names in the participant list and
//! relative dates guessed by the model are never evidence.
use super::Item;

fn literal(value: Option<&str>) -> Option<&str> {
    let candidate = value?.trim();
    (!candidate.is_empty()
        && candidate.len() <= 96
        && candidate
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '\'' | '’' | ':' | '/'))
        && candidate.starts_with(char::is_alphanumeric)
        && candidate.ends_with(char::is_alphanumeric))
    .then_some(candidate)
}

fn affirmative(sentence: &str) -> bool {
    !sentence.split(|c: char| !c.is_alphanumeric()).any(|word| {
        matches!(
            word,
            "if" | "not"
                | "never"
                | "might"
                | "could"
                | "perhaps"
                | "maybe"
                | "inte"
                | "aldrig"
                | "om"
                | "kanske"
                | "ej"
        )
    })
}

fn contains(sentence: &str, phrase: &str) -> bool {
    sentence.match_indices(phrase).any(|(start, _)| {
        let before = sentence.get(..start).and_then(|s| s.chars().next_back());
        let after = sentence
            .get(start + phrase.len()..)
            .and_then(|s| s.chars().next());
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

fn supports_owner(sentence: &str, name: &str) -> bool {
    [
        "will",
        "shall",
        "is responsible for",
        "ska",
        "skall",
        "ansvarar för",
        "kommer att",
    ]
    .iter()
    .any(|cue| contains(sentence, &format!("{name} {cue}")))
        || ["assigned to", "owner:", "ansvarig:", "tilldelat"]
            .iter()
            .any(|cue| contains(sentence, &format!("{cue} {name}")))
}

fn supports_deadline(sentence: &str, due: &str) -> bool {
    // "By Anna" can describe an author. Require an actual time expression.
    let time = due.chars().any(|c| c.is_ascii_digit())
        || due.split_whitespace().any(|w| {
            matches!(
                w,
                "today"
                    | "tomorrow"
                    | "tonight"
                    | "week"
                    | "month"
                    | "noon"
                    | "midnight"
                    | "monday"
                    | "tuesday"
                    | "wednesday"
                    | "thursday"
                    | "friday"
                    | "saturday"
                    | "sunday"
                    | "idag"
                    | "imorgon"
                    | "morgon"
                    | "vecka"
                    | "månad"
                    | "midnatt"
                    | "måndag"
                    | "tisdag"
                    | "onsdag"
                    | "torsdag"
                    | "fredag"
                    | "lördag"
                    | "söndag"
            )
        });
    time && [
        "by",
        "before",
        "due",
        "due on",
        "deadline:",
        "senast",
        "före",
        "innan",
        "klart till",
    ]
    .iter()
    .any(|cue| contains(sentence, &format!("{cue} {due}")))
}

pub(super) fn append_labels<'a>(
    out: &mut String,
    item: &Item,
    sv: bool,
    source: &impl Fn(usize) -> Option<&'a str>,
) {
    let owner = literal(item.owner.as_deref());
    let deadline = literal(item.deadline.as_deref());
    if owner.is_none() && deadline.is_none() {
        return;
    }
    let mut best = (false, false);
    for id in &item.sources {
        let Some(row) = id
            .strip_prefix('s')
            .and_then(|n| n.parse().ok())
            .and_then(source)
        else {
            continue;
        };
        for sentence in row.split_inclusive(['.', '!', '?', '\n', ';']) {
            if sentence.ends_with('?') {
                continue;
            }
            let lower = sentence.to_lowercase();
            if !affirmative(&lower) {
                continue;
            }
            let assigned = owner.is_some_and(|who| supports_owner(&lower, &who.to_lowercase()));
            let dated =
                deadline.is_some_and(|when| supports_deadline(&lower, &when.to_lowercase()));
            // Do not assemble a pair by combining different commitments.
            best = best.max((assigned, dated));
        }
    }
    for (value, label) in [
        (
            owner.filter(|_| best.0),
            if sv { "Ansvarig" } else { "Owner" },
        ),
        (
            deadline.filter(|_| best.1),
            if sv { "Senast" } else { "Due" },
        ),
    ] {
        if let Some(value) = value {
            out.push_str(&format!(" · **{label}** {value}"));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use crate::summary::Summary;
    use std::collections::BTreeSet;

    fn render(speech: &str, owner: &str, due: &str, language: &str) -> String {
        let body = serde_json::json!({"language":language,"overview":[],"decisions":[],"questions":[],
            "actions":[{"text":"Send report","sources":["s0"],"owner":owner,"deadline":due}]});
        let item = Summary::parse(&body.to_string(), &BTreeSet::from(["s0".into()])).unwrap();
        item.markdown_with_evidence(|i| (i == 0).then_some(speech))
    }
    #[test]
    fn exact_assignments_retain_times_and_names_in_the_source_language() {
        assert_eq!(render("Anna will send the report by Friday.","Anna","Friday","en"),
            "## Action items\n\n- Send report · **Owner** Anna · **Due** Friday [s0](#summary-source-s0) \n\n");
        assert!(render(
            "Åsa ska skicka rapporten senast på fredag.",
            "Åsa",
            "på fredag",
            "sv"
        )
        .contains("**Ansvarig** Åsa · **Senast** på fredag"));
    }
    #[test]
    fn unknown_negated_or_speculative_labels_stay_absent() {
        for text in [
            "Send the report.",
            "Anna attended on Friday.",
            "Hanna will send the report by Fridays.",
            "Anna will not send it by Friday.",
            "Anna will send the report by Friday?",
            "Maybe Anna will send it by Friday.",
        ] {
            let md = render(text, "Anna", "Friday", "en");
            assert!(md.contains("- Send report [s0]"), "{md}");
        }
        let md = render(
            "Anna will send the report. The budget is due Friday.",
            "Anna",
            "Friday",
            "en",
        );
        assert!(md.contains("**Owner** Anna [s0]"));
        let md = render("Please send the report by Friday.", "Sam", "Friday", "en");
        assert!(md.contains("report · **Due** Friday"));
        assert!(!render("The report by Anna.", "", "Anna", "en").contains("**Due**"));
    }
}
