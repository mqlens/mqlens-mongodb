//! Whole databases to and from files, through MongoDB's own `mongodump` and
//! `mongorestore`.

use crate::connect::Connection;
use crate::files::{on_disk, replacing, Progress};
use crate::mongotools::{
    explain_database_tools_oidc_failure, extract_unsupported_tls_params, parse_tool_progress, prepare_tool_uri,
    redact_uris_in_text, write_tool_config, ToolProgress,
};
use crate::profiles::{CONFIRM_MSG, READ_ONLY_MSG};
use mongodb::bson::Document;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{BufReader, Read, Seek};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::AsyncBufReadExt;

/// What to dump, and where to.
#[derive(Clone, Debug, Default)]
pub struct Dump {
    /// Empty for the whole server.
    pub database: String,
    /// Empty for the whole database.
    pub collection: String,
    /// Which documents of the one collection, empty for all of them.
    pub query: String,
    pub to: PathBuf,
    /// One file and not a folder of files.
    pub archive: bool,
    pub gzip: bool,
    /// The accounts of the one database; a whole server has them anyway.
    pub users: bool,
    /// Reads without an index.
    pub scan: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Collection,
    TimeSeries,
    View,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Database {
    pub name: String,
    pub items: Vec<Item>,
    /// Whether accounts were dumped with it.
    pub users: bool,
}

/// A dump on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub path: PathBuf,
    pub archive: bool,
    pub gzip: bool,
    pub databases: Vec<Database>,
}

/// Each as database and collection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pick {
    pub from: (String, String),
    pub to: (String, String),
}

#[derive(Clone, Debug, Default)]
pub struct Restore {
    pub picks: Vec<Pick>,
    /// Drops what has the same name first.
    pub drop: bool,
    pub indexes: bool,
    pub users: bool,
    /// Adds the documents one by one in the order they were dumped.
    pub in_order: bool,
    pub stop_on_error: bool,
    /// Takes documents that the collection's rules would refuse.
    pub skip_rules: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restored {
    pub documents: u64,
    pub refused: u64,
    /// What the server said to the first it refused.
    pub why: Option<String>,
}

/// Such as `2026-12-31`, for the name of a dump.
pub fn today() -> String {
    let now = mongodb::bson::DateTime::now().try_to_rfc3339_string().unwrap_or_default();
    now.chars().take(10).collect()
}

const ACCOUNTS: &str = "$admin.system.";
const BUCKETS: &str = "system.buckets.";

/// Databases by name, with what they hold by name.
#[derive(Default)]
struct Listing(BTreeMap<String, (BTreeMap<String, Kind>, bool)>);

impl Listing {
    fn add(&mut self, database: &str, collection: &str, kind: Kind) {
        let (items, users) = self.0.entry(database.into()).or_default();
        if collection.starts_with(ACCOUNTS) || (database == "admin" && collection.starts_with("system.")) {
            *users |= collection.ends_with("system.users");
            return;
        }
        let (name, kind) = match collection.strip_prefix(BUCKETS) {
            Some(name) => (name, Kind::TimeSeries),
            None => (collection, kind),
        };
        let known = items.entry(name.into()).or_insert(kind);
        // A view has rules but no documents.
        if *known == Kind::View {
            *known = kind;
        }
    }

