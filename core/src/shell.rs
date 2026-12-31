//! MongoDB's own shell, `mongosh`, kept running for one script after another.
//! Its prompt is a pipe, so it says when a script is done by a mark of its own.

use crate::connect::{Connection, Page};
use crate::edit::ADMIN;
use crate::oidc_login::uri_requests_oidc;
use crate::share::{self, Share};
use crate::uri::normalize_mongodb_uri_options;
use base64::Engine as _;
use mongodb::bson::Document;
use serde::Deserialize;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, Mutex};
use tokio::task::AbortHandle;

/// More than anyone reads. The rest is only counted.
const LINES: usize = 2000;
/// Of a line, in bytes.
const LINE: usize = 32 * 1024;
const STOPPED: &str = "The shell was stopped.";
/// How many characters a shell on a server gets in one line. It reads a line in
/// the square of its length.
const TYPED: usize = 16 * 1024;
/// Where its file is, as JavaScript.
const FILE: &str = "globalThis.__mqlens_file";

/// Ends with this value.
pub struct Shell {
    talk: Mutex<Talk>,
    runs: Runs,
    /// What runs, for mongosh to read.
    script: std::sync::Mutex<Option<tempfile::TempPath>>,
}

enum Runs {
    Here(std::sync::Mutex<Child>),
    OnServer(AbortHandle),
}

struct Talk {
    to: Box<dyn AsyncWrite + Send + Unpin>,
    from: mpsc::Receiver<String>,
    /// Why there is no more to hear, if a server said it.
    why: Arc<std::sync::Mutex<Option<String>>>,
}

#[derive(Debug)]
pub struct Ran {
    /// The one the shell is in now.
    pub database: String,
    /// What the script ended with, if those are documents.
    pub page: Option<Page>,
    /// Why is the last thing the shell said.
    pub failed: bool,
}

/// What `shell.js` leaves behind.
#[derive(Deserialize)]
struct Left {
    database: String,
    failed: bool,
    documents: Option<Vec<Document>>,
    #[serde(default)]
    more: bool,
}

impl Connection {
    /// Starts the `mongosh` at `program`, or that of the MQLens Server, signed in
    /// as this connection is.
    pub async fn shell(&self, program: &str, database: &str) -> Result<Shell, String> {
        if let Some(shared) = self.shared() {
            self.may(ADMIN)?;
            let served = shared.shell().await?;
            let (say, from) = mpsc::channel(256);
            tokio::spawn(read_lines(served.from, say));
            let talk = Talk { to: Box::new(served.to), from, why: served.why };
            let shell = Shell { talk: talk.into(), runs: Runs::OnServer(served.pump), script: None.into() };
            let mut talk = shell.talk.lock().await;
            talk.start("prompt = ''; undefined", "").await?;
            talk.type_file(include_str!("shell.js")).await?;
            let database = quoted(database);
            let start = format!(
                "load({FILE}); undefined\nrequire('fs').rmSync({FILE}); undefined\ndb = db.getSiblingDB({database}); undefined"
            );
            talk.start(&start, "").await?;
            drop(talk);
            return Ok(shell);
        }
        let direct = self.may_write()?;
        let uri = normalize_mongodb_uri_options(&direct.uri);
        let mut command = Command::new(program);
        command.arg("--quiet");
        let company = on_command_line(&uri)?;
        if !company {
            command.arg("--nodb");
        } else {
            if direct.id_token {
                command.arg("--oidcIdTokenAsAccessToken");
            }
            command.arg(&uri);
        }
        #[cfg(windows)]
        command.creation_flags(crate::mongotools::NO_WINDOW);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("mongosh could not be started: {e}"))?;
        // It waits when nobody listens.
        let (say, from) = mpsc::channel(256);
        let (Some(to), Some(out), Some(err)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
            return Err("mongosh could not be started".into());
        };
        tokio::spawn(read_lines(out, say.clone()));
        tokio::spawn(read_lines(err, say));
        let talk = Talk { to: Box::new(to), from, why: Default::default() };
        let shell = Shell { talk: talk.into(), runs: Runs::Here(child.into()), script: None.into() };

