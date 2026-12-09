//! Todo providers. The first provider reads and writes a todo.txt file.
//!
//! Item IDs are `todo-<line index>`. They are stable until lines are inserted
//! or removed above an item. Replace this with a real ID scheme before using
//! providers that edit the file outside the hub.

use std::path::PathBuf;

use anyhow::{anyhow, Context};
use async_trait::async_trait;
use tokio::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoItem {
    pub id: String,
    pub label: String,
    pub checked: bool,
}

#[async_trait]
pub trait TodoProvider: Send + Sync {
    async fn list(&self) -> anyhow::Result<Vec<TodoItem>>;
    async fn set_done(&self, item_id: &str, done: bool) -> anyhow::Result<()>;
}

pub fn item_id(line: usize) -> String {
    format!("todo-{line}")
}

pub fn line_of(item_id: &str) -> Option<usize> {
    item_id.strip_prefix("todo-")?.parse().ok()
}

/// Parse todo.txt content. Completed items start with "x ". Blank lines are skipped.
pub fn parse_todo(content: &str) -> Vec<TodoItem> {
    content
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(i, line)| {
            let (checked, label) = match line.strip_prefix("x ") {
                Some(rest) => (true, rest),
                None => (false, line),
            };
            TodoItem {
                id: item_id(i),
                label: label.trim().to_owned(),
                checked,
            }
        })
        .collect()
}

/// Return the file content with one line's done state changed, or `None` if
/// there is no such non-blank line.
pub fn set_line_done(content: &str, line: usize, done: bool) -> Option<String> {
    let mut lines: Vec<String> = content.lines().map(str::to_owned).collect();
    let current = lines.get(line)?;
    if current.trim().is_empty() {
        return None;
    }
    let is_done = current.starts_with("x ");
    let updated = match (done, is_done) {
        (true, false) => format!("x {current}"),
        (false, true) => current[2..].to_owned(),
        _ => current.clone(),
    };
    lines[line] = updated;
    let mut out = lines.join("\n");
    if content.ends_with('\n') {
        out.push('\n');
    }
    Some(out)
}

pub struct TodoTxt {
    path: PathBuf,
    /// Serializes read-modify-write cycles within this process.
    write_lock: Mutex<()>,
}

impl TodoTxt {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            write_lock: Mutex::new(()),
        }
    }
}

#[async_trait]
impl TodoProvider for TodoTxt {
    async fn list(&self) -> anyhow::Result<Vec<TodoItem>> {
        let content = tokio::fs::read_to_string(&self.path)
            .await
            .with_context(|| format!("reading {}", self.path.display()))?;
        Ok(parse_todo(&content))
    }

    async fn set_done(&self, item_id: &str, done: bool) -> anyhow::Result<()> {
        let line = line_of(item_id).ok_or_else(|| anyhow!("malformed item id {item_id}"))?;
        let _guard = self.write_lock.lock().await;
        let content = tokio::fs::read_to_string(&self.path)
            .await
            .with_context(|| format!("reading {}", self.path.display()))?;
        let updated =
            set_line_done(&content, line, done).ok_or_else(|| anyhow!("no todo item {item_id}"))?;
        // Write to a temp file and rename so a crash never leaves a half-written list.
        let tmp = self.path.with_extension("txt.tmp");
        tokio::fs::write(&tmp, updated).await?;
        tokio::fs::rename(&tmp, &self.path).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_open_and_done_items_with_stable_ids() {
        let items = parse_todo("buy milk\nx file taxes\n\nfix sink\n");
        assert_eq!(items.len(), 3);
        assert_eq!(
            items[0],
            TodoItem {
                id: "todo-0".into(),
                label: "buy milk".into(),
                checked: false
            }
        );
        assert_eq!(
            items[1],
            TodoItem {
                id: "todo-1".into(),
                label: "file taxes".into(),
                checked: true
            }
        );
        assert_eq!(items[2].id, "todo-3", "blank line keeps its index");
    }

    #[test]
    fn toggles_done_state_and_keeps_trailing_newline() {
        let content = "buy milk\nfix sink\n";
        let done = set_line_done(content, 1, true).unwrap();
        assert_eq!(done, "buy milk\nx fix sink\n");
        let undone = set_line_done(&done, 1, false).unwrap();
        assert_eq!(undone, content);
    }

    #[test]
    fn rejects_blank_and_missing_lines() {
        assert!(set_line_done("a\n\nb\n", 1, true).is_none());
        assert!(set_line_done("a\n", 5, true).is_none());
    }

    #[test]
    fn line_of_roundtrips() {
        assert_eq!(line_of(&item_id(7)), Some(7));
        assert_eq!(line_of("nope"), None);
    }
}
