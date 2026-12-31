//! The files that a database keeps in GridFS.

use crate::connect::{first_of, refusal_of, Connection, READ_TIMEOUT};
use crate::edit::WRITE;
use crate::query_text::{parse, to_text};
use futures::{stream::BoxStream, AsyncReadExt, AsyncWriteExt, StreamExt as _, TryStreamExt as _};
use mongodb::bson::{doc, Bson, Document, RawDocumentBuf};
use mongodb::gridfs::GridFsBucket;
use mongodb::options::GridFsBucketOptions;
use std::path::Path;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// How many files are listed at once.
const MOST: usize = 500;
/// How much of a file is held at once.
pub(crate) const PART: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct StoredFile {
    pub id: Bson,
    pub name: String,
    pub size: u64,
    /// Nothing if it is not known.
    pub uploaded: String,
    /// What kind of file it is said to be.
    pub kind: String,
    /// All that is stored about it.
    pub text: String,
}

impl StoredFile {
    fn read(file: &Document) -> Self {
        let size = match file.get("length") {
            Some(Bson::Int64(size)) => u64::try_from(*size).unwrap_or(0),
            Some(Bson::Int32(size)) => u64::try_from(*size).unwrap_or(0),
            Some(Bson::Double(size)) => *size as u64,
            _ => 0,
        };
        let uploaded = file.get_datetime("uploadDate").ok().and_then(|date| date.try_to_rfc3339_string().ok());
        // To the minute.
        let uploaded = uploaded.as_ref().and_then(|date| date.get(..16));
        let kind = file.get_str("contentType").or_else(|_| {
            let metadata = file.get_document("metadata");
            metadata.map_or(Ok(""), |metadata| metadata.get_str("contentType"))
        });
        Self {
            id: file.get("_id").cloned().unwrap_or(Bson::Null),
            name: file.get_str("filename").unwrap_or_default().into(),
            size,
            uploaded: uploaded.map(|date| format!("{} UTC", date.replace('T', " "))).unwrap_or_default(),
            kind: kind.unwrap_or_default().into(),
            text: to_text(file),
        }
    }
}

/// The bytes of a file, one part after another.
pub(crate) type Parts = BoxStream<'static, Result<Vec<u8>, String>>;

/// Is told how many bytes have gone over so far.
pub type Progress<'a> = &'a (dyn Fn(u64) + Send + Sync);

/// The buckets among the collections of a database.
pub fn buckets<'a>(names: impl Iterator<Item = &'a str> + Clone) -> Vec<&'a str> {
    let has_chunks = |bucket: &&str| names.clone().any(|name| name.strip_suffix(".chunks") == Some(bucket));
    let buckets = names.clone().filter_map(|name| name.strip_suffix(".files"));
    buckets.filter(|bucket| !bucket.is_empty()).filter(has_chunks).collect()
}

pub fn guess_content_type(filename: &str) -> Option<&'static str> {
    let ext = Path::new(filename).extension().and_then(|e| e.to_str()).map(|s| s.to_lowercase())?;
    match ext.as_str() {
        "pdf" => Some("application/pdf"),
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "svg" => Some("image/svg+xml"),
        "json" => Some("application/json"),
        "txt" => Some("text/plain"),
        "html" | "htm" => Some("text/html"),
        "css" => Some("text/css"),
        "js" => Some("text/javascript"),
        "csv" => Some("text/csv"),
        "xml" => Some("application/xml"),
        "zip" => Some("application/zip"),
        "gz" => Some("application/gzip"),
        "mp4" => Some("video/mp4"),
        "webm" => Some("video/webm"),
        "mp3" => Some("audio/mpeg"),
        "wav" => Some("audio/wav"),
        "wasm" => Some("application/wasm"),
        _ => None,
    }
}

fn named(name: &str) -> Result<&str, String> {
    if name.trim().is_empty() {
        return Err("Type a name.".into());
    }
    Ok(name)
}

pub(crate) fn on_disk(path: &Path, error: std::io::Error) -> String {
    format!("Failed at {}: {error}", path.display())
}

/// A new file beside `path`, to take its place once it is written.
pub(crate) fn replacing(path: &Path) -> Result<(tokio::fs::File, tempfile::TempPath), String> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut temporary = tempfile::Builder::new();
    #[cfg(unix)]
    temporary.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    let folder = path.parent().ok_or("Choose a file to write to.")?;
    if !folder.is_dir() {
        return Err(format!("There is no folder {}.", folder.display()));
    }
    let (file, temporary) = temporary.tempfile_in(folder).map_err(|e| on_disk(path, e))?.into_parts();
    Ok((tokio::fs::File::from_std(file), temporary))
}

impl Connection {
    fn bucket(&self, database: &str, bucket: &str) -> Result<GridFsBucket, String> {
        let options = GridFsBucketOptions::builder().bucket_name(bucket.to_string()).build();
        Ok(self.client()?.database(database).gridfs_bucket(options))
    }

    /// The first files with `part` in their name, and whether there are more.
    pub async fn files(&self, database: &str, bucket: &str, part: &str) -> Result<(Vec<StoredFile>, bool), String> {
        if let Some(shared) = self.shared() {
            let mut files = shared.files(database, bucket).await?;
            let name = |file: &Document| file.get_str("filename").unwrap_or_default().to_string();
            files.retain(|file| name(file).to_lowercase().contains(&part.to_lowercase()));
            files.sort_by_cached_key(|file| (name(file), file.get_datetime("uploadDate").ok().copied()));
            let more = files.len() > MOST;
            return Ok((files.iter().take(MOST).map(StoredFile::read).collect(), more));
        }
        let mut pattern = String::new();
        for letter in part.chars() {
            if letter.is_ascii() && !letter.is_ascii_alphanumeric() {
                pattern.push('\\');
            }
            pattern.push(letter);
        }
        let filter = match part {
            "" => doc! {},
            _ => doc! { "filename": { "$regex": pattern, "$options": "i" } },
        };
        let failed = |e| refusal_of("read", "the files", e);
        let files = self.client()?.database(database).collection::<RawDocumentBuf>(&format!("{bucket}.files"));
        let find = files.find(filter).sort(doc! { "filename": 1, "uploadDate": 1 });
        let cursor = find.limit(MOST as i64 + 1).max_time(READ_TIMEOUT).await.map_err(failed)?;
        let page = first_of(cursor, MOST, failed).await?;
        Ok((page.documents.iter().map(StoredFile::read).collect(), page.more))
    }

