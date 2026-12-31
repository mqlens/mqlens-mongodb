//! A `mongosh` that an MQLens Server runs, reached through a stream.

use crate::server::channel::client;
use crate::server::errors;
use crate::server::pb::mqlens::v1::shell_service_client::ShellServiceClient;
use crate::server::pb::mqlens::v1::MongoshClientMsg;
use crate::server::shared;
use futures::future::Shared;
use futures::{stream, FutureExt as _, Stream, StreamExt as _};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, DuplexStream};
use tokio::sync::oneshot;
use tokio::task::AbortHandle;

const PIPE: usize = 64 * 1024;

/// Its ends here, as one that runs on this computer has them.
pub(crate) struct Served {
    pub(crate) to: DuplexStream,
    pub(crate) from: DuplexStream,
    /// What the server said when it ended it.
    pub(crate) why: Arc<Mutex<Option<String>>>,
    /// Aborting this ends it on the server.
    pub(crate) pump: AbortHandle,
}

/// Its first message, and then what is typed. Used twice only when the first
/// call is refused, before anything is typed.
#[derive(Clone)]
struct Typed {
    first: MongoshClientMsg,
    typed: Arc<tokio::sync::Mutex<DuplexStream>>,
    /// Over once the pump is: the server is told that nobody is left only when
    /// both directions are.
    until: Shared<oneshot::Receiver<()>>,
}

fn messages(Typed { first, typed, until }: Typed) -> impl Stream<Item = MongoshClientMsg> + Send + 'static {
    let typed = stream::unfold(typed, |typed| async move {
        let mut input = vec![0; PIPE];
        let read = typed.lock().await.read(&mut input).await.ok().filter(|read| *read > 0)?;
        input.truncate(read);
        Some((MongoshClientMsg { input: input.into(), ..Default::default() }, typed))
    });
    stream::once(async { first }).chain(typed).take_until(until)
}

impl shared::Shared {
    pub(crate) async fn shell(&self) -> Result<Served, String> {
        let (to, typed) = tokio::io::duplex(PIPE);
        let first = MongoshClientMsg { connection_id: self.id.clone(), ..Default::default() };
        let (here, until) = oneshot::channel::<()>();
        let typed = Typed { first, typed: Arc::new(typed.into()), until: until.shared() };
        let told = self.speaking.open_stream(typed, |channel, request| async move {
            client!(ShellServiceClient, channel).mongosh_session(request.map(messages)).await
        });
        let mut told = told.await?;
        let (mut say, from) = tokio::io::duplex(PIPE);
        let why = Arc::new(Mutex::new(None));
        let ended = why.clone();
        // A shell may be quiet for as long as its user is.
        let pump = tokio::spawn(async move {
            let _here = here;
            loop {
                match told.message().await {
                    Ok(Some(message)) if say.write_all(&message.output).await.is_ok() => {}
                    Ok(_) => return,
                    Err(status) => {
                        *ended.lock().unwrap() = Some(errors::describe(&status));
                        return;
                    }
                }
            }
        });
        Ok(Served { to, from, why, pump: pump.abort_handle() })
    }
}
