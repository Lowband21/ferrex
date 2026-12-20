//! The editable subset of the desktop lineup rules. Other rules stay
//! opaque to a field editor, along with authored selections and locks.
use super::*;
use ferrex_api_types::api::types::collections::{
    CollectionRuleField as Field, CollectionRuleOperator as Op,
    CollectionRulePredicate as Clause, CollectionRuleValue as Value,
    DynamicCollectionRule,
};

/// All conditions must match inside the selected libraries. The server
/// supplies the order and expands the chosen series at preview time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelLineupFilter {
    /// Primary library first.
    pub libraries: Vec<String>,
    /// Genre contains this phrase.
    pub genre: String,
    /// Title contains this phrase.
    pub title: String,
    /// Maximum duration in whole minutes.
    pub minutes: Option<i64>,
}

impl ChannelLineupFilter {
    fn rule(&self) -> Result<DynamicCollectionRule, Error> {
        let mut clauses = Vec::new();
        for (field, text) in
            [(Field::Genre, &self.genre), (Field::Title, &self.title)]
        {
            let value = text.trim();
            if !value.is_empty() {
                clauses.push(Clause::Field {
                    field,
                    operator: Op::Contains,
                    value: Value::String(value.to_owned()),
                });
            }
        }
        if let Some(minutes) = self.minutes {
            if minutes <= 0 {
                return Err(Error::Invalid);
            }
            clauses.push(Clause::Field {
                field: Field::RuntimeMinutes,
                operator: Op::LessThanOrEqual,
                value: Value::Integer(minutes),
            });
        }
        let rule = DynamicCollectionRule {
            predicate: Clause::All { clauses },
            ..Default::default()
        };
        if !rule.validate_errors().is_empty() {
            return Err(Error::Invalid);
        }
        Ok(rule)
    }

    pub(super) fn editable(input: &ChannelPreviewRequest) -> Option<Self> {
        let ChannelSource::Filter { rule } = &input.source else {
            return None;
        };
        let Clause::All { clauses } = &rule.predicate else {
            return None;
        };
        let libraries = std::iter::once(&input.library_id)
            .chain(&input.additional_library_ids)
            .map(|l| l.0.to_string())
            .collect::<Vec<_>>();
        if libraries.iter().collect::<HashSet<_>>().len() != libraries.len() {
            return None;
        }
        let mut fields = Self {
            libraries,
            genre: String::new(),
            title: String::new(),
            minutes: None,
        };
        for clause in clauses {
            match clause {
                Clause::Field {
                    field: Field::Genre,
                    operator: Op::Contains,
                    value: Value::String(text),
                } => fields.genre = text.clone(),
                Clause::Field {
                    field: Field::Title,
                    operator: Op::Contains,
                    value: Value::String(text),
                } => fields.title = text.clone(),
                Clause::Field {
                    field: Field::RuntimeMinutes,
                    operator: Op::LessThanOrEqual,
                    value: Value::Integer(minutes),
                } => fields.minutes = Some(*minutes),
                _ => return None,
            }
        }
        (&fields.rule().ok()? == rule).then_some(fields)
    }

    pub(super) fn request(
        &self,
        grant: &FeatureGrant,
        title: &str,
        policy: ChannelPolicy,
    ) -> Result<ChannelPreviewRequest, Error> {
        if !(1..=MAX_SOURCE_LIBRARIES).contains(&self.libraries.len()) {
            return Err(Error::Invalid);
        }
        let mut seen = HashSet::new();
        let mut libraries = Vec::new();
        for key in &self.libraries {
            let library = id(key)?;
            if !seen.insert(library) {
                return Err(Error::Invalid);
            }
            if !grant.permitted_libraries.contains(key) {
                return Err(Error::Stale);
            }
            libraries.push(ferrex_api_types::types::LibraryId(library));
        }
        Ok(ChannelPreviewRequest {
            title: title.trim().to_owned(),
            library_id: libraries.remove(0),
            additional_library_ids: libraries,
            source: ChannelSource::Filter { rule: self.rule()? },
            policy,
        })
    }
}
