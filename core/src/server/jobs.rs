//! Dumps and restores, which an MQLens Server runs with its own tools.

use crate::dump::{why, Dump};
use crate::files::{on_disk, Progress};
use crate::server::channel::client;
use crate::server::errors;
use crate::server::pb::mqlens::v1::start_restore_request::Kind;
use crate::server::pb::mqlens::v1::task_service_client::TaskServiceClient;
use crate::server::pb::mqlens::v1::{
    ArtifactChunk, CancelTaskRequest, DeleteTaskRequest, DownloadArtifactRequest, RestoreOptions, StartDumpRequest,
    StartRestoreRequest, Task, WatchTaskRequest,
};
use crate::server::session::{next_message, Speaking};
use crate::server::shared::{attended, parts, Shared, Tell};
use futures::{stream, Stream, StreamExt as _};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use tokio::io::AsyncWriteExt as _;
use tokio::sync::mpsc;

/// The first version that takes back what a dump leaves on the server.
const TASKS: u32 = 8;

/// The path of each file in a dump, and where it is on this computer.
pub(crate) type Files = Vec<(String, PathBuf)>;

/// One that runs on the server. Dropping this stops it there, and takes back
/// the files it left.
struct Job {
    speaking: Speaking,
    id: String,
    running: bool,
    /// A drop may happen on any thread.
    runtime: tokio::runtime::Handle,
}

impl Job {
    fn new(shared: &Shared, task: Task) -> Self {
        let runtime = tokio::runtime::Handle::current();
        Self { speaking: shared.speaking.clone(), id: task.id, running: true, runtime }
    }

    /// Waits until it is done.
    async fn done(&mut self) -> Result<(), String> {
        let task = ended(&self.speaking, &self.id).await?;
        self.running = false;
        match task.state.as_str() {
            "completed" => Ok(()),
            "cancelled" => Err("It was stopped on the MQLens Server.".into()),
            _ => {
                let said = task.error.lines().map(|line| line.split_once('\t').map_or(line, |(_, said)| said));
                Err(why(&said.map(String::from).collect::<Vec<_>>()))
            }
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let (speaking, id, running) = (self.speaking.clone(), std::mem::take(&mut self.id), self.running);
        self.runtime.spawn(async move {
            if running {
                let request = CancelTaskRequest { id: id.clone() };
                let call = speaking.call(request, |channel, request| async move {
                    client!(TaskServiceClient, channel).cancel_task(request).await
                });
                call.await.ok();
                // One that still runs cannot be deleted.
                ended(&speaking, &id).await.ok();
            }
            // What stays, the server deletes after a day.
            let call = speaking.call(DeleteTaskRequest { id }, |channel, request| async move {
                client!(TaskServiceClient, channel).delete_task(request).await
            });
            call.await.ok();
        });
    }
}

/// How a task on the server ended, once it has.
async fn ended(speaking: &Speaking, id: &str) -> Result<Task, String> {
    let request = WatchTaskRequest { id: id.into() };
    let told = speaking.open_stream(request, |channel, request| async move {
        client!(TaskServiceClient, channel).watch_task(request).await
    });
    let mut told = told.await?;
    // There may be nothing new for a long time.
    while let Some(task) = told.message().await.map_err(|status| errors::describe(&status))? {
        if task.state != "running" {
            return Ok(task);
        }
    }
    Err("The MQLens Server stopped telling about it.".into())
}

impl Shared {
    /// Writes a dump to `to`, a file or a folder that is there and empty.
    pub(crate) async fn dump(&self, what: &Dump, to: &Path) -> Result<(), String> {
        self.needs(TASKS, "dumps")?;
        let request = StartDumpRequest {
            connection_id: self.id.clone(),
            database: what.database.clone(),
            collection: what.collection.clone(),
            archive: what.archive,
            gzip: what.gzip,
            query: what.query.trim().into(),
            force_table_scan: what.scan,
            dump_users_and_roles: what.users,
            oplog: false,
        };
        let started = self.speaking.call(request, |channel, request| async move {
            client!(TaskServiceClient, channel).start_dump(request).await
        });
        let mut job = Job::new(self, started.await?);
        job.done().await?;
        self.fetch(&job.id, to, what.archive).await
    }

    async fn fetch(&self, id: &str, to: &Path, archive: bool) -> Result<(), String> {
        let request = DownloadArtifactRequest { id: id.into() };
        let sent = self.speaking.open_stream(request, |channel, request| async move {
            client!(TaskServiceClient, channel).download_artifact(request).await
        });
        let mut sent = sent.await?;
        // One file after the other, each in parts.
        let mut open: Option<(String, PathBuf, tokio::fs::File)> = None;
        while let Some(part) = next_message(&mut sent).await? {
            if open.as_ref().is_none_or(|(name, ..)| *name != part.path) {
                close(open.take()).await?;
                let path = if archive { to.into() } else { inside(to, &part.path)? };
                let folder = path.parent().unwrap_or(to);
                tokio::fs::create_dir_all(folder).await.map_err(|e| on_disk(folder, e))?;
                let mut file = tokio::fs::OpenOptions::new();
                // Two names may be one to this computer, such as `a` and `A`.
                file.write(true).create_new(!archive);
                let file = file.open(&path).await.map_err(|e| on_disk(&path, e))?;
                open = Some((part.path, path, file));
            }
            if let Some((_, path, file)) = &mut open {
                file.write_all(&part.data).await.map_err(|e| on_disk(path, e))?;
            }
        }
        if archive && open.is_none() {
            return Err("The MQLens Server sent no file.".into());
        }
        close(open).await
    }

    /// Sends the files of a dump and has them restored.
    pub(crate) async fn restore(&self, options: RestoreOptions, files: Files) -> Result<(), String> {
        self.needs(TASKS, "restores")?;
        let (tell, told) = mpsc::unbounded_channel();
        let options = RestoreOptions { connection_id: self.id.clone(), ..options };
        let sending = Sending { options, files: files.into(), tell };
        let call = self.speaking.call_unbounded(sending, |channel, request| async move {
            client!(TaskServiceClient, channel).start_restore(request.map(messages)).await
        });
        let progress: Progress<'_> = &|_| {};
        Job::new(self, attended(call, told, progress).await?).done().await
    }
}

async fn close(open: Option<(String, PathBuf, tokio::fs::File)>) -> Result<(), String> {
    match open {
        Some((_, path, mut file)) => file.flush().await.map_err(|e| on_disk(&path, e)),
        None => Ok(()),
    }
}

/// Where a file goes that the server calls `name`, which could be anything.
fn inside(folder: &Path, name: &str) -> Result<PathBuf, String> {
    let path = Path::new(name);
    if name.is_empty() || !path.components().all(|part| matches!(part, Component::Normal(_))) {
        return Err(format!("The MQLens Server sent a file outside of the dump: {name:?}"));
    }
    Ok(folder.join(path))
}

/// All that is needed to send a dump, also a second time.
#[derive(Clone)]
struct Sending {
    options: RestoreOptions,
    files: Arc<[(String, PathBuf)]>,
    tell: Tell,
}

fn messages(sending: Sending) -> impl Stream<Item = StartRestoreRequest> + Send + 'static {
    let Sending { options, files, tell } = sending;
    let files = stream::iter(0..files.len()).flat_map(move |at| {
        let (name, path) = files[at].clone();
        parts(path, tell.clone()).map(move |data| Kind::File(ArtifactChunk { path: name.clone(), data: data.into() }))
    });
    let options = stream::once(async { Kind::Options(options) });
    options.chain(files).map(|kind| StartRestoreRequest { kind: Some(kind) })
}
