use super::*;

// ============================================================================
// Driver thread
// ============================================================================

/// The operation performed by a driver thread.
///
/// Every reply is normalised to a [`Bson`] so that a single channel type
/// covers all operations.
pub(super) enum Action {
    InsertOne {
        doc: Document,
    },
    InsertMany {
        docs: Vec<Document>,
    },
    Find {
        filter: Document,
        sort: Option<Document>,
        projection: Option<Document>,
        limit: Option<u64>,
        skip: Option<u64>,
    },
    FindOne {
        filter: Document,
    },
    UpdateOne {
        filter: Document,
        update: Document,
    },
    UpdateMany {
        filter: Document,
        update: Document,
    },
    DeleteOne {
        filter: Document,
    },
    DeleteMany {
        filter: Document,
    },
    Count {
        filter: Document,
    },
    Distinct {
        field: String,
    },
    Aggregate {
        pipeline: Vec<Document>,
    },
    CreateIndex {
        keys: Document,
        unique: bool,
    },
    ListIndexes,
    Drop,
    Ping,
    Shutdown,
}

/// A command dispatched to a driver thread.
pub(super) struct Cmd {
    pub(super) db: String,
    pub(super) coll: String,
    pub(super) action: Action,
    pub(super) reply: Option<Sender<Result<Bson, String>>>,
}

/// Handle to one driver thread (owns its own tokio runtime + Mongo client).
pub(super) struct Driver {
    pub(super) tx: Sender<Cmd>,
    pub(super) join: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Driver {
    pub(super) fn spawn(uri: &str) -> Result<Self, String> {
        let (tx, rx) = channel::<Cmd>();
        let uri = uri.to_string();
        let join = std::thread::Builder::new()
            .name("orbita-mongo".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        eprintln!("ob:mongo: driver runtime failed: {e}");
                        return;
                    }
                };
                rt.block_on(driver_loop(uri, rx));
            })
            .map_err(|e| format!("ob:mongo: spawn driver thread: {e}"))?;
        Ok(Self {
            tx,
            join: Mutex::new(Some(join)),
        })
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd {
            db: String::new(),
            coll: String::new(),
            action: Action::Shutdown,
            reply: None,
        });
        if let Some(h) = self.join.lock().unwrap().take() {
            let _ = h.join();
        }
    }
}

