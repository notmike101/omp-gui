use crate::workspace::Root;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[cfg(test)]
pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    open_with_boot(path, None)
}

pub fn open_with_boot(path: &Path, boot: Option<u64>) -> rusqlite::Result<Connection> {
    let mut conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 3000;",
    )?;
    let version: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version > 5 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    if version == 0 {
        conn.execute_batch(
            "BEGIN IMMEDIATE;
             CREATE TABLE project (id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE);
             CREATE TABLE workspace (
                 id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES project(id),
                 name TEXT NOT NULL, UNIQUE(project_id, name));
             CREATE TABLE root (
                 id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL REFERENCES workspace(id),
                 path TEXT NOT NULL, position INTEGER NOT NULL, environment TEXT NOT NULL);
             CREATE TABLE session (
                 id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL REFERENCES workspace(id),
                 root_id TEXT NOT NULL REFERENCES root(id),
                 name TEXT NOT NULL, status TEXT NOT NULL, omp_file TEXT UNIQUE,
                 model TEXT, context_ids TEXT NOT NULL, created TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                 updated TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
             CREATE TABLE mutation (
                 id TEXT PRIMARY KEY, session_id TEXT NOT NULL REFERENCES session(id),
                 digest BLOB NOT NULL);
             CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             PRAGMA user_version = 1;
             COMMIT;"
        )?;
    }
    if version < 2 {
        if version > 0 {
            let backup = path.with_extension("pre-v2.db");
            if !backup.is_file() {
                conn.backup(rusqlite::MAIN_DB, backup, None)?;
            }
        }
        conn.execute_batch(
            "BEGIN IMMEDIATE;
             ALTER TABLE root ADD COLUMN removed INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE session ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE session ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
             CREATE TABLE worktree (
                id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL REFERENCES workspace(id),
                source_root_id TEXT NOT NULL REFERENCES root(id),
                root_id TEXT NOT NULL REFERENCES root(id), registration TEXT NOT NULL);
             PRAGMA user_version = 2;
             COMMIT;",
        )?;
    }
    if version < 3 {
        if version == 2 {
            let backup = path.with_extension("pre-v3.db");
            if !backup.is_file() {
                conn.backup(rusqlite::MAIN_DB, backup, None)?;
            }
        }
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             BEGIN IMMEDIATE;
             CREATE TABLE session_v3 (
                 id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL REFERENCES workspace(id),
                 root_id TEXT NOT NULL REFERENCES root(id), name TEXT NOT NULL, status TEXT NOT NULL,
                 omp_file TEXT, model TEXT, context_ids TEXT NOT NULL,
                 created TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, updated TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                 archived INTEGER NOT NULL DEFAULT 0, pinned INTEGER NOT NULL DEFAULT 0,
                 omp_environment TEXT NOT NULL DEFAULT 'windows');
             INSERT INTO session_v3
                 SELECT s.*, r.environment FROM session s JOIN root r ON r.id=s.root_id;
             DROP TABLE session;
             ALTER TABLE session_v3 RENAME TO session;
             CREATE UNIQUE INDEX session_windows_file ON session(lower(omp_file)) WHERE omp_environment='windows';
             CREATE UNIQUE INDEX session_other_file ON session(omp_environment,omp_file) WHERE omp_environment!='windows';
             CREATE TABLE draft (
                 session_id TEXT PRIMARY KEY REFERENCES session(id) ON DELETE CASCADE,
                 text TEXT NOT NULL, revision INTEGER NOT NULL);
             PRAGMA user_version = 3;
             COMMIT;
             PRAGMA foreign_keys = ON;",
        )?;
    }
    if version < 4 {
        if version == 3 {
            let backup = path.with_extension("pre-v4.db");
            if !backup.is_file() {
                conn.backup(rusqlite::MAIN_DB, backup, None)?;
            }
        }
        conn.execute_batch(
            "BEGIN IMMEDIATE;
             ALTER TABLE session ADD COLUMN interruption_reason TEXT;
             PRAGMA user_version = 4;
             COMMIT;",
        )?;
    }
    if version < 5 {
        if version == 4 {
            let backup = path.with_extension("pre-v5.db");
            if !backup.is_file() {
                conn.backup(rusqlite::MAIN_DB, backup, None)?;
            }
        }
        conn.execute_batch(
            "BEGIN IMMEDIATE;
             ALTER TABLE session ADD COLUMN execution_cwd TEXT;
             CREATE TABLE session_context (
                 session_id TEXT NOT NULL REFERENCES session(id) ON DELETE CASCADE,
                 root_id TEXT NOT NULL REFERENCES root(id),
                 path TEXT NOT NULL, environment TEXT NOT NULL,
                 PRIMARY KEY(session_id, root_id));
             INSERT INTO session_context
                 SELECT s.id, r.id, r.path, r.environment
                 FROM session s CROSS JOIN json_each(s.context_ids) c
                 JOIN root r ON r.id=c.value;
             PRAGMA user_version = 5;
             COMMIT;",
        )?;
    }
    let tx = conn.transaction()?;
    let previous: Option<String> = tx
        .query_row(
            "SELECT value FROM settings WHERE key = 'host_boot'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let previous = previous.and_then(|value| value.parse::<u64>().ok());
    let reason = match previous.zip(boot) {
        Some((old, current)) if old != current => "os_restart",
        Some(_) => "host_exit",
        None => "host_restart_unknown",
    };
    tx.execute(
        "UPDATE session SET status = 'interrupted',
         interruption_reason = COALESCE(interruption_reason, ?1), updated = CURRENT_TIMESTAMP
         WHERE status IN ('starting','working','waiting','stopping')",
        [reason],
    )?;
    if let Some(boot) = boot {
        tx.execute(
            "INSERT INTO settings VALUES ('host_boot',?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [boot.to_string()],
        )?;
    } else {
        tx.execute("DELETE FROM settings WHERE key = 'host_boot'", [])?;
    }
    tx.commit()?;
    Ok(conn)
}

