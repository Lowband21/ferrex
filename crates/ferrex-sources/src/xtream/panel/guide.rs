//! The guide is a bounded document on the panel's existing connection.
use super::{LIST, Panel, SourceError, timeout};

impl Panel {
    /// A guide export from this account. The TV reader limits the decoded
    /// text separately because some providers compress the document itself.
    pub async fn xmltv(&self, limit: usize) -> Result<Vec<u8>, SourceError> {
        let url = self.login.xmltv();
        timeout(LIST, async {
            let mut answer = self.get(url, LIST).await?;
            if answer.content_length().is_some_and(|n| n > limit as u64) {
                return Err(SourceError::Unexpected);
            }
            let mut xml = Vec::new();
            while let Some(chunk) = answer.chunk().await? {
                if chunk.len() > limit.saturating_sub(xml.len()) {
                    return Err(SourceError::Unexpected);
                }
                xml.extend_from_slice(&chunk);
            }
            Ok(xml)
        })
        .await
        .map_err(|_| SourceError::Unreachable)?
    }
}