        let helper = staged(include_str!("shell.js"))?;
        let connect = if company { String::new() } else { format!("db = connect({}); undefined\n", quoted(&uri)) };
        let start = format!(
            "prompt = ''; undefined\n{connect}load({}); undefined\ndb = db.getSiblingDB({}); undefined",
            path_of(&helper),
            quoted(database)
        );
        shell.talk.lock().await.start(&start, &uri).await?;
        Ok(shell)
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Shell {
    /// Runs `script` and hands each line it prints to `said`. With a byte
    /// `at`, only the statement there runs, or the one before.
    pub async fn run(
        &self,
        script: &str,
        at: Option<usize>,
        said: &(dyn Fn(String) + Send + Sync),
    ) -> Result<Ran, String> {
        // JavaScript counts in UTF-16.
        let at = at.and_then(|at| script.get(..at)).map(|before| before.encode_utf16().count());
        let at = at.map_or("null".into(), |at| at.to_string());
        let mut talk = self.talk.lock().await;
        let mark = format!("__mqlens_{}__", uuid::Uuid::new_v4().simple());
        let (command, path) = if let Runs::OnServer(_) = self.runs {
            talk.type_file(script).await?;
            (format!("__mqlens.run({FILE}, {at}, '{mark}')"), None)
        } else {
            let staged = staged(script)?;
            let path = staged.to_path_buf();
            *self.script.lock().unwrap() = Some(staged);
            (format!("__mqlens.run({}, {at})", path_of(&path)), Some(path))
        };
        let (mut lines, mut left) = (0, String::new());
        let hear = |mut line: String| {
            if let Some((before, part)) = line.split_once(&mark) {
                left.push_str(part);
                if before.is_empty() {
                    return;
                }
                line = before.into();
            }
            lines += 1;
            if lines <= LINES {
                said(line);
            }
        };
        talk.say(&command, hear).await?;
        if lines > LINES {
            said(format!("{} more lines are not shown", lines - LINES));
        }
        let left = match path {
            Some(path) => std::fs::read(&path).map_err(|e| e.to_string())?,
            None => base64::engine::general_purpose::STANDARD
                .decode(left)
                .map_err(|e| format!("The shell gave no result: {e}"))?,
        };
        self.script.lock().unwrap().take();
        let left: Left = serde_json::from_slice(&left).map_err(|e| format!("The shell gave no result: {e}"))?;
        Ok(Ran {
            database: left.database,
            page: left.documents.map(|documents| Page::new(documents, left.more)),
            failed: left.failed,
        })
    }

    /// Ends it at once, whatever it is doing.
    pub fn stop(&self) {
        match &self.runs {
            Runs::Here(child) => drop(child.lock().map(|mut child| child.start_kill())),
            Runs::OnServer(pump) => pump.abort(),
        }
        self.script.lock().unwrap().take();
    }
}

impl Talk {
    /// Runs what makes the shell ready, and tells without `secret` why it failed.
    async fn start(&mut self, command: &str, secret: &str) -> Result<(), String> {
        let mut said = Vec::new();
        let ended = self.say(command, |line| said.push(line)).await;
        let mut said = said.join("\n");
        if !secret.is_empty() {
            said = said.replace(secret, "…");
        }
        match (said.split_once("Uncaught"), ended) {
            (Some((_, error)), _) => Err(error.trim_start_matches(':').trim().into()),
            (None, Err(why)) if why != STOPPED => Err(why),
            (None, Err(_)) => Err(format!("mongosh ended. {said}").trim().into()),
            (None, Ok(())) => Ok(()),
        }
    }

    /// Writes `text` to a file that a shell on a server can read, by typing it.
    // ponytail: a stop before the script starts leaves the file there, which only
    // the user that runs the server can read. Nothing can reach it any more.
    async fn type_file(&mut self, text: &str) -> Result<(), String> {
        let name = uuid::Uuid::new_v4().simple();
        let mut command = format!(
            "{FILE} = require('path').join(require('os').tmpdir(), 'mqlens-shell-{name}.js'); undefined\n\
             require('fs').writeFileSync({FILE}, '', {{ mode: 0o600, flag: 'wx' }})"
        );
        let mut rest = text;
        while !rest.is_empty() {
            let end = rest.char_indices().nth(TYPED).map_or(rest.len(), |(end, _)| end);
            let (part, after) = rest.split_at(end);
            command.push_str(&format!("\nrequire('fs').appendFileSync({FILE}, {})", quoted(part)));
            rest = after;
        }
        let mut said = String::new();
        self.say(&command, |line| said.push_str(&line)).await?;
        if said.is_empty() {
            return Ok(());
        }
        self.say(&format!("require('fs').rmSync({FILE}, {{ force: true }})"), |_| {}).await?;
        Err(format!("The script could not be handed over: {}", said.trim_start_matches("Uncaught ")))
    }

