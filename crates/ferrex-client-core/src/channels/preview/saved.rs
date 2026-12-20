//! Re-preview a saved selection without copying its provenance into
//! platform records or reconstructing a source from its current episodes.
use super::*;

#[derive(Clone)]
pub(super) struct SavedInput {
    pub(super) request: ChannelPreviewRequest,
    original: std::sync::Arc<ChannelPreview>,
}

impl std::fmt::Debug for SavedInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedInput").finish_non_exhaustive()
    }
}

impl SavedInput {
    fn capture(client: &ChannelClient, row: &ChannelDocument) -> Option<Self> {
        let ChannelDocument::Finite(value) = row else {
            return None;
        };
        let preview = &value.preview;
        let request = &preview.request;
        if value.archived
            || client.policy(request.policy.max_entries).ok()? != request.policy
            || preview.collection_source.is_some()
        {
            return None;
        }
        match &request.source {
            ChannelSource::Proposal { proposal_id }
                if client.caps.proposal_authoring
                    && !proposal_id.is_nil()
                    && request.additional_library_ids.is_empty() => {}
            ChannelSource::Filter { rule }
                if !preview.entries.iter().any(|entry| entry.locked)
                    && preview.authoring_provenance.is_none()
                    && rule.validate_errors().is_empty()
                    && ChannelLineupFilter::editable(request).is_none() => {}
            _ => return None,
        }
        Some(Self {
            request: request.clone(),
            original: std::sync::Arc::new(preview.clone()),
        })
    }

    pub(super) fn accepts(&self, answer: &ChannelPreview) -> bool {
        self.request == answer.request
            && answer.preserves_selection(&self.original)
    }
}

/// Source captured with its definition revision and login. Native editors
/// can change its title but never synthesize policy, rules or proposal IDs.
#[derive(Debug)]
pub struct ChannelSavedSource {
    client: ChannelClient,
    base: ChannelBase,
    input: SavedInput,
}

// Filter rules allow future fields on the wire. Only offer an edit when
// serializing our typed value reproduces every field in the original.
pub(super) fn intact_filter(
    request: &ChannelPreviewRequest,
    body: &[u8],
    definition: bool,
) -> bool {
    let ChannelSource::Filter { rule } = &request.source else {
        return true;
    };
    let Ok(raw) = serde_json::from_slice::<serde_json::Value>(body) else {
        return false;
    };
    let Some(data) = raw.get("data") else {
        return false;
    };
    let preview = if definition {
        data.get("definition").unwrap_or(data).get("preview")
    } else {
        Some(data)
    };
    let Some(original) =
        preview.and_then(|p| p.pointer("/request/source/rule"))
    else {
        return false;
    };
    serde_json::to_value(rule).is_ok_and(|value| &value == original)
}

impl ChannelClient {
    /// Project one authenticated definition and retain any supported
    /// source that needs to be preserved intact through editing.
    pub fn decode_for_edit(
        &self,
        channel: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<(ChannelDetail, Option<ChannelSavedSource>), Refusal> {
        let document = self.document(status, retry_after, body)?;
        let intact = match &document {
            ChannelDocument::Finite(value) => {
                intact_filter(&value.preview.request, body, true)
            }
            ChannelDocument::Personal(_) => true,
        };
        let input = SavedInput::capture(self, &document);
        let mut detail = self.detail(document)?;
        if detail.card.id != channel {
            return Err(Refusal::Malformed);
        }
        if !intact {
            detail.lineup = None;
            return Ok((detail, None));
        }
        let saved = input
            .filter(|_| !detail.card.unavailable && detail.lineup.is_none())
            .map(|input| ChannelSavedSource {
                client: self.clone(),
                base: ChannelBase {
                    id: detail.card.id.clone(),
                    revision: detail.card.revision,
                    kind: ChannelKind::Finite,
                },
                input,
            });
        Ok((detail, saved))
    }
}

impl ChannelSavedSource {
    /// Distinguish accepted programming from a saved advanced rule.
    pub fn authored(&self) -> bool {
        matches!(self.input.request.source, ChannelSource::Proposal { .. })
    }

    /// Use the original cap for both preview and explanation.
    pub fn limit(&self) -> u16 {
        self.input.request.policy.max_entries
    }

    /// A rename still requires a new user-reviewed server expansion.
    pub fn preview(
        &self,
        grant: &FeatureGrant,
        base: &ChannelBase,
        title: &str,
    ) -> Result<ChannelDraft, Error> {
        if grant != &self.client.grant || base != &self.base {
            return Err(Error::Stale);
        }
        self.client
            .prepare(title, ChannelKind::Finite, Some(base))?;
        let mut input = self.input.clone();
        input.request.title = title.trim().to_owned();
        Ok(ChannelDraft {
            client: self.client.clone(),
            base: Some(self.base.clone()),
            input: Input::Saved(Box::new(input)),
        })
    }
}
