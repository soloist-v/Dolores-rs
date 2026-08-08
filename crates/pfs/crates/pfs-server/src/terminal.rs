use anyhow::{bail, Context};
use pfs_common::types::PtySize;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

const FORMAT_VERSION: u32 = 1;
const OUTPUT_BUFFER_SIZE: usize = 8 * 1024;
pub const DEFAULT_SCROLLBACK_ROWS: usize = 0;
pub const MAX_SCROLLBACK_ROWS: usize = 10_000;

pub type SharedVirtualTerminal = Arc<Mutex<VirtualTerminal>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualTerminalConfig {
    pub rows: u16,
    pub cols: u16,
    pub scrollback_rows: usize,
}

impl VirtualTerminalConfig {
    pub fn screen(rows: u16, cols: u16) -> Self {
        Self {
            rows,
            cols,
            scrollback_rows: DEFAULT_SCROLLBACK_ROWS,
        }
    }
}

pub struct VirtualTerminal {
    parser: vt100::Parser,
    source_end_offset: u64,
    rows: u16,
    cols: u16,
}

impl VirtualTerminal {
    pub fn new(config: VirtualTerminalConfig) -> Self {
        let rows = config.rows.max(1);
        let cols = config.cols.max(1);
        let scrollback_rows = config.scrollback_rows.min(MAX_SCROLLBACK_ROWS);
        Self {
            parser: vt100::Parser::new(rows, cols, scrollback_rows),
            source_end_offset: 0,
            rows,
            cols,
        }
    }

    pub fn process(&mut self, data: &[u8]) {
        self.parser.process(data);
        self.source_end_offset = self.source_end_offset.saturating_add(data.len() as u64);
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        self.parser.screen_mut().set_size(rows, cols);
        self.rows = rows;
        self.cols = cols;
    }

    pub fn source_end_offset(&self) -> u64 {
        self.source_end_offset
    }

    pub fn size(&self) -> PtySize {
        PtySize {
            rows: self.rows,
            cols: self.cols,
        }
    }

