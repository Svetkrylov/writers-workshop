//! Structured article proposals with explicit, non-semantic validation.
//!
//! This module deliberately does not check whether a statement is *true*. It
//! checks only well-formedness: that the proposal targets the expected record,
//! that every cited fact is in the caller-supplied allow-list of already
//! verified facts, that no citation id is repeated, and that inferred
//! statements rest on at least two independent episodes.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// A statement kind inside a synthesized article proposal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StatementKind {
    /// Restates something a cited verified fact already asserts.
    Direct,
    /// Combines at least two independent episodes into a new claim.
    Inference,
}

/// A single statement of a proposed article, with its supporting citations.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArticleStatement {
    pub kind: StatementKind,
    pub text: String,
    #[serde(default)]
    pub cited_fact_ids: Vec<String>,
}

/// A proposed section: a heading plus the statements it contains.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArticleSection {
    pub heading: String,
    #[serde(default)]
    pub statements: Vec<ArticleStatement>,
}

/// A complete article proposal for one record.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArticleProposal {
    pub record_id: String,
    pub title: String,
    #[serde(default)]
    pub sections: Vec<ArticleSection>,
}

/// A fact the caller has already verified, together with the episode it came
/// from. Episode keys let validation check episode independence for inferences.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedFact {
    pub fact_id: String,
    pub episode_key: String,
}

/// A reason a proposal failed structural validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValidationError {
    /// The proposal targets a different record than the one requested.
    RecordMismatch { expected: String, actual: String },
    /// A structural field that must carry text is blank.
    BlankContent { location: String },
    /// A structural field that must carry at least one child is empty.
    EmptyContent { location: String },
    /// An identifier that must be nonblank is blank.
    BlankIdentifier { location: String },
    /// Two trusted facts share the same fact id.
    DuplicateTrustedFactId { fact_id: String },
    /// A statement cites a fact id not present in the verify-list.
    UnknownCitation { location: String, fact_id: String },
    /// A statement cites the same fact id more than once.
    DuplicateCitation { location: String, fact_id: String },
    /// A statement has no citations at all.
    MissingEvidence { location: String },
    /// An inference rests on fewer than two distinct episodes.
    InsufficientEpisodeIndependence {
        location: String,
        distinct_episodes: usize,
    },
}

impl std::fmt::Display for ValidationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RecordMismatch { expected, actual } => write!(
                formatter,
                "proposal targets record {actual:?}, but {expected:?} was expected"
            ),
            Self::BlankContent { location } => {
                write!(formatter, "required text is blank at {location}")
            }
            Self::EmptyContent { location } => {
                write!(formatter, "required content is empty at {location}")
            }
            Self::BlankIdentifier { location } => {
                write!(formatter, "required identifier is blank at {location}")
            }
            Self::DuplicateTrustedFactId { fact_id } => {
                write!(formatter, "trusted fact id {fact_id:?} appears more than once")
            }
            Self::UnknownCitation { location, fact_id } => {
                write!(formatter, "unknown cited fact id {fact_id:?} at {location}")
            }
            Self::DuplicateCitation { location, fact_id } => {
                write!(formatter, "duplicate cited fact id {fact_id:?} at {location}")
            }
            Self::MissingEvidence { location } => {
                write!(formatter, "statement has no citations at {location}")
            }
            Self::InsufficientEpisodeIndependence {
                location,
                distinct_episodes,
            } => write!(
                formatter,
                "inference at {location} cites only {distinct_episodes} distinct episode(s)"
            ),
        }
    }
}

impl std::error::Error for ValidationError {}

fn is_blank(value: &str) -> bool {
    value.trim().is_empty()
}

