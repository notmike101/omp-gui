use super::*;

const MAX_FILE: u64 = 16 * 1024 * 1024;
const MAX_PAGE: usize = 512 * 1024;
static READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Page {
    limit: usize,
    cursor: Option<String>,
}

pub(super) async fn page(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(input): Json<Page>,
) -> Result<Json<Value>> {
    if !(1..=128).contains(&input.limit)
        || input
            .cursor
            .as_ref()
            .is_some_and(|cursor| cursor.len() > 100)
    {
        return Err(ApiError::bad(
            "Use a saved-history cursor and a limit between 1 and 128",
        ));
    }
    let (source, root, original_registration) = {
        let host = app.lock()?;
        if host.stopping || host.live.contains_key(&id) {
            return Err(ApiError::conflict(
                "Use the attached OMP transcript while its engine is open",
            ));
        }
        terminals::require_unbound(&app, &id)?;
        let session = store::session(&host.db, &id)?;
        let source = session
            .omp_file
            .ok_or_else(|| ApiError::conflict("This session has no saved OMP history"))?;
        (
            source,
            workspace::Root {
                id: session.root_id,
                path: session.cwd.into(),
                environment: session.environment,
            },
            !matches!(
                session.execution_block.as_deref(),
                Some("root_removed" | "root_relocated")
            ),
        )
    };
    let permit = READS.try_acquire().map_err(|_| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "Saved history reads are busy. Try again shortly.".into(),
        )
    })?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let file = workspace::canonical(&history_location(&source, &root.environment)?)?;
        let parent = file
            .parent()
            .ok_or_else(|| ApiError::bad("Invalid saved OMP history path"))?;
        if file.extension().and_then(|extension| extension.to_str()) != Some("jsonl") {
            return Err(ApiError::bad("Choose an OMP session history file"));
        }
        let mut reader = workspace::open_checked(parent, &file)?;
        let before = reader.metadata()?;
        if before.len() > MAX_FILE {
            return Err(ApiError::conflict(
                "Saved history exceeds the 16 MiB read limit",
            ));
        }
        let mut bytes = Vec::new();
        (&mut reader).take(MAX_FILE + 1).read_to_end(&mut bytes)?;
        let after = reader.metadata()?;
        if bytes.len() as u64 != before.len()
            || before.len() != after.len()
            || before.modified().ok() != after.modified().ok()
        {
            return Err(history_changed());
        }
        let header = history::read_header_from(bytes.as_slice())?;
        let root_matches = (!original_registration && FsPath::new(&header.cwd) == root.path)
            || history::same_root(&header, &root)?;
        if !root_matches {
            return Err(ApiError::bad(
                "The OMP session belongs to a different working directory",
            ));
        }
        saved_page(&bytes, input).map(Json)
    })
    .await
    .map_err(|_| ApiError::internal("Saved history reader stopped"))?
}

fn history_changed() -> ApiError {
    ApiError::conflict("Saved history changed. Load the transcript again from the first page.")
}

fn saved_page(bytes: &[u8], input: Page) -> Result<Value> {
    let fingerprint = format!("saved-{:x}", Sha256::digest(bytes));
    let offset = if let Some(cursor) = input.cursor {
        let (revision, offset) = cursor
            .split_once(':')
            .ok_or_else(|| ApiError::bad("Invalid saved-history cursor"))?;
        if revision != fingerprint {
            return Err(history_changed());
        }
        offset
            .parse::<usize>()
            .map_err(|_| ApiError::bad("Invalid saved-history cursor"))?
    } else {
        0
    };
    let messages = saved_branch(bytes)?;
    if offset > messages.len() {
        return Err(ApiError::bad("Invalid saved-history cursor"));
    }
    let mut page = Vec::new();
    let mut size = 0;
    for message in messages.iter().skip(offset).take(input.limit) {
        let length = serde_json::to_vec(message)
            .map_err(|_| ApiError::bad("Invalid saved OMP message"))?
            .len();
        if size + length > MAX_PAGE {
            if page.is_empty() {
                return Err(ApiError::conflict(
                    "A saved message exceeds the 512 KiB read limit. Open or export this history with OMP.",
                ));
            }
            break;
        }
        page.push(message);
        size += length;
    }
    let next = offset + page.len();
    let cursor = (next < messages.len()).then(|| format!("{fingerprint}:{next}"));
    Ok(json!({"source":"saved","messages":page,"totalMessages":messages.len(),"nextCursor":cursor}))
}

