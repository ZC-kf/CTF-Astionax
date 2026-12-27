use super::*;
use rusqlite::{Connection, params};

pub fn build(root: &Path, items: &[Bundle]) -> Result<()> {
    fs::create_dir_all(root.join("database"))?;
    let file = root
        .join("database")
        .join(format!("new-{}-{}.partial", std::process::id(), now()));
    let mut c = Connection::open(&file)?;
    c.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL;
        PRAGMA foreign_keys=ON;
        CREATE TABLE tasks(contest TEXT NOT NULL, id TEXT NOT NULL, title TEXT NOT NULL,
            category TEXT NOT NULL, rel_path TEXT NOT NULL, revision INTEGER NOT NULL, head TEXT NOT NULL,
            PRIMARY KEY(contest,id));
        CREATE TABLE materials(contest TEXT NOT NULL, task TEXT NOT NULL, revision INTEGER NOT NULL, op_key TEXT NOT NULL,
            source TEXT NOT NULL, name TEXT NOT NULL, size INTEGER NOT NULL, digest TEXT NOT NULL, saved_ms INTEGER NOT NULL,
            PRIMARY KEY(contest,task,revision), UNIQUE(contest,task,op_key),
            FOREIGN KEY(contest,task) REFERENCES tasks(contest,id));
        PRAGMA user_version=1;")?;
    let tx = c.transaction()?;
    for item in items {
        let t = &item.task;
        tx.execute(
            "INSERT INTO tasks VALUES (?,?,?,?,?,?,?)",
            params![
                t.contest,
                t.id,
                t.title,
                t.category,
                t.rel(),
                item.records.len() as u64,
                item.head
            ],
        )?;
        for r in &item.records {
            insert_material(&tx, r)?;
        }
    }
    tx.commit()?;
    let state: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    require(state == "ok", "SQLite 完整性校验失败")?;
    c.close().map_err(|(_, e)| e)?;
    fs::rename(file, root.join("database/index.sqlite"))?;
    Ok(())
}

pub fn list(root: &Path) -> Result<serde_json::Value> {
    let c = Connection::open_with_flags(
        root.join("database/index.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let mut stmt = c.prepare(
        "SELECT contest,id,title,category,rel_path,revision,head FROM tasks ORDER BY contest,id",
    )?;
    let rows=stmt.query_map([],|r| Ok(serde_json::json!({
        "contest":r.get::<_,String>(0)?,"id":r.get::<_,String>(1)?,"title":r.get::<_,String>(2)?,"category":r.get::<_,String>(3)?,
        "path":format!("contests/c-{}/{}",r.get::<_,String>(0)?,r.get::<_,String>(4)?),"revision":r.get::<_,u64>(5)?,"head":r.get::<_,String>(6)?
    })))?.collect::<std::result::Result<Vec<_>,_>>()?;
    Ok(serde_json::Value::Array(rows))
}

fn insert_material(tx: &rusqlite::Transaction<'_>, r: &Record) -> Result<()> {
    tx.execute(
        "INSERT INTO materials VALUES (?,?,?,?,?,?,?,?,?)",
        params![
            r.contest,
            r.task,
            r.revision,
            r.key,
            serde_json::to_value(r.source)?.as_str(),
            r.filename,
            r.size,
            r.sha256,
            r.saved_ms
        ],
    )?;
    Ok(())
}

// One sealed revision per transaction. A stale projection must be rebuilt, never advanced blindly.
pub(super) fn append(root: &Path, item: &Bundle) -> Result<()> {
    let mut conn = Connection::open_with_flags(
        root.join("database/index.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    conn.execute_batch("PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;")?;
    let tx = conn.transaction()?;
    let r = item.records.last().ok_or("空修订")?;
    let changed=tx.execute("UPDATE tasks SET revision=?1, head=?2 WHERE contest=?3 AND id=?4 AND revision=?5 AND head=?6 AND rel_path=?7",
        params![r.revision,item.head,r.contest,r.task,r.revision-1,r.previous,item.task.rel()])?;
    require(changed == 1, "索引版本不匹配，需要 rebuild")?;
    insert_material(&tx, r)?;
    tx.commit()?;
    Ok(())
}