    fn databases(self) -> Vec<Database> {
        let databases = self.0.into_iter().map(|(name, (items, users))| Database {
            name,
            items: items.into_iter().map(|(name, kind)| Item { name, kind }).collect(),
            users,
        });
        databases.filter(|one| one.users || !one.items.is_empty()).collect()
    }
}

/// Tells what the dump at `path` holds, a file or a folder.
pub fn look(path: &Path) -> Result<Found, String> {
    let about = std::fs::metadata(path).map_err(|e| on_disk(path, e))?;
    if about.is_dir() {
        look_in_folder(path)
    } else {
        look_in_archive(path)
    }
}

fn look_in_folder(path: &Path) -> Result<Found, String> {
    let (mut listing, mut packed, mut plain) = (Listing::default(), false, false);
    // Whether it has files of a database itself.
    let mut list = |folder: &Path| -> Result<bool, String> {
        let database = folder.file_name().unwrap_or_default().to_string_lossy();
        let mut some = false;
        for entry in std::fs::read_dir(folder).map_err(|e| on_disk(folder, e))? {
            let file = entry.map_err(|e| on_disk(folder, e))?.file_name();
            let file = file.to_string_lossy();
            let (name, gzip) = file.strip_suffix(".gz").map_or((&*file, false), |name| (name, true));
            let (name, kind) = match (name.strip_suffix(".metadata.json"), name.strip_suffix(".bson")) {
                (Some(name), _) => (name, Kind::View),
                (_, Some(name)) => (name, Kind::Collection),
                _ => continue,
            };
            let name = percent_encoding::percent_decode_str(name).decode_utf8_lossy();
            // The rules of a time series are not named after its buckets.
            listing.add(&database, &name, kind);
            packed |= gzip;
            plain |= !gzip;
            some = true;
        }
        Ok(some)
    };
    let mut root = path;
    if list(path)? {
        // The tool wants the folder around it, and says nothing if it is not.
        root = path.parent().unwrap_or(path);
    } else {
        for entry in std::fs::read_dir(path).map_err(|e| on_disk(path, e))? {
            let folder = entry.map_err(|e| on_disk(path, e))?.path();
            if folder.is_dir() {
                list(&folder)?;
            }
        }
    }
    if packed && plain {
        return Err("Some files in this folder are compressed and some are not, so it is not one dump.".into());
    }
    let databases = listing.databases();
    if databases.is_empty() {
        return Err("There is no dump in this folder.".into());
    }
    Ok(Found { path: root.into(), archive: false, gzip: packed, databases })
}

/// An archive starts with a number, a document about itself and one for each
/// collection, up to a mark.
fn look_in_archive(path: &Path) -> Result<Found, String> {
    const MAGIC: [u8; 4] = 0x8199e26d_u32.to_le_bytes();
    const END: [u8; 4] = [0xff; 4];
    let mut file = std::fs::File::open(path).map_err(|e| on_disk(path, e))?;
    let mut start = Vec::new();
    file.by_ref().take(2).read_to_end(&mut start).map_err(|e| on_disk(path, e))?;
    file.rewind().map_err(|e| on_disk(path, e))?;
    let gzip = start == [0x1f, 0x8b];
    let file = BufReader::new(file);
    let mut read: Box<dyn Read> = match gzip {
        true => Box::new(BufReader::new(flate2::read::MultiGzDecoder::new(file))),
        false => Box::new(file),
    };
    let mut four = [0; 4];
    if read.read_exact(&mut four).is_err() || four != MAGIC {
        return Err("This file is not an archive made by mongodump.".into());
    }
    let damaged = || "This archive is damaged: its list of collections breaks off.".to_string();
    let (mut listing, mut header) = (Listing::default(), true);
    loop {
        read.read_exact(&mut four).map_err(|_| damaged())?;
        if four == END {
            break;
        }
        // No document is larger than what the server takes, with some to spare.
        let size = u32::from_le_bytes(four) as usize;
        if !(5..=32 << 20).contains(&size) {
            return Err(damaged());
        }
        let mut bytes = four.to_vec();
        read.by_ref().take(size as u64 - 4).read_to_end(&mut bytes).map_err(|_| damaged())?;
        let entry: Document = mongodb::bson::from_slice(&bytes).map_err(|_| damaged())?;
        if !std::mem::take(&mut header) {
            let text = |name| entry.get_str(name).unwrap_or_default();
            let kind = match text("type") {
                "view" => Kind::View,
                "timeseries" => Kind::TimeSeries,
                _ => Kind::Collection,
            };
            listing.add(text("db"), text("collection"), kind);
        }
    }
    let databases = listing.databases();
    if databases.is_empty() {
        return Err("There is nothing in this archive.".into());
    }
    Ok(Found { path: path.into(), archive: true, gzip, databases })
}

/// What `mongorestore` is to do. A value goes behind its flag's `=`, so that
/// one that starts with `-` is not a flag.
fn restore_args(found: &Found, options: &Restore) -> Result<Vec<String>, String> {
    if options.picks.is_empty() && !options.users {
        return Err("Choose what to restore.".into());
    }
    let mut targets = HashSet::new();
    for pick in &options.picks {
        if pick.to.0.trim().is_empty() || pick.to.1.trim().is_empty() {
            return Err(format!("{} needs a name.", pick.from.1));
        }
        // A dump may come from anyone. The tool splits at the first point and
        // reads patterns, so such a name would mean something else to it.
        for (database, name) in [&pick.from, &pick.to] {
            if database.is_empty() || database.contains(['.', '*', '/', '\\', '"', '$', ' ', '\0']) {
                return Err(format!("“{database}” cannot be the name of a database."));
            }
            if database == "admin" && name.starts_with("system.") {
                return Err("Users and roles are restored with their own option.".into());
            }
        }
        if !targets.insert(&pick.to) {
            return Err(format!("Two of them would be restored as {}.{}.", pick.to.0, pick.to.1));
        }
    }
    let mut args = Vec::new();
    let mut dir = found.path.clone();
    let accounts = found.databases.iter().find(|one| one.users).filter(|_| options.users);
    if let Some(database) = accounts.filter(|one| one.name != "admin") {
        // The tool then restores all of it, whatever else is asked for.
        let name = &database.name;
        let whole = options.picks.len() == database.items.len()
            && options.picks.iter().all(|pick| pick.from == pick.to && pick.from.0 == *name);
        if !whole {
            return Err(format!("Users and roles can only be restored with all of {name}, under its own name."));
        }
        args.extend(["--restoreDbUsersAndRoles".into(), format!("--db={name}")]);
        dir.push(name);
    } else {
        if accounts.is_some() {
            args.extend(["users", "roles", "version"].map(|name| format!("--nsInclude=admin.system.{name}")));
        }
        for Pick { from, to } in &options.picks {
            let kind = found.databases.iter().filter(|one| one.name == from.0).flat_map(|one| &one.items);
            let Some(item) = kind.into_iter().find(|item| item.name == from.1) else {
                return Err(format!("{}.{} is not in this dump.", from.0, from.1));
            };
            // ponytail: one flag for each, 32,000 characters are the limit on Windows.
            args.push(format!("--nsInclude={}.{}", from.0, pattern(&from.1)));
            if from == to {
                continue;
            }
            // The name of a time series alone changes nothing: it would go to
            // where it came from.
            let prefix = if item.kind == Kind::TimeSeries { BUCKETS } else { "" };
            args.push(format!("--nsFrom={}.{prefix}{}", from.0, pattern(&from.1)));
            args.push(format!("--nsTo={}.{prefix}{}", to.0, pattern(&to.1)));
        }
    }
    let path = dir.to_string_lossy();
    args.push(if found.archive { format!("--archive={}", found.path.display()) } else { format!("--dir={path}") });
    let flags = [
        (found.gzip, "--gzip"),
        (options.drop, "--drop"),
        (!options.indexes, "--noIndexRestore"),
        (options.in_order, "--maintainInsertionOrder"),
        (options.stop_on_error, "--stopOnError"),
        (options.skip_rules, "--bypassDocumentValidation"),
    ];
    args.extend(flags.iter().filter(|(on, _)| *on).map(|(_, flag)| flag.to_string()));
    Ok(args)
}

/// A name that stands for itself only.
fn pattern(name: &str) -> String {
    name.replace('\\', r"\\").replace('*', r"\*")
}

/// How many documents are done, from the lines of a tool.
#[derive(Default)]
struct Counted(HashMap<String, u64>);

impl Counted {
    /// Whether `line` changed it.
    fn hear(&mut self, line: &str) -> bool {
        let (name, count) = match parse_tool_progress(line) {
            Some(ToolProgress::NamespaceDone { ns, docs }) => (ns, docs),
            // `shop.orders  101/1200  (8.4%)`; a size in bytes is no number.
            Some(ToolProgress::Info(text)) => {
                let mut words = text.rsplitn(3, ' ').skip(1);
                let count = words.next().and_then(|part| part.split_once('/')?.0.parse().ok());
                let (Some(count), Some(name)) = (count, words.next()) else {
                    return false;
                };
                (name.to_string(), count)
            }
            None => return false,
        };
        let name = name.trim_matches('`');
        // Accounts are no documents of anyone's.
        if name.starts_with("admin.system.") {
            return false;
        }
        self.0.insert(name.into(), count);
        true
    }