#[derive(Serialize)]
pub struct Workspace {
    pub id: String,
    pub project_id: String,
    pub project: String,
    pub name: String,
    pub roots: Vec<Root>,
    pub revision: String,
}

impl Workspace {
    fn from_parts(
        id: String,
        project_id: String,
        project: String,
        name: String,
        roots: Vec<Root>,
    ) -> Self {
        let revision = format!(
            "{:x}",
            Sha256::digest(format!("{id:?}{project_id:?}{project:?}{name:?}{roots:?}"))
        );
        Self {
            id,
            project_id,
            project,
            name,
            roots,
            revision,
        }
    }
}

fn read_root(row: &rusqlite::Row<'_>) -> rusqlite::Result<Root> {
    Ok(Root {
        id: row.get(0)?,
        path: PathBuf::from(row.get::<_, String>(1)?),
        environment: row.get(2)?,
    })
}

pub(super) fn root(db: &Connection, workspace_id: &str, root_id: &str) -> super::Result<Root> {
    let root = db.query_row(
        "SELECT id, path, environment FROM root WHERE workspace_id = ?1 AND id = ?2 AND removed = 0",
        params![workspace_id, root_id],
        read_root,
    )?;
    if root.environment != "windows" {
        return Err(super::ApiError::conflict(
            "WSL roots are unavailable in this build",
        ));
    }
    Ok(root)
}

pub fn roots(db: &Connection, workspace_id: &str) -> rusqlite::Result<Vec<Root>> {
    db.prepare(
        "SELECT id, path, environment FROM root WHERE workspace_id = ? AND removed = 0 ORDER BY position, id",
    )?
    .query_map([workspace_id], read_root)?
    .collect()
}

pub fn workspaces(db: &Connection) -> rusqlite::Result<Vec<Workspace>> {
    db.prepare("SELECT w.id, p.id, p.name, w.name FROM workspace w JOIN project p ON p.id = w.project_id ORDER BY p.name, w.name")?
        .query_map([], |row| {
            let id: String = row.get(0)?;
            let roots = roots(db,&id)?;
            Ok(Workspace::from_parts(id,row.get(1)?,row.get(2)?,row.get(3)?,roots))
        })?
        .collect()
}

