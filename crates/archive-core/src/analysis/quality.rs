use crate::storage::catalog_key;

pub(super) const IDENTITY: &str = "A repeated title, occupation, nationality, or kinship term is not identity evidence. Separate unnamed people by scene and distinguishing features. Set descriptive=true for roles such as «южанин», «надзиратель», or 'the captain'. Do not select an existing_id for a descriptive title without explicit identity evidence. Return evidence for the identity claim from the target.";
pub(super) const RELATIONS: &str = "Check the actual roles: who acted, who received the action, and who only spoke or appeared. Write the label from 'from' to 'to'. 'I took lessons from X' means X teaches the narrator; 'as if he were my brother' does not mean biological kinship. Put teasing, impressions, hypotheses and reported opinions in labels only with their stated meaning and attribution. Do not infer a conflict, friendship, or alliance from co-occurrence. Include important participant roles and relationships, even when their beginning is unknown.";
pub(super) const TAGS: &str = "Suggest up to three useful tags as {name, evidence} on a card or event. Reuse an existing project tag's spelling only when its meaning fits new target evidence. Prefer reusable topics, groups, or explicit story periods. Do not guess chapter or arc numbers, assign a person a later arc from an old record, or use a tag to assert a doubtful claim.";
pub(super) const REVIEW: &str = "Check the direction and label of each link against the whole scene. Check descriptive identities, comparisons instead of kinship, actual results instead of plans, and claims in dialogue separately. Verify whether each proposed tag classifies this exact subject. An accept decision must cite the supporting paragraph of the candidate. For a wrong link with a verifiable replacement, return relation_revision {label, reverse, directed}; reverse swaps the supplied endpoints. For a wrong value or attribution on the same subject and field, return fact_revision {value, status, attributed_to, time}. For the original, use needs_review or reject and include exact target evidence for the replacement. For focus=check_revisions, audit the replacement on its own merits and omit both revision fields. Do not preserve an error merely because it was in the candidate or project.";

pub(super) fn descriptive_identity(name: &str) -> bool {
    let first = name.trim_start().chars().next();
    if first.is_some_and(char::is_lowercase) {
        return true;
    }
    let folded = catalog_key(name);
    let mut words = folded.split_whitespace();
    let Some(word) = words.next() else {
        return true;
    };
    let qualifier = words.next();
    matches!(
        word.trim_matches(|c: char| !c.is_alphabetic()),
        "южанин"
            | "северянин"
            | "наблюдатель"
            | "надзиратель"
            | "офицер"
            | "капитан"
            | "стражник"
            | "бандит"
            | "мальчик"
            | "девочка"
            | "незнакомец"
            | "незнакомка"
            | "торговец"
            | "убийца"
            | "the"
            | "a"
            | "an"
            | "captain"
            | "officer"
            | "guard"
            | "stranger"
            | "southerner"
    ) && (matches!(
        qualifier,
        Some("из" | "под" | "у" | "с" | "from" | "of" | "at")
    ) || !name
        .split_whitespace()
        .skip(1)
        .any(|token| token.chars().next().is_some_and(char::is_uppercase)))
}

pub(super) fn tag_name(value: &str) -> Option<&str> {
    let name = value.trim().trim_start_matches('#').trim();
    (!name.is_empty() && name.chars().count() <= 48 && !name.chars().any(char::is_control))
        .then_some(name)
}

pub(super) fn period_tag(name: &str) -> bool {
    let folded = catalog_key(name);
    let mut parts = folded.split_whitespace();
    matches!(parts.next(), Some("арка" | "глава" | "arc" | "chapter"))
        && parts.next().is_some_and(|part| part.parse::<u32>().is_ok())
}