    fn all(&self) -> u64 {
        self.0.values().sum()
    }
}

/// `4 document(s) restored successfully. 2 document(s) failed to restore.`
fn totals(line: &str) -> Option<(u64, u64)> {
    let (restored, rest) = line.split_once(" document(s) restored successfully. ")?;
    let refused = rest.split(' ').next()?;
    Some((restored.rsplit(['\t', ' ']).next()?.parse().ok()?, refused.parse().ok()?))
}

impl Connection {
    /// Runs a tool against this server and tells its last lines. It ends with
    /// this, so that it can be stopped.
    async fn run_tool(&self, tool: &str, args: &[String], mut hear: impl FnMut(&str)) -> Result<(), String> {
        let uri = prepare_tool_uri(&self.uri, self._tunnel.is_some());
        let (uri, insecure) = extract_unsupported_tls_params(&uri);
        // Others on this computer could read a password among the arguments.
        let config = write_tool_config(&uri)?;
        let mut command = tokio::process::Command::new(tool);
        command.args(args).args(insecure).arg("--config").arg(config.path());
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(crate::mongotools::NO_WINDOW);
        let mut child = command.spawn().map_err(|e| format!("{tool} could not be started: {e}"))?;
        let mut said = tokio::io::BufReader::new(child.stderr.take().ok_or("The tool says nothing.")?);
        let (mut line, mut last) = (Vec::new(), VecDeque::new());
        // Names may be in any encoding.
        while said.read_until(b'\n', &mut line).await.map_err(|e| e.to_string())? > 0 {
            let text = String::from_utf8_lossy(&line).trim_end().to_string();
            line.clear();
            hear(&text);
            let text = text.split_once('\t').map_or(text.as_str(), |(_, text)| text);
            last.push_back(text.to_string());
            if last.len() > 4 {
                last.pop_front();
            }
        }
        let status = child.wait().await.map_err(|e| e.to_string())?;
        if status.success() {
            return Ok(());
        }
        match why(last.make_contiguous()) {
            why if why.is_empty() => Err(format!("{tool} ended with {status}.")),
            why => Err(why),
        }
    }

