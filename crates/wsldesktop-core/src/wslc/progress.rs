use crate::task::{LayerProgress, LayerState, TaskProgress};
use std::collections::BTreeMap;

#[derive(Default)]
pub struct LayerProgressParser {
    layers: BTreeMap<String, (LayerProgress, String)>,
}

impl LayerProgressParser {
    pub fn push(&mut self, line: &str) -> Option<TaskProgress> {
        let (id, status) = line.trim().split_once(": ")?;
        let digest = id.strip_prefix("sha256:").unwrap_or(id);
        if !(12..=64).contains(&digest.len())
            || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return None;
        }
        let state = match status {
            "Pulling fs layer" | "Preparing" | "Waiting" => LayerState::Pending,
            "Downloading" => LayerState::Downloading,
            "Pushing" => LayerState::Uploading,
            "Verifying Checksum" | "Download complete" => LayerState::Verifying,
            "Extracting" => LayerState::Extracting,
            "Pull complete" | "Already exists" | "Pushed" | "Layer already exists" => {
                LayerState::Complete
            }
            status if status.starts_with("Mounted from ") => LayerState::Complete,
            _ => return None,
        };
        if self
            .layers
            .get(id)
            .is_some_and(|(layer, last)| layer.state == LayerState::Complete || last == status)
        {
            return None;
        }
        let mut layer = LayerProgress::new(id);
        layer.state = state;
        self.layers
            .insert(id.to_owned(), (layer, status.to_owned()));
        Some(TaskProgress::Layered {
            layers: self
                .layers
                .values()
                .map(|(layer, _)| layer.clone())
                .collect(),
        })
    }
}

#[derive(Default)]
pub struct ByteProgress {
    transferred: u64,
}

impl ByteProgress {
    pub fn observe(&mut self, bytes: u64) -> Option<TaskProgress> {
        if bytes <= self.transferred {
            return None;
        }
        self.transferred = bytes;
        Some(TaskProgress::ByteStream {
            transferred_bytes: bytes,
            total_bytes: None,
        })
    }
}
