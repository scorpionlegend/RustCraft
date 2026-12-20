//! File edit proposals.
//!
//! Agents never write files silently: a tool computes the change, publishes it
//! as a [`FileEdit`] proposal, and the user accepts or rejects it through the
//! [`ProposalBroker`]. This is also what powers the diff preview.

use std::{collections::HashMap, path::PathBuf, sync::Mutex};

use similar::TextDiff;
use tokio::sync::{broadcast, oneshot};

use crate::events::{AgentId, IdeEvent};

/// What a proposed edit does to a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileEditAction {
    Create,
    Update,
    Delete,
}

/// One proposed file change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEdit {
    pub path: PathBuf,
    pub action: FileEditAction,
    /// Content before the change (empty for Create).
    pub original: String,
    /// Content after the change (empty for Delete).
    pub updated: String,
}

impl FileEdit {
    pub fn create(path: impl Into<PathBuf>, content: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            action: FileEditAction::Create,
            original: String::new(),
            updated: content.into(),
        }
    }

    pub fn update(
        path: impl Into<PathBuf>,
        original: impl Into<String>,
        updated: impl Into<String>,
    ) -> Self {
        Self {
            path: path.into(),
            action: FileEditAction::Update,
            original: original.into(),
            updated: updated.into(),
        }
    }

    pub fn delete(path: impl Into<PathBuf>, original: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            action: FileEditAction::Delete,
            original: original.into(),
            updated: String::new(),
        }
    }

    /// Unified diff for preview (empty for no-op updates).
    pub fn diff(&self) -> String {
        if self.action == FileEditAction::Update && self.original == self.updated {
            return String::new();
        }
        let header = self.path.display().to_string();
        TextDiff::from_lines(&self.original, &self.updated)
            .unified_diff()
            .context_radius(3)
            .header(&header, &header)
            .to_string()
    }

    /// Write the change to disk.
    pub fn apply(&self) -> std::io::Result<()> {
        match self.action {
            FileEditAction::Delete => match std::fs::remove_file(&self.path) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
                _ => Ok(()),
            },
            FileEditAction::Create | FileEditAction::Update => {
                if let Some(parent) = self.path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&self.path, &self.updated)
            }
        }
    }
}

/// Routes edit proposals to the user and waits for the decision.
#[derive(Default)]
pub struct ProposalBroker {
    inner: Mutex<BrokerInner>,
}

#[derive(Default)]
struct BrokerInner {
    next_id: u64,
    pending: HashMap<u64, oneshot::Sender<bool>>,
}

impl ProposalBroker {
    /// Publish a proposal and await the user's decision.
    ///
    /// Refuses (returns false) when nobody is listening, so edits are never
    /// applied silently.
    pub async fn propose(
        &self,
        agent: AgentId,
        files: Vec<FileEdit>,
        events: &broadcast::Sender<IdeEvent>,
    ) -> bool {
        if files.is_empty() {
            return true;
        }
        let (sender, receiver) = oneshot::channel();
        let proposal_id = {
            let mut inner = self.inner.lock().expect("proposal broker lock");
            let id = inner.next_id;
            inner.next_id += 1;
            inner.pending.insert(id, sender);
            id
        };
        if events
            .send(IdeEvent::FileEditProposed {
                proposal_id,
                agent,
                files,
            })
            .is_err()
        {
            if let Ok(mut inner) = self.inner.lock() {
                inner.pending.remove(&proposal_id);
            }
            return false;
        }
        receiver.await.unwrap_or(false)
    }

    /// Answer a pending proposal; false when the id is unknown.
    pub fn resolve(&self, proposal_id: u64, accepted: bool) -> bool {
        let sender = {
            let mut inner = self.inner.lock().expect("proposal broker lock");
            inner.pending.remove(&proposal_id)
        };
        match sender {
            Some(sender) => sender.send(accepted).is_ok(),
            None => false,
        }
    }

    pub fn pending_count(&self) -> usize {
        self.inner
            .lock()
            .map(|inner| inner.pending.len())
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_diff_has_both_sides() {
        let edit = FileEdit::update(
            "src/main.rs",
            "fn main() {\n    old();\n}\n",
            "fn main() {\n    new();\n    more();\n}\n",
        );
        let diff = edit.diff();
        assert!(diff.contains("-    old();"), "diff: {diff}");
        assert!(diff.contains("+    new();"), "diff: {diff}");
        assert!(diff.contains("+    more();"), "diff: {diff}");
    }

    #[test]
    fn create_diff_only_adds() {
        let edit = FileEdit::create("src/lib.rs", "pub fn a() {}\n");
        let diff = edit.diff();
        assert!(diff.contains("+pub fn a() {}"), "diff: {diff}");
        assert!(!diff.contains("-pub"), "diff: {diff}");
    }

    #[test]
    fn noop_update_has_empty_diff() {
        let edit = FileEdit::update("a.rs", "same", "same");
        assert!(edit.diff().is_empty());
    }

    #[test]
    fn applies_create_update_delete() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("file.txt");
        FileEdit::create(&path, "one").apply().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one");

        FileEdit::update(&path, "one", "two").apply().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two");

        FileEdit::delete(&path, "two").apply().unwrap();
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn proposal_roundtrip() {
        let broker = std::sync::Arc::new(ProposalBroker::default());
        let (events, mut rx) = broadcast::channel(8);

        let resolver = broker.clone();
        tokio::spawn(async move {
            while let Ok(event) = rx.recv().await {
                if let IdeEvent::FileEditProposed {
                    proposal_id, files, ..
                } = event
                {
                    assert_eq!(files.len(), 2);
                    resolver.resolve(proposal_id, true);
                    break;
                }
            }
        });

        let accepted = broker
            .propose(
                AgentId::builtin(),
                vec![FileEdit::create("a.rs", "a"), FileEdit::create("b.rs", "b")],
                &events,
            )
            .await;
        assert!(accepted);
        assert_eq!(broker.pending_count(), 0);
    }

    #[tokio::test]
    async fn no_listener_means_refusal() {
        let broker = ProposalBroker::default();
        let (events, rx) = broadcast::channel(8);
        drop(rx);
        let accepted = broker
            .propose(
                AgentId::builtin(),
                vec![FileEdit::create("a.rs", "a")],
                &events,
            )
            .await;
        assert!(!accepted);
    }

    #[tokio::test]
    async fn rejection_is_reported() {
        let broker = std::sync::Arc::new(ProposalBroker::default());
        let (events, mut rx) = broadcast::channel(8);
        let resolver = broker.clone();
        tokio::spawn(async move {
            if let Ok(IdeEvent::FileEditProposed { proposal_id, .. }) = rx.recv().await {
                resolver.resolve(proposal_id, false);
            }
        });
        let accepted = broker
            .propose(
                AgentId::builtin(),
                vec![FileEdit::create("a.rs", "a")],
                &events,
            )
            .await;
        assert!(!accepted);
    }
}
