//! Join a second recording onto an earlier meeting: "continue recording" a meeting, or
//! stitching together a call that was cut off and picked up again. The transcript of the
//! second recording is appended to the first (its times shifted to follow on), notes are
//! joined, and the second meeting entry is removed. Files on disk are left alone.

use sqlx::Row;
use tauri::State;

use crate::state::AppState;

/// Seconds of gap put between the end of the first recording and the start of the next.
const GAP: f64 = 1.0;

/// How far to shift the second recording's times so they follow the first.
pub fn offset_after(last_end: Option<f64>) -> f64 {
    last_end.map(|e| e.max(0.0) + GAP).unwrap_or(0.0)
}

/// Notes of both recordings, first then second, skipping empty ones.
pub fn join_notes(first: &str, second: &str) -> String {
    match (first.trim(), second.trim()) {
        ("", s) => s.to_string(),
        (f, "") => f.to_string(),
        (f, s) => format!("{f}\n\n{s}"),
    }
}

#[tauri::command]
pub async fn meetings_merge(
    state: State<'_, AppState>,
    target_id: String,
    source_id: String,
) -> Result<usize, String> {
    if target_id == source_id {
        return Err("A meeting can't be joined to itself.".to_string());
    }
    let pool = state.db_manager.pool();
    let notes = |id: String| async move {
        sqlx::query("SELECT notes_markdown FROM meeting_notes WHERE meeting_id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .and_then(|r| {
                r.try_get::<Option<String>, _>("notes_markdown")
                    .ok()
                    .flatten()
            })
            .unwrap_or_default()
    };
    let (first, second) = (
        notes(target_id.clone()).await,
        notes(source_id.clone()).await,
    );
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    for id in [&target_id, &source_id] {
        let exists = sqlx::query("SELECT 1 FROM meetings WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        if exists.is_none() {
            return Err("That meeting no longer exists.".to_string());
        }
    }

    let last_end: Option<f64> =
        sqlx::query("SELECT MAX(audio_end_time) AS m FROM transcripts WHERE meeting_id = ?")
            .bind(&target_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| e.to_string())?
            .try_get("m")
            .ok();
    let offset = offset_after(last_end);

    let moved = sqlx::query(
        "UPDATE transcripts SET meeting_id = ?, \
         audio_start_time = audio_start_time + ?, audio_end_time = audio_end_time + ? \
         WHERE meeting_id = ?",
    )
    .bind(&target_id)
    .bind(offset)
    .bind(offset)
    .bind(&source_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?
    .rows_affected() as usize;

    let joined = join_notes(&first, &second);
    if !joined.is_empty() && joined != first.trim() {
        let now = chrono::Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO meeting_notes (meeting_id, notes_markdown, created_at, updated_at) VALUES (?, ?, ?, ?) \
             ON CONFLICT(meeting_id) DO UPDATE SET notes_markdown = excluded.notes_markdown, updated_at = excluded.updated_at",
        )
        .bind(&target_id)
        .bind(&joined)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    }

    sqlx::query("DELETE FROM meetings WHERE id = ?")
        .bind(&source_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    sqlx::query("UPDATE meetings SET updated_at = ? WHERE id = ?")
        .bind(chrono::Utc::now().to_rfc3339())
        .bind(&target_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

    tx.commit().await.map_err(|e| e.to_string())?;
    log::info!("Merged meeting {source_id} into {target_id} ({moved} lines, +{offset:.1}s)");
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_recording_follows_the_first() {
        assert_eq!(offset_after(Some(167.5)), 168.5);
        assert_eq!(offset_after(None), 0.0);
        assert_eq!(offset_after(Some(-3.0)), 1.0);
    }

    #[test]
    fn notes_are_joined_without_blanks() {
        assert_eq!(join_notes("a", "b"), "a\n\nb");
        assert_eq!(join_notes("", "b"), "b");
        assert_eq!(join_notes("a", "  "), "a");
        assert_eq!(join_notes(" ", ""), "");
    }
}

/// Combine saved meetings without changing any source row or sharing its audio folder.
#[tauri::command]
pub async fn meetings_merge_copy(
    state: State<'_, AppState>,
    meeting_ids: Vec<String>,
    title: String,
) -> Result<String, String> {
    let root = crate::audio::recording_preferences::get_default_recordings_folder();
    merge_copy(state.db_manager.pool(), &root, &meeting_ids, &title)
        .await
        .map_err(|e| e.to_string())
}

fn json_note(value: &serde_json::Value, text: &mut String) {
    match value {
        serde_json::Value::String(s) => text.push_str(s),
        serde_json::Value::Array(items) => {
            for item in items {
                json_note(item, text);
            }
        }
        serde_json::Value::Object(obj) => {
            for key in ["markdown", "text", "content", "blocks", "summary_json"] {
                if let Some(v) = obj
                    .get(key)
                    .filter(|v| !v.is_null() && v.as_str() != Some(""))
                {
                    json_note(v, text);
                    break;
                }
            }
            if obj.contains_key("content") {
                text.push('\n');
            }
            if let Some(children) = obj.get("children") {
                json_note(children, text);
            }
        }
        _ => {}
    }
}

fn source_notes(root: &std::path::Path, row: &sqlx::sqlite::SqliteRow) -> anyhow::Result<String> {
    let mut text = row
        .try_get::<Option<String>, _>("notes_markdown")?
        .unwrap_or_default();
    if text.trim().is_empty() {
        if let Some(raw) = row
            .try_get::<Option<String>, _>("notes_json")?
            .filter(|s| !s.trim().is_empty())
        {
            json_note(&serde_json::from_str(&raw)?, &mut text);
        }
    }
    if let Some(folder) = row.try_get::<Option<String>, _>("folder_path")? {
        if std::path::Path::new(&folder).try_exists()? {
            let dir = crate::capture::files::checked_folder_in(root, &folder)
                .map_err(anyhow::Error::msg)?;
            let file = dir.join("notes.md");
            if file.try_exists()? {
                anyhow::ensure!(file.symlink_metadata()?.is_file(), "Invalid notes file.");
                let disk = std::fs::read_to_string(file)?;
                if disk.trim() != text.trim() {
                    text = join_notes(&text, &disk);
                }
            }
        }
    }
    Ok(text)
}

async fn merge_copy(
    pool: &sqlx::SqlitePool,
    root: &std::path::Path,
    ids: &[String],
    title: &str,
) -> anyhow::Result<String> {
    use anyhow::ensure;
    use uuid::Uuid;
    ensure!(
        !title.trim().is_empty(),
        "Enter a title for the combined meeting."
    );
    ensure!(
        ids.len() >= 2
            && ids.iter().all(|id| !id.trim().is_empty())
            && ids.iter().collect::<std::collections::HashSet<_>>().len() == ids.len(),
        "Choose at least two different meetings."
    );

    let mut tx = pool.begin().await?;
    let mut sources = Vec::new();
    for id in ids {
        let row = sqlx::query(
            "SELECT julianday(m.created_at) AS day, m.folder_path, n.notes_markdown, n.notes_json
            FROM meetings m LEFT JOIN meeting_notes n ON n.meeting_id=m.id WHERE m.id=?",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| anyhow::anyhow!("That meeting no longer exists."))?;
        let day: f64 = row.try_get("day")?;
        sources.push((day, id, source_notes(root, &row)?));
    }
    sources.sort_by(|a, b| a.0.total_cmp(&b.0));
    let id = format!("meeting-{}", Uuid::new_v4());
    let now = chrono::Utc::now().to_rfc3339();
    std::fs::create_dir_all(root)?;
    // The guard removes only our newly-created folder on any failure before commit.
    let dir = tempfile::Builder::new()
        .prefix("merged-")
        .tempdir_in(root)?;
    sqlx::query(
        "INSERT INTO meetings (id,title,created_at,updated_at,folder_path) VALUES (?,?,?,?,?)",
    )
    .bind(&id)
    .bind(title.trim())
    .bind(&now)
    .bind(&now)
    .bind(dir.path().to_string_lossy().as_ref())
    .execute(&mut *tx)
    .await?;

    let mut offset = 0.0;
    let mut notes = String::new();
    for (_, source, part) in sources {
        notes = join_notes(&notes, &part);
        let lines = sqlx::query("SELECT transcript,timestamp,speaker,audio_start_time,audio_end_time,duration
            FROM transcripts WHERE meeting_id=? ORDER BY COALESCE(audio_start_time,0),timestamp,rowid")
            .bind(source).fetch_all(&mut *tx).await?;
        let mut last: Option<f64> = None;
        for line in lines {
            let start = line
                .try_get::<Option<f64>, _>("audio_start_time")?
                .unwrap_or(last.unwrap_or(0.0))
                .max(0.0);
            let duration = line
                .try_get::<Option<f64>, _>("duration")?
                .filter(|v| *v >= 0.0);
            let end = line
                .try_get::<Option<f64>, _>("audio_end_time")?
                .unwrap_or(start + duration.unwrap_or(0.0))
                .max(start);
            last = Some(end.max(last.unwrap_or(0.0)));
            sqlx::query("INSERT INTO transcripts (id,meeting_id,transcript,timestamp,speaker,audio_start_time,audio_end_time,duration)
                VALUES (?,?,?,?,?,?,?,?)")
                .bind(format!("transcript-{}", Uuid::new_v4())).bind(&id)
                .bind(line.try_get::<String,_>("transcript")?).bind(line.try_get::<String,_>("timestamp")?)
                .bind(line.try_get::<Option<String>,_>("speaker")?)
                .bind(start + offset).bind(end + offset).bind(duration.unwrap_or(end-start))
                .execute(&mut *tx).await?;
        }
        offset += offset_after(last);
    }
    if !notes.is_empty() {
        std::fs::write(dir.path().join("notes.md"), &notes)?;
        sqlx::query("INSERT INTO meeting_notes (meeting_id,notes_markdown,created_at,updated_at) VALUES (?,?,?,?)")
            .bind(&id).bind(&notes).bind(&now).bind(&now).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    let _ = dir.keep();
    Ok(id)
}

#[cfg(test)]
mod copy_tests {
    use super::*;

    #[tokio::test]
    async fn copy_saved_meetings_is_ordered_independent_and_atomic() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let first = root.join("first");
        std::fs::create_dir(&first)?;
        std::fs::write(first.join("notes.md"), "Introduction")?;
        std::fs::write(first.join("audio.mp4"), "original")?;
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        for migration in [
            include_str!("../migrations/20250916100000_initial_schema.sql"),
            include_str!("../migrations/20251006000000_add_audio_sync_fields.sql"),
            include_str!("../migrations/20251110000001_add_speaker_field.sql"),
            include_str!("../migrations/20251223000000_add_meeting_notes.sql"),
        ] {
            sqlx::raw_sql(migration).execute(&pool).await?;
        }
        sqlx::raw_sql("INSERT INTO meetings(id,title,created_at,updated_at) VALUES ('a','First','2026-01-01','t'), ('b','Second','2026-01-02','t');
            INSERT INTO meeting_notes(meeting_id,notes_markdown,created_at,updated_at) VALUES ('b','Conclusion','t','t');
            INSERT INTO transcripts(id,meeting_id,transcript,timestamp,speaker,audio_start_time,audio_end_time,duration,summary)
            VALUES ('one','a','Hello','t','Ana',0,3,NULL,'old'),('two','b','Bye','t','Ben',1,NULL,5,'stale');")
            .execute(&pool).await?;
        sqlx::query("UPDATE meetings SET folder_path=? WHERE id='a'")
            .bind(first.to_string_lossy().as_ref())
            .execute(&pool)
            .await?;
        let ids = ["b".to_string(), "a".to_string()];
        for invalid in [
            vec!["a".into()],
            vec!["a".into(), "a".into()],
            vec!["a".into(), "gone".into()],
        ] {
            assert!(merge_copy(&pool, root, &invalid, "Copy").await.is_err());
        }
        assert!(merge_copy(&pool, root, &ids, " ").await.is_err());
        sqlx::query("CREATE TRIGGER reject_notes BEFORE INSERT ON meeting_notes BEGIN SELECT RAISE(ABORT,'test'); END")
            .execute(&pool).await?;
        assert!(merge_copy(&pool, root, &ids, "Copy").await.is_err());
        assert_eq!(std::fs::read_dir(root)?.count(), 1);
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM meetings")
                .fetch_one(&pool)
                .await?,
            2
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM transcripts")
                .fetch_one(&pool)
                .await?,
            2
        );
        sqlx::query("DROP TRIGGER reject_notes")
            .execute(&pool)
            .await?;
        let id = merge_copy(&pool, root, &ids, " Combined ").await?;
        let row = sqlx::query("SELECT folder_path, title, notes_markdown FROM meetings JOIN meeting_notes ON meeting_id=id WHERE id=?")
            .bind(&id).fetch_one(&pool).await?;
        assert_eq!(row.get::<String, _>("title"), "Combined");
        let folder =
            crate::capture::files::checked_folder_in(root, row.get("folder_path")).unwrap();
        assert_ne!(folder, first);
        assert_eq!(
            std::fs::read_to_string(folder.join("notes.md"))?,
            "Introduction\n\nConclusion"
        );
        assert_eq!(
            row.get::<String, _>("notes_markdown"),
            "Introduction\n\nConclusion"
        );
        assert_eq!(
            std::fs::read_to_string(first.join("audio.mp4"))?,
            "original"
        );
        assert!(!folder.join("audio.mp4").exists());
        let rows: Vec<(String, String, f64, f64, f64)> = sqlx::query_as(
            "SELECT transcript,speaker,audio_start_time,audio_end_time,duration
            FROM transcripts WHERE meeting_id=? AND summary IS NULL ORDER BY audio_start_time",
        )
        .bind(id)
        .fetch_all(&pool)
        .await?;
        assert_eq!(
            rows,
            vec![
                ("Hello".into(), "Ana".into(), 0., 3., 3.),
                ("Bye".into(), "Ben".into(), 5., 10., 5.)
            ]
        );
        assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM transcripts WHERE meeting_id IN ('a','b') AND summary IS NOT NULL").fetch_one(&pool).await?,2);
        Ok(())
    }
}
