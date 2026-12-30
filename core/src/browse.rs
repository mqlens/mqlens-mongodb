//! Listing what a database holds.

use serde::Serialize;

#[derive(Serialize, Clone)]
pub struct CollectionInfo {
    pub name: String,
    // "collection" | "view" | "timeseries" — lets the UI separate views/buckets/system.
    #[serde(rename = "type")]
    pub collection_type: String,
}

/// The type of a collection the server would not describe.
///
/// Deliberately not "collection". Callers decide things from this field, and
/// the two are not the same claim: one says "this is an ordinary collection",
/// the other says "this server did not say". A copy reads it to refuse rather
/// than materialize what might be a view; the sidebar reads it as nothing in
/// particular and draws the generic icon, which is exactly right (#327 review).
pub const UNKNOWN_COLLECTION_TYPE: &str = "unknown";

/// The collections of a database, without their types if that is all the server
/// will say.
pub async fn list_collections(database: &mongodb::Database) -> Result<Vec<CollectionInfo>, String> {
    match full_collection_specs(database).await {
        Ok(collections) => Ok(collections),
        // Not every MongoDB-compatible service answers `listCollections` with
        // everything the driver's `CollectionSpecification` insists on. It
        // requires `type`, `options` and `info` — and `info.readOnly` as a bare
        // `bool`, with no default anywhere — while Azure Cosmos DB replies with
        // little more than the name. One missing field fails the whole listing,
        // so the tree came up empty while the database's own popover, which
        // asks `dbStats` instead, cheerfully reported the right count (#327).
        //
        // Names alone go out as `nameOnly: true`, which such a service can
        // satisfy, and the driver then reads back only the name. Collections
        // without their type are worth far more than no collections: everything
        // shows as a plain collection, so a view is mislabelled rather than
        // missing.
        Err(spec_error) => {
            let names = database.list_collection_names().await.map_err(|names_error| {
                // Both failures, because the first one is the interesting one:
                // it says what the server would not give, and the second only
                // confirms the fallback did not help either.
                format!("Failed to list collections: {spec_error}; names only: {names_error}")
            })?;
            Ok(names
                .into_iter()
                .map(|name| CollectionInfo {
                    name,
                    collection_type: UNKNOWN_COLLECTION_TYPE.to_string(),
                })
                .collect())
        }
    }
}

/// Every collection with its type, as `listCollections` reports it.
///
/// Preferred because the type is what lets the UI separate Collections from
/// Views and time-series; see the fallback above for when a server cannot
/// answer in that much detail.
async fn full_collection_specs(
    database: &mongodb::Database,
) -> Result<Vec<CollectionInfo>, String> {
    let mut cursor = database
        .list_collections()
        .await
        .map_err(|e| format!("Failed to list collections: {}", e))?;

    let mut collections = Vec::new();
    use futures::stream::StreamExt;
    while let Some(result) = cursor.next().await {
        let spec = result.map_err(|e| format!("Collection read error: {}", e))?;
        let collection_type = match spec.collection_type {
            mongodb::results::CollectionType::View => "view",
            mongodb::results::CollectionType::Timeseries => "timeseries",
            _ => "collection",
        };
        collections.push(CollectionInfo {
            name: spec.name,
            collection_type: collection_type.to_string(),
        });
    }

    Ok(collections)
}
