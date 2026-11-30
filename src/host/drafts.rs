use super::*;

#[derive(Default, Serialize)]
pub(super) struct Draft {
    text: String,
    revision: i64,
}

#[derive(Deserialize)]
pub(super) struct Edit {
    text: String,
    expected: i64,
}

fn read(db: &Connection, id: &str) -> Result<Draft> {
    store::session(db, id)?;
    Ok(db
        .query_row(
            "SELECT text,revision FROM draft WHERE session_id=?1",
            [id],
            |row| {
                Ok(Draft {
                    text: row.get(0)?,
                    revision: row.get(1)?,
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}

pub(super) async fn get(State(app): State<App>, Path(id): Path<String>) -> Result<Json<Draft>> {
    Ok(Json(read(&app.lock()?.db, &id)?))
}

pub(super) async fn edit(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(input): Json<Edit>,
) -> Result<Json<Draft>> {
    if input.text.len() > 128 * 1024 {
        return Err(ApiError::bad("A draft can contain up to 128 KiB"));
    }
    let mut host = app.lock()?;
    let tx = host.db.transaction()?;
    let previous = read(&tx, &id)?;
    if previous.text == input.text {
        return Ok(Json(previous));
    }
    if previous.revision != input.expected {
        return Err(ApiError::conflict(
            "This draft was edited on another client",
        ));
    }
    let revision = previous
        .revision
        .checked_add(1)
        .ok_or_else(|| ApiError::conflict("Draft revision limit exceeded"))?;
    tx.execute("INSERT INTO draft VALUES (?1,?2,?3) ON CONFLICT(session_id) DO UPDATE SET text=excluded.text,revision=excluded.revision",
        params![id,input.text,revision])?;
    tx.commit()?;
    Ok(Json(Draft {
        text: input.text,
        revision,
    }))
}