    /// Writes a dump with the `mongodump` at `tool`. It takes its place once it
    /// is whole. Tells how many documents are in it.
    pub async fn dump(&self, tool: &str, what: &Dump, progress: Progress<'_>) -> Result<u64, String> {
        let mut args = Vec::new();
        let names = [("db", &what.database), ("collection", &what.collection), ("query", &what.query)];
        for (flag, value) in names {
            if !value.trim().is_empty() {
                args.push(format!("--{flag}={value}"));
            }
        }
        let flags = [(what.gzip, "--gzip"), (what.users, "--dumpDbUsersAndRoles"), (what.scan, "--forceTableScan")];
        args.extend(flags.iter().filter(|(on, _)| *on).map(|(_, flag)| flag.to_string()));
        let mut counted = Counted::default();
        let hear = |line: &str| {
            if counted.hear(line) {
                progress(counted.all());
            }
        };
        if what.archive {
            let (file, temporary) = replacing(&what.to)?;
            // The tool opens it itself.
            drop(file);
            args.push(format!("--archive={}", temporary.display()));
            self.run_tool(tool, &args, hear).await?;
            temporary.persist(&what.to).map_err(|e| on_disk(&what.to, e.error))?;
        } else {
            let there = std::fs::read_dir(&what.to).map(|mut files| files.next().is_some());
            if there.unwrap_or(false) {
                return Err("There are files in this folder already. Choose a new or an empty one.".into());
            }
            let around = what.to.parent().ok_or("Choose a folder to write to.")?;
            let temporary = tempfile::Builder::new().prefix(".mqlens-dump-").tempdir_in(around);
            let temporary = temporary.map_err(|e| on_disk(around, e))?;
            args.push(format!("--out={}", temporary.path().display()));
            self.run_tool(tool, &args, hear).await?;
            // Only an empty one goes.
            std::fs::remove_dir(&what.to).ok();
            std::fs::rename(temporary.path(), &what.to).map_err(|e| on_disk(&what.to, e))?;
        }
        Ok(counted.all())
    }