pub fn add_workspace(
    db: &mut Connection,
    project: String,
    name: String,
    paths: Vec<(PathBuf, String)>,
) -> rusqlite::Result<Workspace> {
    let id = Uuid::new_v4().to_string();
    let tx = db.transaction()?;
    let project_id = tx
        .query_row("SELECT id FROM project WHERE name = ?", [&project], |row| {
            row.get(0)
        })
        .optional()?
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    tx.execute(
        "INSERT OR IGNORE INTO project (id, name) VALUES (?1, ?2)",
        params![project_id, project],
    )?;
    tx.execute(
        "INSERT INTO workspace (id, project_id, name) VALUES (?1, ?2, ?3)",
        params![id, project_id, name],
    )?;
    for (position, (path, environment)) in paths.iter().enumerate() {
        tx.execute("INSERT INTO root (id, workspace_id, path, position, environment) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![Uuid::new_v4().to_string(), id, path.to_string_lossy(), position as i64, environment])?;
    }
    let roots = roots(&tx, &id)?;
    tx.commit()?;
    Ok(Workspace::from_parts(id, project_id, project, name, roots))
}

#[derive(Clone, Debug, Serialize)]
pub struct Session {
    pub id: String,
    pub workspace_id: String,
    pub root_id: String,
    pub name: String,
    pub status: String,
    pub model: Option<String>,
    pub cwd: String,
    pub environment: String,
    pub archived: bool,
    pub pinned: bool,
    pub created: String,
    pub updated: String,
    pub omp_file: Option<String>,
    pub omp_environment: String,
    pub interruption_reason: Option<String>,
    pub root_registered: bool,
    pub execution_block: Option<String>,
    #[serde(skip)]
    pub context_ids: Vec<String>,
}

const SESSION_QUERY: &str =
    "SELECT s.id, s.workspace_id, s.root_id, s.name, s.status, s.model, COALESCE(s.execution_cwd,r.path), s.created,
            s.updated, s.omp_file, s.context_ids, s.omp_environment, s.archived, s.pinned,
            s.omp_environment, s.interruption_reason, r.removed = 0,
            CASE WHEN s.omp_environment != 'windows' THEN 'environment_unavailable'
                 WHEN r.removed != 0 THEN 'root_removed'
                 WHEN s.execution_cwd != r.path OR s.omp_environment != r.environment THEN 'root_relocated'
                 WHEN EXISTS(SELECT 1 FROM session_context c JOIN root cr ON cr.id=c.root_id
                    WHERE c.session_id=s.id AND (cr.removed != 0 OR c.path != cr.path OR c.environment != cr.environment))
                    THEN 'context_changed' END
     FROM session s JOIN root r ON r.id = s.root_id";

fn read_session(row: &rusqlite::Row<'_>) -> rusqlite::Result<Session> {
    let contexts: String = row.get(10)?;
    let context_ids = serde_json::from_str(&contexts).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(10, rusqlite::types::Type::Text, Box::new(err))
    })?;
    Ok(Session {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        root_id: row.get(2)?,
        name: row.get(3)?,
        status: row.get(4)?,
        model: row.get(5)?,
        cwd: row.get(6)?,
        environment: row.get(11)?,
        archived: row.get(12)?,
        pinned: row.get(13)?,
        created: row.get(7)?,
        updated: row.get(8)?,
        omp_file: row.get(9)?,
        omp_environment: row.get(14)?,
        interruption_reason: row.get(15)?,
        root_registered: row.get(16)?,
        execution_block: row.get(17)?,
        context_ids,
    })
}

pub fn sessions(db: &Connection) -> rusqlite::Result<Vec<Session>> {
    db.prepare(&format!(
        "{SESSION_QUERY} ORDER BY s.archived, s.pinned DESC, s.updated DESC, s.id"
    ))?
    .query_map([], read_session)?
    .collect()
}

pub fn session(db: &Connection, id: &str) -> rusqlite::Result<Session> {
    db.query_row(
        &format!("{SESSION_QUERY} WHERE s.id = ?"),
        [id],
        read_session,
    )
}

pub fn status(db: &Connection, id: &str, status: &str) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE session SET status = ?2, updated = CURRENT_TIMESTAMP,
         interruption_reason = CASE WHEN ?2 IN ('starting','interrupted') THEN interruption_reason END
         WHERE id = ?1 AND status != ?2",
        params![id, status],
    )?;
    Ok(())
}

pub(super) fn record_engine_exit(db: &Connection, id: &str, status: &str) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE session SET status = ?2, interruption_reason = 'engine_exit',
         updated = CURRENT_TIMESTAMP WHERE id = ?1",
        params![id, status],
    )?;
    Ok(())
}

