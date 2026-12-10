//! Full-text search (SQLite FTS5, from rusqlite's bundled build) over tasks,
//! journal, memories, messages and untriaged inbox items. Always filtered by
//! workspace: every FTS table is joined back to its source table and the
//! source's `workspace_id` is compared.

use crate::error::Result;
use crate::model::{SearchHit, SearchKind};
use crate::Store;
use rusqlite::params;

/// Turn free text into a safe FTS5 query: each word becomes a quoted prefix
/// term (`"word"*`), all required. FTS operators typed by the user are thus
/// plain text. Returns `None` when there is nothing to search for.
pub(crate) fn fts_query(words: &str) -> Option<String> {
    let terms: Vec<String> = words
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(12)
        .map(|w| format!("\"{}\"*", w.to_lowercase()))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

const SEARCH_SQL: &str = "
SELECT kind, id, seq, snip, created_ms, rank FROM (
    SELECT 'task' AS kind, t.id, t.seq,
           snippet(tasks_fts, -1, '', '', '...', 12) AS snip,
           t.created_ms, bm25(tasks_fts) AS rank
    FROM tasks_fts JOIN tasks t ON t.rowid = tasks_fts.rowid
    WHERE tasks_fts MATCH ?1 AND t.workspace_id = ?2
  UNION ALL
    SELECT 'journal', j.id, j.seq, snippet(journal_fts, -1, '', '', '...', 12),
           j.created_ms, bm25(journal_fts)
    FROM journal_fts JOIN journal_entries j ON j.rowid = journal_fts.rowid
    WHERE journal_fts MATCH ?1 AND j.workspace_id = ?2
  UNION ALL
    SELECT 'memory', m.id, m.seq, snippet(memories_fts, -1, '', '', '...', 12),
           m.created_ms, bm25(memories_fts)
    FROM memories_fts JOIN memories m ON m.rowid = memories_fts.rowid
    WHERE memories_fts MATCH ?1 AND m.workspace_id = ?2
  UNION ALL
    SELECT 'message', g.id, NULL, snippet(messages_fts, -1, '', '', '...', 12),
           g.created_ms, bm25(messages_fts)
    FROM messages_fts JOIN messages g ON g.rowid = messages_fts.rowid
    WHERE messages_fts MATCH ?1 AND g.workspace_id = ?2
  UNION ALL
    SELECT 'inbox', i.id, i.seq, snippet(inbox_fts, -1, '', '', '...', 12),
           i.created_ms, bm25(inbox_fts)
    FROM inbox_fts JOIN inbox i ON i.rowid = inbox_fts.rowid
    WHERE inbox_fts MATCH ?1 AND i.workspace_id = ?2 AND i.triaged = 0
)
ORDER BY rank, created_ms DESC
LIMIT ?3";

impl Store {
    /// Search one workspace for all of `words` (prefix match, any order,
    /// case and accent insensitive). Best matches first, at most `limit`.
    /// Text the user types is never interpreted as FTS syntax.
    pub fn search(&self, workspace_id: &str, words: &str, limit: u32) -> Result<Vec<SearchHit>> {
        let Some(q) = fts_query(words) else {
            return Ok(Vec::new());
        };
        let mut stmt = self.conn().prepare(SEARCH_SQL)?;
        let rows = stmt.query_map(params![q, workspace_id, limit], |r| {
            let kind = match r.get::<_, String>(0)?.as_str() {
                "task" => SearchKind::Task,
                "journal" => SearchKind::Journal,
                "memory" => SearchKind::Memory,
                "message" => SearchKind::Message,
                _ => SearchKind::Inbox,
            };
            Ok(SearchHit {
                kind,
                id: r.get(1)?,
                seq: r.get(2)?,
                snippet: r.get(3)?,
                created_ms: r.get(4)?,
                rank: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Rebuild every search index from its source table. Needed after a
    /// `VACUUM` (which may renumber rowids) or to repair a damaged index.
    pub fn rebuild_search_index(&self) -> Result<()> {
        self.atomically(|s| {
            for t in ["tasks_fts", "journal_fts", "memories_fts", "inbox_fts"] {
                s.conn()
                    .execute_batch(&format!("INSERT INTO {t} ({t}) VALUES ('rebuild')"))?;
            }
            // Tool output is deliberately not indexed, so no plain 'rebuild'.
            s.conn().execute_batch(
                "INSERT INTO messages_fts (messages_fts) VALUES ('delete-all');
                 INSERT INTO messages_fts (rowid, text)
                     SELECT rowid, text FROM messages WHERE role <> 'tool';",
            )?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::fts_query;

    #[test]
    fn query_is_quoted_prefix_terms() {
        assert_eq!(fts_query("Cert renew"), Some("\"cert\"* \"renew\"*".into()));
        assert_eq!(
            fts_query("a OR b NOT \"c\" NEAR(d)"),
            Some("\"a\"* \"or\"* \"b\"* \"not\"* \"c\"* \"near\"* \"d\"*".into())
        );
        assert_eq!(fts_query("  ** -- "), None);
    }
}