    async fn say(&mut self, command: &str, mut say: impl FnMut(String) + Send) -> Result<(), String> {
        // A value the shell shows by itself, so no script can silence it.
        let mark = format!("__mqlens_{}__", uuid::Uuid::new_v4().simple());
        let command = format!("{command}\n'{mark}'\n");
        // If it cannot be told, it has ended, and what is left to hear says why.
        self.to.write_all(command.as_bytes()).await.ok();
        // An empty line is held back: the last one shows that `command` has no value.
        let mut empty = false;
        loop {
            let Some(line) = self.from.recv().await else {
                return Err(self.stopped());
            };
            let done = line.strip_suffix(&mark);
            if std::mem::take(&mut empty) && done.is_none() {
                say(String::new());
            }
            match done.unwrap_or(&line) {
                "" => empty = true,
                line => say(line.into()),
            }
            if done.is_some() {
                return Ok(());
            }
        }
    }

    fn stopped(&self) -> String {
        self.why.lock().unwrap().clone().unwrap_or_else(|| STOPPED.into())
    }
}

async fn read_lines(mut from: impl AsyncRead + Unpin, say: mpsc::Sender<String>) {
    let (mut line, mut chunk) = (Vec::new(), [0; 8192]);
    loop {
        let read = from.read(&mut chunk).await.unwrap_or(0);
        line.extend_from_slice(&chunk[..read]);
        while let Some(end) = line.iter().position(|&byte| byte == b'\n') {
            let mut whole: Vec<u8> = line.drain(..=end).collect();
            whole.pop();
            if say.send(text(&whole)).await.is_err() {
                return;
            }
        }
        // A mark may follow at the end of it.
        if line.len() > 2 * LINE {
            line.drain(LINE..line.len() - 1024);
        }
        if read == 0 {
            if !line.is_empty() {
                say.send(text(&line)).await.ok();
            }
            return;
        }
    }
}

fn text(line: &[u8]) -> String {
    String::from_utf8_lossy(line).replace('\r', "")
}

/// Whether mongosh is to start with `uri`, where other programs can read it.
fn on_command_line(uri: &str) -> Result<bool, String> {
    // Only a company sign-in goes by the options it starts with.
    if !uri_requests_oidc(uri) {
        return Ok(false);
    }
    if share::one(uri, Share { passwords: false, settings: true }).as_deref() != Ok(uri) {
        return Err("The shell can't use this connection: mongosh takes a company sign-in on its command line, \
                    where other programs could read the password that this connection string has."
            .into());
    }
    Ok(true)
}

/// A file only this user can read, gone with this value.
fn staged(script: &str) -> Result<tempfile::TempPath, String> {
    let file = tempfile::Builder::new().prefix("mqlens-shell-").suffix(".js").tempfile();
    let path = file.map_err(|e| format!("The script could not be handed over: {e}"))?.into_temp_path();
    std::fs::write(&path, script).map_err(|e| format!("The script could not be handed over: {e}"))?;
    Ok(path)
}

fn path_of(path: &Path) -> String {
    quoted(&path.to_string_lossy())
}

/// As JavaScript, on one line: these two end one there but not in JSON.
fn quoted(text: &str) -> String {
    serde_json::Value::from(text).to_string().replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_company_sign_in_puts_no_password_on_the_command_line() {
        let uri = "mongodb://ada@db.test/?authMechanism=MONGODB-OIDC&authSource=%24external&tls=true";
        assert_eq!(on_command_line(uri), Ok(true));
        assert_eq!(on_command_line("mongodb://ada:pw@db.test/?tls=true"), Ok(false));
        for secret in ["tlsCertificateKeyFilePassword=pw", "PROXYPASSWORD=pw", "%70roxyPassword=pw"] {
            let error = on_command_line(&format!("{uri}&{secret}")).unwrap_err();
            assert!(!error.contains("pw"), "{error}");
        }
        assert!(on_command_line(&uri.replace("ada@", "ada:pw@")).is_err());
    }
}