pub(super) fn record_shutdown(db: &Connection) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE session SET
         interruption_reason = CASE WHEN status != 'idle' THEN 'host_shutdown' END,
         status = CASE WHEN status = 'idle' THEN 'detached' ELSE 'interrupted' END,
         updated = CURRENT_TIMESTAMP
         WHERE status IN ('starting','working','waiting','stopping','idle')",
        [],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_v2_preserving_mutations_and_scoping_linux_paths() {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().join("data.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE workspace (id TEXT PRIMARY KEY);
             CREATE TABLE root (id TEXT PRIMARY KEY, environment TEXT NOT NULL, path TEXT NOT NULL,
                removed INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE session (
                id TEXT PRIMARY KEY, workspace_id TEXT, root_id TEXT, name TEXT, status TEXT,
                omp_file TEXT UNIQUE, model TEXT, context_ids TEXT, created TEXT, updated TEXT,
                archived INTEGER, pinned INTEGER);
             CREATE TABLE mutation (id TEXT PRIMARY KEY, session_id TEXT REFERENCES session(id), digest BLOB);
             INSERT INTO workspace VALUES('w');
             INSERT INTO root(id, environment, path) VALUES
                ('a','wsl:Alpine','/home/dev/project'),('b','wsl:Ubuntu','/home/dev/project');
             INSERT INTO session VALUES('s','w','a','Test','working','/sessions/session.jsonl',NULL,'[\"b\"]',
                CURRENT_TIMESTAMP,CURRENT_TIMESTAMP,0,1);
             INSERT INTO mutation VALUES('m','s',X'11');
             CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             PRAGMA user_version = 2;",
        ).unwrap();
        drop(db);
        let db = open(&path).unwrap();
        let backup = Connection::open(path.with_extension("pre-v3.db")).unwrap();
        assert_eq!(
            backup
                .pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
                .unwrap(),
            2
        );
        let session = session(&db, "s").unwrap();
        assert_eq!(session.omp_environment, "wsl:Alpine");
        assert_eq!(session.status, "interrupted");
        assert!(session.pinned);
        assert!(session.root_registered);
        assert_eq!(
            session.execution_block.as_deref(),
            Some("environment_unavailable")
        );
        assert_eq!(session.omp_file.as_deref(), Some("/sessions/session.jsonl"));
        db.execute("UPDATE root SET path='/home/dev/moved' WHERE id='b'", [])
            .unwrap();
        assert_eq!(
            super::session(&db, "s").unwrap().execution_block.as_deref(),
            Some("environment_unavailable")
        );
        assert_eq!(
            db.query_row("SELECT digest FROM mutation WHERE id='m'", [], |r| r
                .get::<_, Vec<u8>>(0))
                .unwrap(),
            [0x11]
        );
        let duplicate = |id: &str, root: &str, environment: &str| {
            db.execute(
            "INSERT INTO session (id,workspace_id,root_id,name,status,omp_file,context_ids,omp_environment)
              VALUES (?1,'w',?2,'Test','detached','/sessions/session.jsonl','[]',?3)", params![id,root,environment])
        };
        duplicate("other", "b", "wsl:Ubuntu").unwrap();
        assert!(duplicate("collision", "a", "wsl:Alpine").is_err());
        assert!(
            db.prepare("PRAGMA foreign_key_check")
                .unwrap()
                .query([])
                .unwrap()
                .next()
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn restart_marks_work_interrupted_without_replaying_it() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("data.db");
        let mut db = open(&path).unwrap();
        let ws = add_workspace(
            &mut db,
            "P".into(),
            "W".into(),
            vec![(temp.path().into(), "windows".into())],
        )
        .unwrap();
        db.execute(
            "INSERT INTO session (id, workspace_id, root_id, name, status, context_ids)
            VALUES ('s', ?1, ?2, 'test', 'working', '[]')",
            params![ws.id, ws.roots[0].id],
        )
        .unwrap();
        db.execute("INSERT INTO mutation VALUES ('m', 's', X'11')", [])
            .unwrap();
        drop(db);
        let db = open(&path).unwrap();
        assert_eq!(session(&db, "s").unwrap().status, "interrupted");
        assert_eq!(
            db.query_row("SELECT count(*) FROM mutation", [], |r| r.get::<_, u32>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn recovery_distinguishes_boot_change_and_confirmed_shutdown() {
        let path = tempfile::tempdir().unwrap();
        let file = path.path().join("data.db");
        let mut db = open_with_boot(&file, Some(11)).unwrap();
        let ws = add_workspace(
            &mut db,
            "P".into(),
            "W".into(),
            vec![(path.path().into(), "windows".into())],
        )
        .unwrap();
        db.execute(
            "INSERT INTO session (id, workspace_id, root_id, name, status, context_ids)
             VALUES ('s', ?1, ?2, 'test', 'working', '[]')",
            params![ws.id, ws.roots[0].id],
        )
        .unwrap();
        drop(db);
        let db = open_with_boot(&file, Some(11)).unwrap();
        assert_eq!(
            session(&db, "s").unwrap().interruption_reason.as_deref(),
            Some("host_exit")
        );
        status(&db, "s", "working").unwrap();
        drop(db);
        let db = open_with_boot(&file, Some(12)).unwrap();
        assert_eq!(
            session(&db, "s").unwrap().interruption_reason.as_deref(),
            Some("os_restart")
        );
        status(&db, "s", "starting").unwrap();
        status(&db, "s", "interrupted").unwrap();
        assert_eq!(
            session(&db, "s").unwrap().interruption_reason.as_deref(),
            Some("os_restart")
        );
        status(&db, "s", "working").unwrap();
        record_shutdown(&db).unwrap();
        drop(db);
        let db = open_with_boot(&file, Some(13)).unwrap();
        let record = session(&db, "s").unwrap();
        assert_eq!(record.status, "interrupted");
        assert_eq!(record.interruption_reason.as_deref(), Some("host_shutdown"));
        status(&db, "s", "working").unwrap();
        drop(db);
        let db = open_with_boot(&file, None).unwrap();
        assert_eq!(
            session(&db, "s").unwrap().interruption_reason.as_deref(),
            Some("host_restart_unknown")
        );
    }
}