    pub fn snapshot(&self) -> TerminalScreenSnapshot {
        TerminalScreenSnapshot {
            content: normalize_screen_contents(&self.parser.screen().contents()),
            source_end_offset: self.source_end_offset,
            rows: self.rows,
            cols: self.cols,
            source: TerminalSnapshotSource::Live,
            replay_exact: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TerminalSnapshotSource {
    Live,
    Persisted,
    Replayed,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TerminalScreenSnapshot {
    pub content: String,
    pub source_end_offset: u64,
    pub rows: u16,
    pub cols: u16,
    pub source: TerminalSnapshotSource,
    pub replay_exact: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredTerminalSnapshot {
    version: u32,
    source_end_offset: u64,
    rows: u16,
    cols: u16,
    content: String,
    replay_exact: bool,
}

impl From<&TerminalScreenSnapshot> for StoredTerminalSnapshot {
    fn from(snapshot: &TerminalScreenSnapshot) -> Self {
        Self {
            version: FORMAT_VERSION,
            source_end_offset: snapshot.source_end_offset,
            rows: snapshot.rows,
            cols: snapshot.cols,
            content: snapshot.content.clone(),
            replay_exact: snapshot.replay_exact,
        }
    }
}

impl StoredTerminalSnapshot {
    fn into_snapshot(self) -> TerminalScreenSnapshot {
        TerminalScreenSnapshot {
            content: self.content,
            source_end_offset: self.source_end_offset,
            rows: self.rows,
            cols: self.cols,
            source: TerminalSnapshotSource::Persisted,
            replay_exact: self.replay_exact,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TerminalResizeEvent {
    version: u32,
    #[serde(rename = "type")]
    kind: String,
    offset: u64,
    rows: u16,
    cols: u16,
}

impl TerminalResizeEvent {
    fn new(offset: u64, rows: u16, cols: u16) -> Self {
        Self {
            version: FORMAT_VERSION,
            kind: "resize".to_string(),
            offset,
            rows,
            cols,
        }
    }
}

pub fn shared_virtual_terminal(rows: u16, cols: u16) -> SharedVirtualTerminal {
    Arc::new(Mutex::new(VirtualTerminal::new(
        VirtualTerminalConfig::screen(rows, cols),
    )))
}

pub async fn write_initial_resize_event(
    proc_dir: &Path,
    rows: u16,
    cols: u16,
) -> anyhow::Result<()> {
    let event = TerminalResizeEvent::new(0, rows, cols);
    let mut encoded = serde_json::to_vec(&event)?;
    encoded.push(b'\n');
    tokio::fs::write(proc_dir.join("terminal_events.jsonl"), encoded)
        .await
        .context("write initial terminal resize event")
}

pub async fn append_resize_event(
    proc_dir: &Path,
    offset: u64,
    rows: u16,
    cols: u16,
) -> anyhow::Result<()> {
    let event = TerminalResizeEvent::new(offset, rows, cols);
    let mut encoded = serde_json::to_vec(&event)?;
    encoded.push(b'\n');
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(proc_dir.join("terminal_events.jsonl"))
        .await?;
    file.write_all(&encoded).await?;
    file.flush().await?;
    Ok(())
}

pub async fn commit_output(
    proc_dir: &Path,
    terminal: &SharedVirtualTerminal,
    data: &[u8],
) -> anyhow::Result<()> {
    let path = proc_dir.join("stdout");
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .await
        .with_context(|| format!("open {}", path.display()))?;

    let mut written = 0usize;
    while written < data.len() {
        let count = file.write(&data[written..]).await?;
        if count == 0 {
            bail!("write returned zero bytes for {}", path.display());
        }
        terminal
            .lock()
            .await
            .process(&data[written..written + count]);
        written += count;
    }
    file.flush().await?;
    Ok(())
}

pub async fn persist_snapshot(
    proc_dir: &Path,
    snapshot: &TerminalScreenSnapshot,
) -> anyhow::Result<()> {
    let path = proc_dir.join("terminal_screen.json");
    let temp_path = proc_dir.join(format!(
        "terminal_screen.{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    let encoded = serde_json::to_vec_pretty(&StoredTerminalSnapshot::from(snapshot))?;
    tokio::fs::write(&temp_path, encoded).await?;
    if let Err(error) = tokio::fs::rename(&temp_path, &path).await {
        if tokio::fs::try_exists(&path).await.unwrap_or(false) {
            tokio::fs::remove_file(&path).await?;
            tokio::fs::rename(&temp_path, &path).await?;
        } else {
            return Err(error.into());
        }
    }
    Ok(())
}

pub async fn snapshot_and_persist(
    proc_dir: &Path,
    terminal: &SharedVirtualTerminal,
) -> anyhow::Result<TerminalScreenSnapshot> {
    let snapshot = terminal.lock().await.snapshot();
    persist_snapshot(proc_dir, &snapshot).await?;
    Ok(snapshot)
}

pub async fn load_or_replay_snapshot(proc_dir: &Path) -> anyhow::Result<TerminalScreenSnapshot> {
    let stdout_path = proc_dir.join("stdout");
    let stdout_len = tokio::fs::metadata(&stdout_path)
        .await
        .with_context(|| format!("read metadata for {}", stdout_path.display()))?
        .len();

    match read_stored_snapshot(proc_dir).await {
        Ok(Some(snapshot))
            if snapshot.version == FORMAT_VERSION && snapshot.source_end_offset == stdout_len =>
        {
            return Ok(snapshot.into_snapshot());
        }
        Ok(_) => {}
        Err(error) => tracing::warn!(
            "could not read terminal snapshot under {}; replaying raw output: {error:#}",
            proc_dir.display()
        ),
    }

    let (events, replay_exact) = read_resize_events(proc_dir).await?;
    let initial_size = match events.first() {
        Some(event) if event.offset == 0 => PtySize {
            rows: event.rows,
            cols: event.cols,
        },
        _ => {
            let bytes = tokio::fs::read(proc_dir.join("pty_size"))
                .await
                .context("read pty_size for terminal replay")?;
            serde_json::from_slice::<PtySize>(&bytes)?
        }
    };

    let terminal = replay_stdout(&stdout_path, initial_size, &events).await?;
    let mut snapshot = terminal.snapshot();
    snapshot.source = TerminalSnapshotSource::Replayed;
    snapshot.replay_exact = replay_exact;
    if let Err(error) = persist_snapshot(proc_dir, &snapshot).await {
        tracing::warn!(
            "could not refresh terminal snapshot under {}: {error:#}",
            proc_dir.display()
        );
    }
    Ok(snapshot)
}

async fn read_stored_snapshot(proc_dir: &Path) -> anyhow::Result<Option<StoredTerminalSnapshot>> {
    let path = proc_dir.join("terminal_screen.json");
    let bytes = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    Ok(Some(
        serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))?,
    ))
}

async fn read_resize_events(proc_dir: &Path) -> anyhow::Result<(Vec<TerminalResizeEvent>, bool)> {
    let path = proc_dir.join("terminal_events.jsonl");
    let text = match tokio::fs::read_to_string(&path).await {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), false));
        }
        Err(error) => return Err(error.into()),
    };
    let mut events = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let event: TerminalResizeEvent = serde_json::from_str(line)
            .with_context(|| format!("parse {} line {}", path.display(), index + 1))?;
        if event.version != FORMAT_VERSION || event.kind != "resize" {
            bail!("unsupported terminal event in {}", path.display());
        }
        if events
            .last()
            .is_some_and(|previous: &TerminalResizeEvent| previous.offset > event.offset)
        {
            bail!(
                "terminal resize events are not ordered in {}",
                path.display()
            );
        }
        events.push(event);
    }
    let exact = events.first().is_some_and(|event| event.offset == 0);
    Ok((events, exact))
}

async fn replay_stdout(
    stdout_path: &Path,
    initial_size: PtySize,
    events: &[TerminalResizeEvent],
) -> anyhow::Result<VirtualTerminal> {
    let mut terminal = VirtualTerminal::new(VirtualTerminalConfig::screen(
        initial_size.rows,
        initial_size.cols,
    ));
    let mut file = tokio::fs::File::open(stdout_path).await?;
    let mut buffer = vec![0u8; OUTPUT_BUFFER_SIZE];
    let mut offset = 0u64;
    let mut event_index = usize::from(events.first().is_some_and(|event| event.offset == 0));

    loop {
        let count = file.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        let chunk_end = offset + count as u64;
        let mut chunk_position = 0usize;
        while let Some(event) = events.get(event_index) {
            if event.offset > chunk_end {
                break;
            }
            if event.offset < offset {
                bail!("terminal resize event points behind replay cursor");
            }
            let event_position = (event.offset - offset) as usize;
            terminal.process(&buffer[chunk_position..event_position]);
            terminal.resize(event.rows, event.cols);
            chunk_position = event_position;
            event_index += 1;
        }
        terminal.process(&buffer[chunk_position..count]);
        offset = chunk_end;
    }

    while let Some(event) = events.get(event_index) {
        if event.offset != offset {
            bail!("terminal resize event offset exceeds stdout length");
        }
        terminal.resize(event.rows, event.cols);
        event_index += 1;
    }
    Ok(terminal)
}

fn normalize_screen_contents(contents: &str) -> String {
    let mut rows = contents
        .split('\n')
        .map(|row| row.trim_end_matches([' ', '\t']).to_string())
        .collect::<Vec<_>>();
    while rows.last().is_some_and(String::is_empty) {
        rows.pop();
    }
    rows.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "pfs-terminal-{name}-{}",
            uuid::Uuid::new_v4().simple()
        ))
    }

