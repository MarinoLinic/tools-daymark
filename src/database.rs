//! Bounded read-only access to the persisted monthly activity tables.
use crate::model::Activity;
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OpenFlags, params};
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const PAGE_SIZE: usize = 250;
pub const MAX_PAGE_SIZE: usize = 5000;

#[derive(Default, Serialize)]
pub struct Page {
    pub rows: Vec<Activity>,
    pub next_offset: Option<usize>,
}

pub fn months(root: &Path) -> Result<Vec<String>> {
    let directory = root.join("data");
    if !directory.exists() {
        return Ok(vec![]);
    }
    let mut names = Vec::new();
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        if let Some(month) = name.to_str().and_then(|v| v.strip_suffix(".sqlite"))
            && month_id(month)
        {
            names.push(month.to_owned());
        }
    }
    names.sort_unstable_by(|a, b| b.cmp(a));
    Ok(names)
}

fn month_id(month: &str) -> bool {
    month.len() == 7
        && chrono::NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d").is_ok()
}

pub fn connection(root: &Path, month: &str) -> Result<Connection> {
    if !month_id(month) {
        bail!("Use YYYY-MM for the monthly database");
    }
    let path: PathBuf = root.join("data").join(format!("{month}.sqlite"));
    let entry = std::fs::symlink_metadata(&path).context("Monthly database is unavailable")?;
    anyhow::ensure!(
        entry.file_type().is_file(),
        "Choose a regular monthly database"
    );
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(std::time::Duration::from_millis(750))?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
    Ok(db)
}