pub(super) async fn driver_loop(uri: String, rx: Receiver<Cmd>) {
    let client = match mongodb::Client::with_uri_str(&uri).await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ob:mongo: connect failed: {e}");
            return;
        }
    };

    while let Ok(cmd) = rx.recv() {
        if matches!(cmd.action, Action::Shutdown) {
            break;
        }
        let db = &client.database(&cmd.db);
        let coll = db.collection::<Document>(&cmd.coll);
        let Some(reply) = cmd.reply else { continue };

        let result: Result<Bson, String> = match cmd.action {
            Action::InsertOne { doc } => coll
                .insert_one(doc)
                .await
                .map(|res| {
                    let mut out = Document::new();
                    out.insert("_id", res.inserted_id);
                    Bson::Document(out)
                })
                .map_err(|e| e.to_string()),
            Action::InsertMany { docs } => coll
                .insert_many(docs)
                .await
                .map(|res| {
                    let mut ids: Vec<Bson> = res.inserted_ids.into_values().collect();
                    ids.sort_by_key(|b| match b {
                        Bson::Int32(i) => *i as i64,
                        Bson::Int64(i) => *i,
                        _ => 0,
                    });
                    Bson::Array(ids)
                })
                .map_err(|e| e.to_string()),
            Action::Find {
                filter,
                sort,
                projection,
                limit,
                skip,
            } => {
                let mut action = coll.find(filter);
                if let Some(s) = sort {
                    action = action.sort(s);
                }
                if let Some(p) = projection {
                    action = action.projection(p);
                }
                if let Some(sk) = skip {
                    action = action.skip(sk);
                }
                if let Some(l) = limit {
                    if l == 0 {
                        let _ = reply.send(Ok(Bson::Array(Vec::new())));
                        continue;
                    }
                    action = action.limit(l as i64);
                }
                match action.await {
                    Ok(cursor) => drain(cursor)
                        .await
                        .map(|docs| Bson::Array(docs.into_iter().map(Bson::Document).collect()))
                        .map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                }
            }
            Action::FindOne { filter } => coll
                .find_one(filter)
                .await
                .map(|opt| match opt {
                    Some(d) => Bson::Document(d),
                    None => Bson::Null,
                })
                .map_err(|e| e.to_string()),
            Action::UpdateOne { filter, update } => coll
                .update_one(filter, update)
                .await
                .map(|res| Bson::Int64(res.modified_count as i64))
                .map_err(|e| e.to_string()),
            Action::UpdateMany { filter, update } => coll
                .update_many(filter, update)
                .await
                .map(|res| Bson::Int64(res.modified_count as i64))
                .map_err(|e| e.to_string()),
            Action::DeleteOne { filter } => coll
                .delete_one(filter)
                .await
                .map(|res| Bson::Int64(res.deleted_count as i64))
                .map_err(|e| e.to_string()),
            Action::DeleteMany { filter } => coll
                .delete_many(filter)
                .await
                .map(|res| Bson::Int64(res.deleted_count as i64))
                .map_err(|e| e.to_string()),
            Action::Count { filter } => coll
                .count_documents(filter)
                .await
                .map(|n| Bson::Int64(n as i64))
                .map_err(|e| e.to_string()),
            Action::Distinct { field } => coll
                .distinct(field, Document::new())
                .await
                .map(Bson::Array)
                .map_err(|e| e.to_string()),
            Action::Aggregate { pipeline } => match coll.aggregate(pipeline).await {
                Ok(cursor) => drain(cursor)
                    .await
                    .map(|docs| Bson::Array(docs.into_iter().map(Bson::Document).collect()))
                    .map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            },
            Action::CreateIndex { keys, unique } => {
                let model = mongodb::IndexModel::builder()
                    .keys(keys)
                    .options(
                        mongodb::options::IndexOptions::builder()
                            .unique(unique)
                            .build(),
                    )
                    .build();
                coll.create_index(model)
                    .await
                    .map(|res| Bson::String(res.index_name))
                    .map_err(|e| e.to_string())
            }
            Action::ListIndexes => match coll.list_indexes().await {
                Ok(mut cursor) => {
                    let mut out = Vec::new();
                    while cursor.advance().await.is_ok_and(|ok| ok) {
                        if let Ok(idx) = cursor.deserialize_current() {
                            let mut d = Document::new();
                            d.insert(
                                "name",
                                idx.options
                                    .as_ref()
                                    .and_then(|o| o.name.clone())
                                    .unwrap_or_default(),
                            );
                            d.insert("key", idx.keys.clone());
                            d.insert(
                                "unique",
                                idx.options.as_ref().and_then(|o| o.unique).unwrap_or(false),
                            );
                            out.push(Bson::Document(d));
                        }
                    }
                    Ok(Bson::Array(out))
                }
                Err(e) => Err(e.to_string()),
            },
            Action::Drop => coll
                .drop()
                .await
                .map(|_| Bson::Boolean(true))
                .map_err(|e| e.to_string()),
            Action::Ping => db
                .run_command(mongodb::bson::doc! { "ping": 1 })
                .await
                .map(|_| Bson::Boolean(true))
                .map_err(|e| e.to_string()),
            Action::Shutdown => Ok(Bson::Null),
        };

        let _ = reply.send(result);
    }
}

pub(super) async fn drain(
    mut cursor: mongodb::Cursor<Document>,
) -> Result<Vec<Document>, mongodb::error::Error> {
    let mut out = Vec::new();
    while cursor.advance().await? {
        out.push(cursor.deserialize_current()?);
    }
    Ok(out)
}

/// Extracts the database name from a Mongo URI (`mongodb://host/db`).
pub(super) fn database_name_from_uri(uri: &str) -> String {
    let rest = uri
        .strip_prefix("mongodb+srv://")
        .or_else(|| uri.strip_prefix("mongodb://"))
        .unwrap_or(uri);
    let rest = match rest.rfind('@') {
        Some(i) => &rest[i + 1..],
        None => rest,
    };
    let path = rest.split('/').nth(1).unwrap_or("");
    let db = path.split('?').next().unwrap_or("");
    if db.is_empty() {
        "orbita".to_string()
    } else {
        db.to_string()
    }
}