    #[test]
    fn renders_cursor_updates_without_control_sequences() {
        let mut terminal = VirtualTerminal::new(VirtualTerminalConfig::screen(4, 40));
        let output = b"progress 10%\rprogress 90%\x1b[K\r\nready";
        terminal.process(output);

        let snapshot = terminal.snapshot();
        assert_eq!(snapshot.content, "progress 90%\nready");
        assert_eq!(snapshot.source_end_offset, output.len() as u64);
        assert!(!snapshot.content.contains('\x1b'));
    }

    #[test]
    fn preserves_parser_state_across_chunks() {
        let mut terminal = VirtualTerminal::new(VirtualTerminalConfig::screen(3, 20));
        terminal.process(b"plain\x1b[");
        terminal.process(b"31mred\x1b[0m");

        assert_eq!(terminal.snapshot().content, "plainred");
    }

    #[test]
    fn resize_changes_dimensions_without_caching_raw_output() {
        let mut terminal = VirtualTerminal::new(VirtualTerminalConfig {
            rows: 2,
            cols: 5,
            scrollback_rows: 0,
        });
        terminal.process(b"123456");
        terminal.resize(3, 10);

        let snapshot = terminal.snapshot();
        assert_eq!((snapshot.rows, snapshot.cols), (3, 10));
        assert_eq!(snapshot.source_end_offset, 6);
    }

