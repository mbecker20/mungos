use anyhow::Context;
use mongodb::{
  bson::{doc, Document},
  error::ErrorKind,
  Database,
};

use crate::update::Update;

pub struct BulkUpdate {
  pub query: Document,
  pub update: Document,
}

impl BulkUpdate {
  pub fn new(query: Document, update: Document) -> BulkUpdate {
    BulkUpdate { query, update }
  }

  pub fn new_from_update(query: Document, update: Update) -> BulkUpdate {
    BulkUpdate {
      query,
      update: update.into(),
    }
  }
}

pub async fn bulk_update(
  db: &Database,
  collection_name: &str,
  updates: &[BulkUpdate],
  upsert: bool,
) -> Result<Document, mongodb::error::Error> {
  let updates: Vec<_> = updates
    .iter()
    .map(|update| {
      doc! {
        "q": &update.query,
        "u": &update.update,
        "upsert": upsert
      }
    })
    .collect();
  let command = doc! {
    "update": collection_name,
    "updates": updates
  };
  db.run_command(command).await
}

/// Like [bulk_update], but splits the updates in halves for as long as
/// they are too big for one command. The results of the halves are
/// under `res1` and `res2`, which can be split again themselves.
///
/// If a half fails, the other one is still sent.
pub async fn bulk_update_retry_too_big(
  db: &Database,
  collection_name: &str,
  updates: &[BulkUpdate],
  upsert: bool,
) -> anyhow::Result<Document> {
  let error = match bulk_update(db, collection_name, updates, upsert).await {
    Ok(res) => return Ok(res),
    Err(e) => e,
  };
  if updates.len() < 2 || !is_too_big(&error) {
    return Err(error).context("failed to bulk update");
  }
  let (u1, u2) = updates.split_at(updates.len() / 2);
  // One after the other, to not hold many big commands in memory.
  let res1 = Box::pin(bulk_update_retry_too_big(db, collection_name, u1, upsert)).await;
  let res2 = Box::pin(bulk_update_retry_too_big(db, collection_name, u2, upsert)).await;
  Ok(doc! { "res1": res1?, "res2": res2? })
}

fn is_too_big(error: &mongodb::error::Error) -> bool {
  match &*error.kind {
    // Over the 16 MB of a command, refused by the server.
    // code 10_334 has code_name "BSONObjectTooLarge"
    ErrorKind::Command(e) => e.code == 10_334,
    // Over the 48 MB of a message, refused by the driver, which has no
    // error of its own for it.
    ErrorKind::InvalidArgument { .. } => true,
    _ => false,
  }
}