pub fn schema(root: &Path, month: &str) -> Result<Vec<String>> {
    let db = connection(root, month)?;
    let mut query =
        db.prepare("SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY type,name")?;
    Ok(query
        .query_map([], |value| value.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn rows(root: &Path, month: &str, search: &str, offset: usize, page: usize) -> Result<Page> {
    anyhow::ensure!(
        (1..=MAX_PAGE_SIZE).contains(&page) && offset <= i32::MAX as usize,
        "Invalid page size or offset"
    );
    anyhow::ensure!(search.len() <= 256, "Filter is too long");
    let db = connection(root, month)?;
    let youtube: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='activity_youtube')",
        [],
        |column| column.get(0),
    )?;
    let join = if youtube {
        "LEFT JOIN activity_youtube AS y ON y.id = a.id"
    } else {
        ""
    };
    let field = if youtube { "y.metadata" } else { "NULL" };
    let mut query = db.prepare(&format!(
        "SELECT a.id,a.start,a.end,a.app,a.title,a.domain,a.path,a.state,{field} FROM activity AS a {join}
         WHERE (?1 = '' OR instr(lower(a.app), lower(?1)) > 0 OR instr(lower(a.title), lower(?1)) > 0 OR instr(lower(a.domain), lower(?1)) > 0)
         ORDER BY a.start DESC,a.id DESC LIMIT ?2 OFFSET ?3"
    ))?;
    let mut values = query
        .query_map(params![search, page as i64 + 1, offset as i64], |value| {
            let metadata: Option<String> = value.get(8)?;
            let youtube = metadata
                .map(|text| serde_json::from_str(&text).map(std::sync::Arc::new))
                .transpose()
                .map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        8,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })?;
            Ok(Activity {
                id: value.get(0)?,
                start: value.get(1)?,
                end: value.get(2)?,
                app: value.get::<_, String>(3)?.into(),
                title: value.get::<_, String>(4)?.into(),
                domain: value.get::<_, String>(5)?.into(),
                path: value.get::<_, String>(6)?.into(),
                state: value.get::<_, String>(7)?.into(),
                youtube,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let next_offset = (values.len() > page).then_some(offset + page);
    values.truncate(page);
    Ok(Page {
        rows: values,
        next_offset,
    })
}

/// Run a schema or query batch in a private database independent of tracking.
pub const SQL_LIMIT: usize = 64 * 1024;
const SQL_ROWS: usize = 200;

#[derive(Serialize)]
pub struct SqlResult {
    pub statements: usize,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<serde_json::Value>>,
    pub truncated: bool,
}

pub fn workspace_sql(root: &Path, sql: &str) -> Result<SqlResult> {
    use rusqlite::{
        fallible_iterator::FallibleIterator,
        hooks::{AuthAction, AuthContext, Authorization},
        limits::Limit,
        types::ValueRef,
    };
    use std::time::{Duration, Instant};

    anyhow::ensure!(
        !sql.trim().is_empty() && sql.len() <= SQL_LIMIT,
        "Enter SQL up to 64 KiB"
    );
    std::fs::create_dir_all(root)?;
    let path = root.join("workspace.sqlite");
    match std::fs::symlink_metadata(&path) {
        Ok(entry) => anyhow::ensure!(
            entry.file_type().is_file(),
            "Choose a regular workspace file"
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let mut db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(2))?;
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 262_144)?;
    db.set_limit(Limit::SQLITE_LIMIT_COLUMN, 64)?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA max_page_count=32768;",
    )?;
    let transaction = db.transaction()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    transaction.progress_handler(2000, Some(move || Instant::now() >= deadline))?;
    transaction.authorizer(Some(|event: AuthContext<'_>| match event.action {
        AuthAction::Attach { .. }
        | AuthAction::Detach { .. }
        | AuthAction::Pragma { .. }
        | AuthAction::Transaction { .. }
        | AuthAction::Savepoint { .. }
        | AuthAction::CreateVtable { .. }
        | AuthAction::DropVtable { .. } => Authorization::Deny,
        AuthAction::Function { function_name }
            if ["load_extension", "readfile", "writefile"].contains(&function_name) =>
        {
            Authorization::Deny
        }
        _ => Authorization::Allow,
    }))?;
    let result = (|| -> Result<SqlResult> {
        let mut batch = rusqlite::Batch::new(&transaction, sql);
        let mut result = SqlResult {
            statements: 0,
            columns: vec![],
            rows: vec![],
            truncated: false,
        };
        while let Some(mut statement) = batch.next()? {
            result.statements += 1;
            let columns: Vec<_> = statement
                .column_names()
                .iter()
                .map(|name| name.to_string())
                .collect();
            if columns.is_empty() {
                statement.execute([])?;
                continue;
            }
            let read_only = statement.readonly();
            let mut query = statement.query([])?;
            let mut values = Vec::new();
            let mut count = 0;
            while let Some(row) = query.next()? {
                count += 1;
                if count > SQL_ROWS {
                    if read_only {
                        break;
                    }
                    continue;
                }
                let mut cells = Vec::with_capacity(columns.len());
                for i in 0..columns.len() {
                    cells.push(match row.get_ref(i)? {
                        ValueRef::Null => serde_json::Value::Null,
                        ValueRef::Integer(n) => n.into(),
                        ValueRef::Real(n) => serde_json::json!(n),
                        ValueRef::Text(data) => {
                            let text = String::from_utf8_lossy(data);
                            let mut chars = text.chars();
                            let mut value: String = chars.by_ref().take(512).collect();
                            if chars.next().is_some() {
                                value.push('…');
                            }
                            value.into()
                        }
                        ValueRef::Blob(data) => format!("[{} bytes]", data.len()).into(),
                    });
                }
                values.push(cells);
            }
            result.columns = columns;
            result.rows = values;
            result.truncated = count > SQL_ROWS;
        }
        anyhow::ensure!(result.statements > 0, "Enter a SQL statement");
        Ok(result)
    })();
    transaction.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?;
    transaction.progress_handler(0, None::<fn() -> bool>)?;
    let result = result?;
    transaction.commit()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_schema_is_isolated_and_failed_batches_roll_back() -> Result<()> {
        let root = std::env::temp_dir().join(format!("daymark-sql-test-{}", uuid::Uuid::new_v4()));
        let result = workspace_sql(
            &root,
            "CREATE TABLE notes (id INTEGER PRIMARY KEY, note TEXT);
            INSERT INTO notes (note) VALUES ('fictional'); SELECT note FROM notes;",
        )?;
        assert_eq!(result.statements, 3);
        assert_eq!(result.rows, vec![vec![serde_json::json!("fictional")]]);
        assert!(
            workspace_sql(
                &root,
                "INSERT INTO notes (note) VALUES ('rollback'); SELECT * FROM missing;"
            )
            .is_err()
        );
        assert!(workspace_sql(&root, "ATTACH DATABASE ':memory:' AS outside;").is_err());
        assert!(workspace_sql(&root, "PRAGMA trusted_schema=ON;").is_err());
        assert!(workspace_sql(&root, "VACUUM INTO 'another.sqlite';").is_err());
        assert_eq!(
            workspace_sql(&root, "SELECT count(*) FROM notes;")?.rows,
            vec![vec![serde_json::json!(1)]]
        );
        assert!(!root.join("data").exists());
        Ok(())
    }

    #[test]
    fn paginates_original_records_and_accepts_legacy_tables() -> Result<()> {
        let root = std::env::temp_dir().join(format!("daymark-data-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("data"))?;
        let path = root.join("data/2026-11.sqlite");
        let db = Connection::open(&path)?;
        db.execute_batch(
            "CREATE TABLE activity(id TEXT PRIMARY KEY,start INTEGER NOT NULL,
            end INTEGER NOT NULL,app TEXT NOT NULL,title TEXT NOT NULL,domain TEXT NOT NULL,
            path TEXT NOT NULL,state TEXT NOT NULL);
            INSERT INTO activity VALUES('x',1000,2000,'vlc','Fictional movie','','','active');
            INSERT INTO activity VALUES('y',2000,3000,'brave','Example','','','active');",
        )?;
        drop(db);
        assert_eq!(months(&root)?, ["2026-11"]);
        assert_eq!(schema(&root, "2026-11")?.len(), 1);
        let page = rows(&root, "2026-11", "", 0, 1)?;
        assert_eq!(page.rows[0].app.as_ref(), "brave");
        assert_eq!(page.next_offset, Some(1));
        let page = rows(&root, "2026-11", "", 1, 1)?;
        assert_eq!(page.rows[0].app.as_ref(), "vlc");
        assert_eq!(page.next_offset, None);
        assert_eq!(rows(&root, "2026-11", "FICTIONAL", 0, 100)?.rows.len(), 1);
        assert!(
            rows(&root, "2026-11", "' OR 1=1 --", 0, 100)?
                .rows
                .is_empty()
        );
        assert!(rows(&root, "../2026-11", "", 0, 100).is_err());
        assert!(
            connection(&root, "2026-11")?
                .execute("DELETE FROM activity", [])
                .is_err()
        );
        Ok(())
    }
}