fn saved_branch(bytes: &[u8]) -> Result<Vec<Value>> {
    let invalid = || ApiError::bad("Invalid OMP saved history");
    let mut lines = bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.iter().all(u8::is_ascii_whitespace));
    let mut next_entry = || -> Result<Value> {
        serde_json::from_slice(lines.next().ok_or_else(invalid)?).map_err(|_| invalid())
    };
    let mut header = next_entry()?;
    if header["type"] == "title" {
        header = next_entry()?;
    }
    if header["type"] != "session" || header["version"] != 3 {
        return Err(ApiError::conflict(
            "Saved transcript viewing supports OMP session format v3. Open or export this history with OMP.",
        ));
    }
    let mut entries = HashMap::new();
    let mut leaf = None;
    let mut self_selected = None;
    for line in lines {
        let entry: Value = serde_json::from_slice(line).map_err(|_| invalid())?;
        let id = entry["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(invalid)?
            .to_owned();
        // OMP's resolveSessionLeafId uses the explicit active leaf on off-branch entries.
        leaf = match entry.get("activeLeafId") {
            None => Some(id.clone()),
            Some(Value::Null) => None,
            Some(value) => Some(value.as_str().ok_or_else(invalid)?.to_owned()),
        };
        if leaf.as_deref() == Some(id.as_str()) {
            self_selected = leaf.clone();
        }
        if entries.insert(id, entry).is_some() {
            return Err(invalid());
        }
    }
    if leaf.as_ref().is_some_and(|id| !entries.contains_key(id)) {
        leaf = self_selected;
    }
    let mut messages = Vec::new();
    while let Some(id) = leaf {
        // Removing each visited entry detects parent cycles without a second traversal index.
        let mut entry = entries.remove(&id).ok_or_else(invalid)?;
        if entry["type"] == "reset_boundary" {
            break;
        }
        leaf = match &entry["parentId"] {
            Value::Null => None,
            value => Some(value.as_str().ok_or_else(invalid)?.to_owned()),
        };
        match entry["type"].as_str() {
            Some("message") if entry["message"]["role"] == "fileMention" => {
                let files: Vec<_> = entry["message"]["files"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|file| {
                        Some(json!({"path":file["path"].as_str()?, "skippedReason":file["skippedReason"].as_str()}))
                    })
                    .collect();
                messages.push(json!({"role":"fileMention","files":files}));
            }
            Some("message")
                if matches!(
                    entry["message"]["role"].as_str(),
                    Some("user" | "assistant" | "toolResult" | "developer")
                ) =>
            {
                let message = &mut entry["message"];
                messages.push(json!({"role":message["role"].take(),"content":display_content(message["content"].take()),
                    "toolName":message["toolName"].take(),"isError":message["isError"].take()}));
            }
            Some("custom_message") if entry["display"] == true => {
                messages.push(
                    json!({"role":"custom", "content":display_content(entry["content"].take())}),
                );
            }
            Some("compaction" | "branch_summary") => {
                let label = if entry["type"] == "compaction" {
                    "Compaction summary"
                } else {
                    "Branch summary"
                };
                messages.push(json!({"role":label,"content":entry["summary"].take()}));
            }
            _ => {}
        }
    }
    messages.reverse();
    Ok(messages)
}

fn display_content(value: Value) -> Value {
    let blocks = match value {
        Value::String(_) => return value,
        Value::Array(blocks) => blocks,
        _ => return Value::Null,
    };
    Value::Array(blocks.into_iter().filter_map(|mut block| match block["type"].as_str() {
        Some("text") => Some(json!({"type":"text","text":block["text"].take()})),
        Some("toolCall") => Some(json!({"type":"toolCall","name":block["name"].take(),"arguments":block["arguments"].take()})),
        Some("image") => Some(json!({"type":"image","mimeType":block["mimeType"].take()})),
        _ => None,
    }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BRANCH: &[u8] = br#"{"type":"session","version":3,"id":"fixture","cwd":"D:/fixture"}
{"type":"message","id":"root","parentId":null,"message":{"role":"user","content":"starters"}}
{"type":"message","id":"old","parentId":"root","message":{"role":"assistant","content":"abandoned"}}
{"type":"message","id":"chosen","parentId":"root","message":{"role":"assistant","content":[{"type":"text","text":"selected"},{"type":"image","mimeType":"image/png","data":"private-fixture-image"}]}}
{"type":"model_usage","id":"late","parentId":"old","activeLeafId":"chosen"}
"#;

    #[test]
    fn saved_pages_follow_the_active_branch_and_pin_the_file_revision() {
        let first = saved_page(
            BRANCH,
            Page {
                limit: 1,
                cursor: None,
            },
        )
        .unwrap();
        assert_eq!(first["totalMessages"], 2);
        assert_eq!(first["messages"][0]["content"], "starters");
        let request = || Page {
            limit: 1,
            cursor: first["nextCursor"].as_str().map(str::to_owned),
        };
        let second = saved_page(BRANCH, request()).unwrap();
        assert_eq!(second["messages"][0]["content"][0]["text"], "selected");
        assert!(second["messages"][0]["content"][1]["data"].is_null());
        assert!(second["nextCursor"].is_null());
        let updated = [BRANCH, b"\n"].concat();
        assert_eq!(
            saved_page(&updated, request()).unwrap_err().0,
            StatusCode::CONFLICT
        );
    }

    #[test]
    fn a_reset_boundary_keeps_only_messages_after_it() {
        let cleared = [
            BRANCH,
            br#"{"type":"reset_boundary","id":"reset","parentId":"chosen"}
{"type":"message","id":"next","parentId":"reset","message":{"role":"user","content":"After clear"}}
"#,
        ]
        .concat();
        let messages = saved_branch(&cleared).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["content"], "After clear");
    }

    #[test]
    fn a_replayed_clear_has_no_active_branch() {
        let cleared = [
            BRANCH,
            br#"{"type":"model_usage","id":"clear","parentId":"chosen","activeLeafId":null}"#,
        ]
        .concat();
        assert!(saved_branch(&cleared).unwrap().is_empty());
    }
}