    #[test]
    fn terminal_dimensions_and_scrollback_are_bounded() {
        let mut terminal = VirtualTerminal::new(VirtualTerminalConfig {
            rows: 0,
            cols: 0,
            scrollback_rows: usize::MAX,
        });
        let size = terminal.size();
        assert_eq!((size.rows, size.cols), (1, 1));

        terminal.resize(0, 0);
        let size = terminal.size();
        assert_eq!((size.rows, size.cols), (1, 1));
    }

    #[test]
    fn normalizes_only_trailing_row_whitespace() {
        assert_eq!(normalize_screen_contents("  left  \n\n   \n"), "  left");
    }

    #[tokio::test]
    async fn committed_output_advances_vt_to_raw_file_length() {
        let proc_dir = test_dir("commit");
        tokio::fs::create_dir_all(&proc_dir).await.unwrap();
        tokio::fs::write(proc_dir.join("stdout"), b"")
            .await
            .unwrap();
        let terminal = shared_virtual_terminal(4, 40);
        let output = b"\x1b[31mhello\x1b[0m";

        commit_output(&proc_dir, &terminal, output).await.unwrap();

        let snapshot = terminal.lock().await.snapshot();
        assert_eq!(snapshot.content, "hello");
        assert_eq!(snapshot.source_end_offset, output.len() as u64);
        assert_eq!(
            snapshot.source_end_offset,
            tokio::fs::metadata(proc_dir.join("stdout"))
                .await
                .unwrap()
                .len()
        );
        let _ = tokio::fs::remove_dir_all(proc_dir).await;
    }

    #[tokio::test]
    async fn historical_replay_uses_resize_events_and_then_persisted_snapshot() {
        let proc_dir = test_dir("replay");
        tokio::fs::create_dir_all(&proc_dir).await.unwrap();
        let output = b"first\r\nsecond";
        tokio::fs::write(proc_dir.join("stdout"), output)
            .await
            .unwrap();
        tokio::fs::write(
            proc_dir.join("pty_size"),
            serde_json::to_vec(&PtySize { rows: 4, cols: 20 }).unwrap(),
        )
        .await
        .unwrap();
        write_initial_resize_event(&proc_dir, 2, 10).await.unwrap();
        append_resize_event(&proc_dir, 5, 4, 20).await.unwrap();

        let replayed = load_or_replay_snapshot(&proc_dir).await.unwrap();
        assert_eq!(replayed.source, TerminalSnapshotSource::Replayed);
        assert!(replayed.replay_exact);
        assert_eq!(replayed.source_end_offset, output.len() as u64);
        assert_eq!((replayed.rows, replayed.cols), (4, 20));

        let persisted = load_or_replay_snapshot(&proc_dir).await.unwrap();
        assert_eq!(persisted.source, TerminalSnapshotSource::Persisted);
        assert!(persisted.replay_exact);
        assert_eq!(persisted.content, replayed.content);
        let _ = tokio::fs::remove_dir_all(proc_dir).await;
    }

    #[tokio::test]
    async fn old_process_without_resize_events_is_marked_best_effort() {
        let proc_dir = test_dir("legacy");
        tokio::fs::create_dir_all(&proc_dir).await.unwrap();
        tokio::fs::write(proc_dir.join("stdout"), b"legacy")
            .await
            .unwrap();
        tokio::fs::write(
            proc_dir.join("pty_size"),
            serde_json::to_vec(&PtySize { rows: 3, cols: 20 }).unwrap(),
        )
        .await
        .unwrap();

        let snapshot = load_or_replay_snapshot(&proc_dir).await.unwrap();
        assert_eq!(snapshot.source, TerminalSnapshotSource::Replayed);
        assert!(!snapshot.replay_exact);
        assert_eq!(snapshot.content, "legacy");
        let _ = tokio::fs::remove_dir_all(proc_dir).await;
    }
}