    /// Restores from what `look` found with the `mongorestore` at `tool`.
    pub async fn restore(
        &self,
        tool: &str,
        found: &Found,
        options: &Restore,
        confirmed: bool,
        progress: Progress<'_>,
    ) -> Result<Restored, String> {
        if self.is_read_only() {
            return Err(READ_ONLY_MSG.into());
        }
        // Accounts that are there are replaced.
        if self.asks_for_name() && (options.drop || options.users) && !confirmed {
            return Err(CONFIRM_MSG.into());
        }
        let args = restore_args(found, options)?;
        let (mut counted, mut done) = (Counted::default(), Restored { documents: 0, refused: 0, why: None });
        self.run_tool(tool, &args, |line| {
            if counted.hear(line) {
                progress(counted.all());
            }
            if let Some((documents, refused)) = totals(line) {
                (done.documents, done.refused) = (documents, refused);
            }
            if let Some((_, why)) = line.split_once("continuing through error: ") {
                done.why.get_or_insert_with(|| why.into());
            }
        })
        .await?;
        Ok(done)
    }
}

/// What went wrong, from the last lines of a tool, without passwords.
fn why(last: &[String]) -> String {
    let all = last.join("\n");
    if explain_database_tools_oidc_failure(&all).is_some() {
        return NO_SIGN_IN.into();
    }
    redact_uris_in_text(last.iter().find_map(|line| line.strip_prefix("Failed: ")).unwrap_or(&all))
}

const NO_SIGN_IN: &str = "MongoDB's tools cannot sign in through the browser. Use a connection with a user name and a password to dump and restore.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dump_cannot_reach_for_more_than_was_picked() {
        let refused = |from: (&str, &str), to: (&str, &str)| {
            let own = |(database, name): (&str, &str)| (database.to_string(), name.to_string());
            let items = vec![Item { name: from.1.into(), kind: Kind::Collection }];
            let database = Database { name: from.0.into(), items, users: false };
            let found = Found { path: "all".into(), archive: true, gzip: false, databases: vec![database] };
            let picks = vec![Pick { from: own(from), to: own(to) }];
            restore_args(&found, &Restore { picks, ..Restore::default() }).is_err()
        };
        assert!(!refused(("shop", "a.b*"), ("shop_2", "a.b*")));
        assert!(!refused(("admin", "mine"), ("admin", "mine")));
        for name in ["*", "admin.system", r"a\b", "a/b", "a b", "a\"b", "$a", "a\0b", "", ".."] {
            assert!(refused((name, "users"), ("shop", "users")), "from {name:?}");
            assert!(refused(("shop", "users"), (name, "users")), "to {name:?}");
        }
        // Accounts only come back when they are asked for.
        assert!(refused(("shop", "system.users"), ("admin", "system.users")));
    }

    #[test]
    fn the_reason_has_no_password_and_no_other_lines() {
        let last = ["ignoring something", "Failed: cannot reach mongodb://ada:fixture-password@db/", "0 document(s)"];
        assert_eq!(why(&last.map(str::to_string)), "cannot reach mongodb://ada:***@db/");
        assert_eq!(why(&["one".into(), "two".into()]), "one\ntwo");
        let sign_in = "Failed: must specify at least one of OIDCMachineCallback, OIDCHumanCallback, or ENVIRONMENT authMechanismProperty";
        assert_eq!(why(&[sign_in.into()]), NO_SIGN_IN);
    }

    #[test]
    fn documents_are_counted_while_a_tool_runs() {
        let mut counted = Counted::default();
        let lines = [
            ("2026-12-31T06:01:15.586+0000\t[##......]  shop.orders  101/1200  (8.4%)", 101),
            ("2026-12-31T06:01:15.586+0000\t[####....]  shop.orders  600/1200  (50.0%)", 600),
            ("2026-12-31T06:01:15.586+0000\t[####....]  shop.old orders  5/10  (50.0%)", 605),
            ("2026-12-31T06:01:15.587+0000\tdone dumping `shop.orders` (1200 documents)", 1205),
            ("2026-12-31T06:01:15.587+0000\tdone dumping `admin.system.users` (4 documents)", 1205),
            // This one is in bytes.
            ("2026-12-31T06:01:15.587+0000\t[##......]  shop.big  16.5MB/99.1MB  (16.6%)", 1205),
        ];
        for (line, all) in lines {
            counted.hear(line);
            assert_eq!(counted.all(), all, "{line}");
        }
        let line =
            "2026-12-31T06:01:16.993+0000\t4 document(s) restored successfully. 2 document(s) failed to restore.";
        assert_eq!(totals(line), Some((4, 2)));
    }
}
