//! File dialogs only exchange validated, portable instructions. Names,
//! checkpoints, local identifiers and permissions stay on this connection.
use super::*;
use edit::*;

fn item(template: &str, id: Uuid) -> String {
    replace_param(template, "{id}", id.to_string())
}

fn valid_saved(saved: &Saved) -> bool {
    !saved.id.is_nil()
        && !saved.name.trim().is_empty()
        && saved.name.len() <= MAX_NAME
        && !saved.name.chars().any(char::is_control)
        && saved.duration_ms <= MAX_DURATION_MS
        && saved.position_ms <= saved.duration_ms
        && (saved.duration_ms > 0 || saved.links != 0)
        && saved.links as usize <= MAX_LINKS
}

impl StoryConnection {
    pub async fn saved(&self, file: Uuid) -> Result<Vec<Saved>> {
        let path = format!("{}?file_id={file}", route::EDITS);
        self.list_edits(&path).await
    }

    pub async fn cuts(&self) -> Result<Vec<Saved>> {
        let mut library = self.list_edits(route::EDITS).await?;
        library.retain(|saved| saved.duration_ms > 0);
        Ok(library)
    }

    async fn list_edits(&self, path: &str) -> Result<Vec<Saved>> {
        let response: Library = self.json(Method::GET, path, None).await?;
        if response.edits.len() > 32 || !response.edits.iter().all(valid_saved)
        {
            return Err(invalid());
        }
        Ok(response.edits)
    }

    pub async fn scenes(&self, id: Uuid) -> Result<Draft> {
        self.json(Method::GET, &item(route::SCENES, id), None).await
    }

    pub async fn replay_scenes(&self, id: Uuid) -> Result<Draft> {
        let draft: Draft = self
            .json(Method::GET, &item(route::FROM_REPLAY, id), None)
            .await?;
        if !draft.well_formed()
            || !draft.instructions.links.is_empty()
            || draft.instructions.order.is_empty()
            || draft.instructions.order.len() > MAX_REEL_CLIPS as usize
        {
            return Err(invalid());
        }
        Ok(draft)
    }

    pub async fn draft(&self, draft: &Draft) -> Result<Manifest> {
        let manifest: Manifest = self
            .json(Method::POST, route::DRAFT, Some(encode(draft)?))
            .await?;
        if manifest.duration_ms().is_none()
            || manifest.instructions != draft.instructions
            || manifest.editions.len() != draft.sources.len()
        {
            return Err(invalid());
        }
        Ok(manifest)
    }

    pub async fn inspect(&self, inspection: &Inspection) -> Result<Matching> {
        let response: Matching = self
            .json(Method::POST, route::INSPECT, Some(encode(inspection)?))
            .await?;
        if response.sources.len() != inspection.manifest.editions.len() {
            return Err(invalid());
        }
        Ok(response)
    }

    pub async fn align(&self, request: &Align) -> Result<Proposal> {
        let proposal: Proposal = self
            .json(Method::POST, route::ALIGN, Some(encode(request)?))
            .await?;
        if let Some(manifest) = &proposal.revised
            && !verified(request, manifest, &proposal.suggestions)
        {
            return Err(invalid());
        }
        Ok(proposal)
    }

    pub async fn save(&self, request: &Save) -> Result<Saved> {
        let saved: Saved = self
            .json(Method::POST, route::EDITS, Some(encode(request)?))
            .await?;
        if !valid_saved(&saved)
            || Some(saved.duration_ms) != request.manifest.duration_ms()
        {
            return Err(invalid());
        }
        Ok(saved)
    }

    pub async fn export(&self, id: Uuid) -> Result<Manifest> {
        let manifest: Manifest =
            self.json(Method::GET, &item(route::EDIT, id), None).await?;
        manifest.duration_ms().ok_or_else(invalid)?;
        Ok(manifest)
    }

    pub async fn delete_edit(&self, id: Uuid) -> Result<()> {
        let removed: Uuid = self
            .json(Method::DELETE, &item(route::EDIT, id), None)
            .await?;
        (removed == id).then_some(()).ok_or_else(invalid)
    }

    pub async fn window(
        &self,
        saved: &Saved,
        at: u64,
        (audio_language, language): (Option<String>, Option<String>),
    ) -> Result<Window> {
        let request = Play {
            start_ms: at,
            include_unseen: true,
            expected_revision: saved.revision,
            audio_language,
            language,
        };
        let page: Window = self
            .json(
                Method::POST,
                &item(route::WINDOW, saved.id),
                Some(encode(&request)?),
            )
            .await?;
        let end = page
            .start_ms
            .checked_add(page.reel.duration_ms)
            .ok_or_else(invalid)?;
        if !valid_reel(&page.reel)
            || !page.reel.moments.is_empty()
            || page.reel.next_offset.is_some()
            || page.total_ms != saved.duration_ms
            || page.start_ms > at
            || at - page.start_ms >= MIN_SCENE_MS
            || end <= at
            || end > page.total_ms
            || page.next_ms != (end < page.total_ms).then_some(end)
        {
            return Err(invalid());
        }
        Ok(page)
    }

    pub async fn checkpoint(
        &self,
        id: Uuid,
        request: Checkpoint,
    ) -> Result<u64> {
        let revision: u64 = self
            .json(
                Method::PUT,
                &item(route::CHECKPOINT, id),
                Some(encode(&request)?),
            )
            .await?;
        if Some(revision) != request.expected_revision.checked_add(1) {
            return Err(invalid());
        }
        Ok(revision)
    }
}

/// A server proposal may only move the requested edition's boundaries.
/// It cannot add scenes, change their order or grant new callbacks.
fn verified(
    request: &Align,
    revised: &Manifest,
    suggestions: &[Suggestion],
) -> bool {
    let mut expected = request.manifest.clone();
    let source = request.source as usize;
    let Some(target) = revised.editions.get(source) else {
        return false;
    };
    let Some(original) = expected.editions.get_mut(source) else {
        return false;
    };
    if original.work != target.work || !original.work.has_catalog_id() {
        return false;
    }
    *original = target.clone();
    let mut hints = suggestions.iter();
    for (i, scene) in expected.instructions.scenes.iter_mut().enumerate() {
        if scene.source != request.source {
            continue;
        }
        let Some(hint) = hints.next() else {
            return false;
        };
        if hint.scene as usize != i || hint.status != Confidence::Matched {
            return false;
        }
        let Some(range) = hint.candidate else {
            return false;
        };
        scene.start_ms = range.start_ms;
        scene.end_ms = range.end_ms;
    }
    hints.next().is_none()
        && &expected == revised
        && revised.duration_ms().is_some()
}