    /// Stores the file at `path`. Dropping this takes back what was sent.
    pub async fn upload(
        &self,
        database: &str,
        bucket: &str,
        path: &Path,
        name: &str,
        metadata: &str,
        progress: Progress<'_>,
    ) -> Result<(), String> {
        self.may(WRITE)?;
        let name = named(name)?;
        let metadata = parse(metadata)?;
        let kind = guess_content_type(name);
        if let Some(shared) = self.shared() {
            return shared.upload((database, bucket), path, name, kind.unwrap_or_default(), metadata, progress).await;
        }
        let files = self.writable(database, &format!("{bucket}.files"))?;
        let failed = |e| refusal_of("upload", "the file", e);
        let mut file = tokio::fs::File::open(path).await.map_err(|e| on_disk(path, e))?;
        let mut part = vec![0; PART];
        // A folder opens on some systems, and is found out here.
        let mut size = file.read(&mut part).await.map_err(|e| on_disk(path, e))?;
        let bucket = self.bucket(database, bucket)?;
        let upload = bucket.open_upload_stream(name);
        let upload = if metadata.is_empty() { upload } else { upload.metadata(metadata) };
        let mut upload = upload.await.map_err(failed)?;
        let id = upload.id().clone();
        // A task of its own, for a write that is broken off may still reach the
        // server after what was sent has been taken back. None ends the file.
        let (give, mut given) = tokio::sync::mpsc::channel::<Option<Vec<u8>>>(1);
        let store = tokio::spawn(async move {
            while let Some(part) = given.recv().await {
                match part {
                    Some(part) => AsyncWriteExt::write_all(&mut upload, &part).await?,
                    None => return upload.close().await,
                }
            }
            upload.abort().await.map_err(std::io::Error::other)
        });
        let mut sent = 0;
        // Until all is given, or it cannot be stored.
        while size > 0 && give.send(Some(part[..size].to_vec())).await.is_ok() {
            sent += size as u64;
            progress(sent);
            size = file.read(&mut part).await.map_err(|e| on_disk(path, e))?;
        }
        give.send(None).await.ok();
        let stored = store.await.map_err(|e| format!("Failed to upload the file: {e}"))?;
        stored.map_err(|e| failed(e.into()))?;
        if let Some(kind) = kind {
            // The file is stored, also if this cannot be added.
            files.update_one(doc! { "_id": id }, doc! { "$set": { "contentType": kind } }).await.ok();
        }
        Ok(())
    }

    /// Writes the file to `path`, which stays as it was until all is there.
    pub async fn download(
        &self,
        database: &str,
        bucket: &str,
        file: &StoredFile,
        path: &Path,
        progress: Progress<'_>,
    ) -> Result<(), String> {
        let failed = |e| refusal_of("download", "the file", e);
        let mut parts = if let Some(shared) = self.shared() {
            shared.download(database, bucket, &file.id).await?
        } else {
            let stored = self.bucket(database, bucket)?.open_download_stream(file.id.clone()).await.map_err(failed)?;
            let parts = futures::stream::try_unfold(stored, move |mut stored| async move {
                let mut part = vec![0; PART];
                let size = AsyncReadExt::read(&mut stored, &mut part).await.map_err(|e| failed(e.into()))?;
                part.truncate(size);
                Ok((size > 0).then_some((part, stored)))
            });
            parts.boxed()
        };
        let (mut target, temporary) = replacing(path)?;
        let mut fetched = 0;
        while let Some(part) = parts.try_next().await? {
            target.write_all(&part).await.map_err(|e| on_disk(path, e))?;
            fetched += part.len() as u64;
            progress(fetched);
        }
        target.flush().await.map_err(|e| on_disk(path, e))?;
        drop(target);
        temporary.persist(path).map_err(|e| on_disk(path, e.error))
    }

    pub async fn rename_file(&self, database: &str, bucket: &str, file: &StoredFile, name: &str) -> Result<(), String> {
        self.may(WRITE)?;
        let name = named(name)?;
        if let Some(shared) = self.shared() {
            let (this_one, named) = (doc! { "_id": { "$eq": &file.id } }, doc! { "$set": { "filename": name } });
            return match shared.update(database, &format!("{bucket}.files"), &this_one, &named).await? {
                0 => Err("The file was deleted by someone else.".into()),
                _ => Ok(()),
            };
        }
        self.writable(database, bucket)?;
        let renamed = self.bucket(database, bucket)?.rename(file.id.clone(), name).await;
        renamed.map_err(|e| refusal_of("rename", "the file", e))
    }

    pub async fn delete_file(&self, database: &str, bucket: &str, file: &StoredFile) -> Result<(), String> {
        self.may(WRITE)?;
        if let Some(shared) = self.shared() {
            return shared.delete_file(database, bucket, &file.id).await;
        }
        self.writable(database, bucket)?;
        let deleted = self.bucket(database, bucket)?.delete(file.id.clone()).await;
        deleted.map_err(|e| refusal_of("delete", "the file", e))
    }
}