impl ArticleProposal {
    /// Validate the structure of this proposal against the expected record id
    /// and the caller's allow-list of already verified facts.
    ///
    /// This is a structural and provenance check only: passing it means every
    /// citation is known, non-duplicated, and (for inferences) independent —
    /// it does not mean the prose is accurate or that any statement is true.
    pub fn validate(
        &self,
        expected_record_id: &str,
        verified_facts: &[VerifiedFact],
    ) -> Result<(), ValidationError> {
        if is_blank(expected_record_id) {
            return Err(ValidationError::BlankIdentifier {
                location: "expected_record_id".to_owned(),
            });
        }

        if is_blank(&self.record_id) {
            return Err(ValidationError::BlankIdentifier {
                location: "record_id".to_owned(),
            });
        }

        if self.record_id != expected_record_id {
            return Err(ValidationError::RecordMismatch {
                expected: expected_record_id.to_owned(),
                actual: self.record_id.clone(),
            });
        }

        if is_blank(&self.title) {
            return Err(ValidationError::BlankContent {
                location: "title".to_owned(),
            });
        }

        if self.sections.is_empty() {
            return Err(ValidationError::EmptyContent {
                location: "sections".to_owned(),
            });
        }

        let mut episode_by_fact = std::collections::BTreeMap::new();
        for (fact_index, fact) in verified_facts.iter().enumerate() {
            if is_blank(&fact.fact_id) {
                return Err(ValidationError::BlankIdentifier {
                    location: format!("verified_facts[{fact_index}].fact_id"),
                });
            }
            if is_blank(&fact.episode_key) {
                return Err(ValidationError::BlankIdentifier {
                    location: format!("verified_facts[{fact_index}].episode_key"),
                });
            }
            if episode_by_fact
                .insert(fact.fact_id.as_str(), fact.episode_key.as_str())
                .is_some()
            {
                return Err(ValidationError::DuplicateTrustedFactId {
                    fact_id: fact.fact_id.clone(),
                });
            }
        }

        for (section_index, section) in self.sections.iter().enumerate() {
            let section_location = format!("sections[{section_index}].heading");
            if is_blank(&section.heading) {
                return Err(ValidationError::BlankContent {
                    location: section_location,
                });
            }

            if section.statements.is_empty() {
                return Err(ValidationError::EmptyContent {
                    location: format!("sections[{section_index}].statements"),
                });
            }

            for (statement_index, statement) in section.statements.iter().enumerate() {
                let location =
                    format!("sections[{section_index}].statements[{statement_index}].text");

                if is_blank(&statement.text) {
                    return Err(ValidationError::BlankContent { location });
                }

                if statement.cited_fact_ids.is_empty() {
                    return Err(ValidationError::MissingEvidence { location });
                }

                let mut seen = BTreeSet::new();
                for fact_id in &statement.cited_fact_ids {
                    if is_blank(fact_id) {
                        return Err(ValidationError::BlankIdentifier {
                            location: format!(
                                "sections[{section_index}].statements[{statement_index}].cited_fact_ids"
                            ),
                        });
                    }
                    if !seen.insert(fact_id.as_str()) {
                        return Err(ValidationError::DuplicateCitation {
                            location,
                            fact_id: fact_id.clone(),
                        });
                    }
                    if !episode_by_fact.contains_key(fact_id.as_str()) {
                        return Err(ValidationError::UnknownCitation {
                            location,
                            fact_id: fact_id.clone(),
                        });
                    }
                }

                if statement.kind == StatementKind::Inference {
                    let mut episodes = BTreeSet::new();
                    for fact_id in &statement.cited_fact_ids {
                        if let Some(episode) = episode_by_fact.get(fact_id.as_str()) {
                            episodes.insert(*episode);
                        }
                    }
                    if episodes.len() < 2 {
                        return Err(ValidationError::InsufficientEpisodeIndependence {
                            location,
                            distinct_episodes: episodes.len(),
                        });
                    }
                }
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Vec<VerifiedFact> {
        vec![
            VerifiedFact {
                fact_id: "f1".to_owned(),
                episode_key: "ep-a".to_owned(),
            },
            VerifiedFact {
                fact_id: "f2".to_owned(),
                episode_key: "ep-b".to_owned(),
            },
            VerifiedFact {
                fact_id: "f3".to_owned(),
                episode_key: "ep-a".to_owned(),
            },
        ]
    }

    fn proposal(kind: StatementKind, citations: Vec<&str>) -> ArticleProposal {
        ArticleProposal {
            record_id: "rec-1".to_owned(),
            title: "Title".to_owned(),
            sections: vec![ArticleSection {
                heading: "Section".to_owned(),
                statements: vec![ArticleStatement {
                    kind,
                    text: "A statement.".to_owned(),
                    cited_fact_ids: citations.into_iter().map(str::to_owned).collect(),
                }],
            }],
        }
    }

    #[test]
    fn accepts_direct_and_independent_inference() {
        let verified = facts();
        assert!(proposal(StatementKind::Direct, vec!["f1"])
            .validate("rec-1", &verified)
            .is_ok());
        assert!(proposal(StatementKind::Inference, vec!["f1", "f2"])
            .validate("rec-1", &verified)
            .is_ok());
    }

    #[test]
    fn rejects_wrong_record_unknown_and_duplicate_citations() {
        let verified = facts();

        let wrong = proposal(StatementKind::Direct, vec!["f1"]);
        assert_eq!(
            wrong.validate("rec-2", &verified),
            Err(ValidationError::RecordMismatch {
                expected: "rec-2".to_owned(),
                actual: "rec-1".to_owned(),
            })
        );

        let unknown = proposal(StatementKind::Direct, vec!["nope"]);
        assert!(matches!(
            unknown.validate("rec-1", &verified),
            Err(ValidationError::UnknownCitation { .. })
        ));

        let duplicate = proposal(StatementKind::Direct, vec!["f1", "f1"]);
        assert!(matches!(
            duplicate.validate("rec-1", &verified),
            Err(ValidationError::DuplicateCitation { fact_id, .. }) if fact_id == "f1"
        ));
    }

    #[test]
    fn rejects_blank_content_missing_direct_evidence_and_low_independence() {
        let verified = facts();

        let mut blank = proposal(StatementKind::Direct, vec!["f1"]);
        blank.title = "   ".to_owned();
        assert!(matches!(
            blank.validate("rec-1", &verified),
            Err(ValidationError::BlankContent { .. })
        ));

        let no_evidence = proposal(StatementKind::Direct, vec![]);
        assert!(matches!(
            no_evidence.validate("rec-1", &verified),
            Err(ValidationError::MissingEvidence { .. })
        ));

        // f1 and f3 are distinct facts but share episode ep-a.
        let same_episode = proposal(StatementKind::Inference, vec!["f1", "f3"]);
        assert_eq!(
            same_episode.validate("rec-1", &verified),
            Err(ValidationError::InsufficientEpisodeIndependence {
                location: "sections[0].statements[0].text".to_owned(),
                distinct_episodes: 1,
            })
        );
    }

    #[test]
    fn rejects_empty_content_and_blank_identifiers() {
        let verified = facts();

        let mut no_sections = proposal(StatementKind::Direct, vec!["f1"]);
        no_sections.sections.clear();
        assert_eq!(
            no_sections.validate("rec-1", &verified),
            Err(ValidationError::EmptyContent {
                location: "sections".to_owned(),
            })
        );

        let mut no_statements = proposal(StatementKind::Direct, vec!["f1"]);
        no_statements.sections[0].statements.clear();
        assert_eq!(
            no_statements.validate("rec-1", &verified),
            Err(ValidationError::EmptyContent {
                location: "sections[0].statements".to_owned(),
            })
        );

        assert_eq!(
            proposal(StatementKind::Direct, vec!["f1"]).validate("", &verified),
            Err(ValidationError::BlankIdentifier {
                location: "expected_record_id".to_owned(),
            })
        );

        let mut blank_record = proposal(StatementKind::Direct, vec!["f1"]);
        blank_record.record_id = " ".to_owned();
        assert_eq!(
            blank_record.validate("rec-1", &verified),
            Err(ValidationError::BlankIdentifier {
                location: "record_id".to_owned(),
            })
        );

        assert!(matches!(
            proposal(StatementKind::Direct, vec![" "]).validate("rec-1", &verified),
            Err(ValidationError::BlankIdentifier { location }) if location.contains("cited_fact_ids")
        ));
    }

    #[test]
    fn rejects_duplicate_or_blank_trusted_facts_and_episode_keys() {
        let mut duplicate = facts();
        duplicate.push(VerifiedFact {
            fact_id: "f1".to_owned(),
            episode_key: "ep-z".to_owned(),
        });
        assert_eq!(
            proposal(StatementKind::Direct, vec!["f1"]).validate("rec-1", &duplicate),
            Err(ValidationError::DuplicateTrustedFactId {
                fact_id: "f1".to_owned(),
            })
        );

        let mut blank_fact = facts();
        blank_fact[0].fact_id = "  ".to_owned();
        assert_eq!(
            proposal(StatementKind::Direct, vec!["f1"]).validate("rec-1", &blank_fact),
            Err(ValidationError::BlankIdentifier {
                location: "verified_facts[0].fact_id".to_owned(),
            })
        );

        let mut blank_episode = facts();
        blank_episode[0].episode_key = "  ".to_owned();
        assert_eq!(
            proposal(StatementKind::Direct, vec!["f1"]).validate("rec-1", &blank_episode),
            Err(ValidationError::BlankIdentifier {
                location: "verified_facts[0].episode_key".to_owned(),
            })
        );
    }
}
