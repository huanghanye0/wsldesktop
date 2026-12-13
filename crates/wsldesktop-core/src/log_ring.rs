use std::collections::VecDeque;

use crate::diagnostic::{CommandId, CommandOrigin, DiagnosticContext, redact_text_cow};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaskLogRing {
    lines: VecDeque<String>,
    bytes: usize,
}

impl TaskLogRing {
    pub const LINE_LIMIT: usize = 2_000;
    pub const BYTE_LIMIT: usize = 1024 * 1024;

    pub fn append(&mut self, text: &str) {
        append_lines(
            &mut self.lines,
            &mut self.bytes,
            text,
            Self::LINE_LIMIT,
            Self::BYTE_LIMIT,
        );
    }

    pub fn lines(&self) -> &VecDeque<String> {
        &self.lines
    }
    pub fn byte_len(&self) -> usize {
        self.bytes
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContainerLogRing {
    lines: VecDeque<String>,
    bytes: usize,
}

impl ContainerLogRing {
    pub const LINE_LIMIT: usize = 5_000;
    pub const BYTE_LIMIT: usize = 4 * 1024 * 1024;

    pub fn append(&mut self, text: &str) {
        append_lines(
            &mut self.lines,
            &mut self.bytes,
            text,
            Self::LINE_LIMIT,
            Self::BYTE_LIMIT,
        );
    }
    pub fn clear(&mut self) {
        self.lines.clear();
        self.bytes = 0;
    }
    pub fn lines(&self) -> &VecDeque<String> {
        &self.lines
    }
    pub fn byte_len(&self) -> usize {
        self.bytes
    }
}

fn append_lines(
    lines: &mut VecDeque<String>,
    bytes: &mut usize,
    text: &str,
    line_limit: usize,
    byte_limit: usize,
) {
    for line in redact_text_cow(text).lines() {
        let mut line = line.to_owned();
        if line.len() > byte_limit {
            let mut start = line.len() - byte_limit;
            while !line.is_char_boundary(start) {
                start += 1;
            }
            line = line[start..].to_owned();
        }
        *bytes += line.len();
        lines.push_back(line);
        while lines.len() > line_limit || *bytes > byte_limit {
            *bytes -= lines.pop_front().expect("overfull ring has a line").len();
        }
    }
}

#[derive(Debug)]
pub struct CommandLogRing {
    next_id: u64,
    entries: VecDeque<DiagnosticContext>,
    include_background_probes: bool,
    revision: u64,
}

impl Default for CommandLogRing {
    fn default() -> Self {
        Self {
            next_id: 1,
            entries: VecDeque::new(),
            include_background_probes: false,
            revision: 0,
        }
    }
}

impl CommandLogRing {
    pub const LIMIT: usize = 500;

    pub fn allocate_id(&mut self) -> CommandId {
        let id = CommandId::new(self.next_id);
        self.next_id = self.next_id.checked_add(1).expect("command ids exhausted");
        id
    }

    pub fn push(&mut self, context: DiagnosticContext) {
        let existing = self
            .entries
            .iter()
            .position(|entry| entry.command_id() == context.command_id());
        if context.origin() == CommandOrigin::BackgroundProbe
            && context.exit_code() == Some(0)
            && !context.is_failed()
            && !self.include_background_probes
            && existing.is_none()
        {
            return;
        }
        if let Some(ix) = existing {
            self.entries[ix] = context;
        } else {
            if self.entries.len() == Self::LIMIT {
                self.entries.pop_front();
            }
            self.entries.push_back(context);
        }
        self.revision = self
            .revision
            .checked_add(1)
            .expect("command log revisions exhausted");
    }
    pub fn is_background_probe_logging_enabled(&self) -> bool {
        self.include_background_probes
    }
    pub fn record_elevation(
        &mut self,
        outcome: crate::ports::ElevationOutcome,
    ) -> crate::ports::ElevationOutcome {
        let mut ids = std::collections::BTreeMap::new();
        let logs = outcome
            .logs()
            .iter()
            .map(|context| {
                let id = self.allocate_id();
                ids.insert(context.command_id(), id);
                let context = context.clone().with_command_id(id);
                self.push(context.clone());
                context
            })
            .collect();
        let result = outcome.result().clone().map_err(|error| {
            if let Some(context) = error.diagnostic().cloned()
                && let Some(id) = ids.get(&context.command_id())
            {
                error.with_diagnostic(context.with_command_id(*id))
            } else {
                error
            }
        });
        crate::ports::ElevationOutcome::new(result, logs)
    }
    pub fn set_include_background_probes(&mut self, include: bool) {
        self.include_background_probes = include;
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn entries(&self) -> &VecDeque<DiagnosticContext> {
        &self.entries
    }
}
