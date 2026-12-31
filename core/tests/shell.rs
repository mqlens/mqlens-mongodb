//! Needs a mongosh, which `MQLENS_TEST_MONGOSH` names.
use mongodb::bson::doc;
use mqlens_core::connect::Connection;
use mqlens_core::oidc_login::no_browser_opener;
use mqlens_core::profiles::READ_ONLY_MSG;
use mqlens_core::shell::{Ran, Shell};
use std::sync::Mutex;
use std::time::Duration;

async fn connected(uri: &str, mode: &str) -> Connection {
    let profile = serde_json::json!({ "id": "t", "name": "t", "uri": uri, "connection_mode": mode });
    Connection::open(&serde_json::from_value(profile).unwrap(), no_browser_opener()).await.unwrap()
}

/// A shell in a database of its own, with three documents in `things`.
async fn shell(name: &str) -> Option<(Connection, Shell, String)> {
    let program = std::env::var("MQLENS_TEST_MONGOSH").ok()?;
    let uri = std::env::var("MQLENS_TEST_MONGO_URI").ok()?;
    let connection = connected(&uri, "normal").await;
    let database = format!("mqlens_shell_{name}");
    let shell = connection.shell(&program, &database).await.unwrap();
    let fill = "db.dropDatabase(); db.things.insertMany([1, 2, 3].map(n => ({ _id: n, n: Long(n) }))); undefined";
    run(&shell, fill).await;
    Some((connection, shell, database))
}

async fn run(shell: &Shell, script: &str) -> (Ran, Vec<String>) {
    let said = Mutex::new(Vec::new());
    let ran = shell.run(script, None, &|line| said.lock().unwrap().push(line)).await.unwrap();
    let mut said = said.into_inner().unwrap();
    // First what runs.
    assert!(said.remove(0).starts_with('>'));
    (ran, said)
}

#[tokio::test]
async fn every_value_is_shown_and_the_documents_of_the_last_come_back() {
    let Some((_connection, shell, database)) = shell("values").await else { return };
    let script = r#"// counts
db.things.countDocuments()
db.things
  .find({}, { n: 1 })   // chained; not two
  .limit(1)
const t = db.things.countDocuments(); t + 1
if (t > 9) {
  print("many; yes")
}
else print("few")
for (let i = 0; i < 2; i++) { print(i) }
function late() { return "it's `7`" }
late();
-1
undefined
db.things.find({ _id: { $gt: 1 } }).sort({ _id: 1 })
// the end
"#;
    let (ran, said) = run(&shell, script).await;
    assert_eq!(said, ["3", "[ { _id: 1, n: Long('1') } ]", "4", "few", "0", "1", "it's `7`", "-1"]);
    let page = ran.page.unwrap();
    assert_eq!(page.documents, [doc! { "_id": 2, "n": 2i64 }, doc! { "_id": 3, "n": 3i64 }]);
    assert_eq!((page.columns, page.more), (vec!["_id".into(), "n".into()], false));
    assert_eq!((ran.database, ran.failed), (database, false));

    // One document and a list of them too, but nothing else.
    let (ran, said) = run(&shell, "db.things.findOne({ _id: 3 })").await;
    assert_eq!((ran.page.unwrap().documents, said.len()), (vec![doc! { "_id": 3, "n": 3i64 }], 0));
    let (ran, _) = run(&shell, "db.things.aggregate([{ $match: { _id: 1 } }]).toArray()").await;
    assert_eq!(ran.page.unwrap().documents.len(), 1);
    let (ran, said) = run(&shell, "db.things.find({ none: 1 })").await;
    assert_eq!((ran.page.unwrap().documents.len(), said.len()), (0, 0));
    let (ran, said) = run(&shell, "[1, 'a']").await;
    assert_eq!((ran.page.is_none(), said), (true, vec!["[ 1, 'a' ]".into()]));
    let (ran, said) = run(&shell, "db.things.insertOne({ _id: 4 })").await;
    assert!(ran.page.is_none() && said.concat().contains("acknowledged: true"), "{said:?}");
    let (ran, said) = run(&shell, "db.missing.findOne()").await;
    assert_eq!((ran.page.is_none(), said), (true, vec!["null".into()]));
    let (ran, said) = run(&shell, "  \n// nothing").await;
    assert!(ran.page.is_none() && !ran.failed && said.is_empty());

    let (ran, _) =
        run(&shell, "db.things.aggregate([{ $limit: 1 }, { $set: { a: { $range: [0, 201] } } }, { $unwind: '$a' }])")
            .await;
    let page = ran.page.unwrap();
    assert_eq!((page.documents.len(), page.more), (200, true));
    run(&shell, "db.dropDatabase()").await;
}

#[tokio::test]
async fn variables_and_the_database_stay_for_the_next_script() {
    let Some((_connection, shell, database)) = shell("stays").await else { return };
    run(&shell, "const kept = 41\nlet other = 1; function add(a) { return a + other }").await;
    assert_eq!(run(&shell, "add(kept)").await.1, ["42"]);

    let (ran, said) = run(&shell, "use admin\ndb.getName()\nshow collections").await;
    assert_eq!(ran.database, "admin");
    assert_eq!(said[..2], ["switched to db admin", "admin"]);
    assert!(said.iter().any(|line| line.starts_with("system.version")), "{said:?}");
    let (_, said) = run(&shell, "`\nuse nothing\n`").await;
    assert_eq!(said, ["", "use nothing", ""]);
    assert_eq!(run(&shell, "db.getName()").await.1, ["admin"]);
    run(&shell, &format!("use {database}\ndb.dropDatabase()")).await;
}

#[tokio::test]
async fn what_goes_wrong_is_said_and_the_shell_goes_on() {
    let Some((_connection, shell, _)) = shell("wrong").await else { return };
    let (ran, said) = run(&shell, "print('before')\nthrow new Error('boom')\nprint('after')").await;
    assert!(ran.failed && ran.page.is_none());
    assert_eq!(said, ["before", "Uncaught Error: boom"]);

    // None of a script that cannot be read runs.
    for script in ["print('before')\nlet x = {;", "print('before')\nif (true) {", "use admin\nlet x = {;"] {
        let (ran, said) = run(&shell, script).await;
        assert!(ran.failed && ran.database.starts_with("mqlens"), "{script}: {said:?}");
        assert!(said.iter().any(|line| line.contains("SyntaxError")), "{script}: {said:?}");
        assert!(said.len() < 12 && !said.concat().contains("Recoverable"), "{script}: {said:?}");
        assert!(!said.contains(&"before".to_string()) && !said.concat().contains("mqlens"), "{script}: {said:?}");
    }
    let (ran, said) = run(&shell, "print('one'); quit(); print('two')").await;
    assert_eq!((ran.failed, said), (false, vec!["one".into()]));

    // What a script leaves broken does not lose its end, and a flood is cut.
    let (_, said) = run(&shell, "for (let i = 0; i < 9000; i++) print(i)").await;
    assert_eq!(said.len(), 2000);
    assert_eq!(said[1999], "7001 more lines are not shown");
    let (_, said) = run(&shell, "print('x'.repeat(300000))").await;
    assert!(said.concat().len() < 70000);
    run(&shell, "process.stdout.write('no line end'); print = () => {}").await;
    let (ran, _) = run(&shell, "db.things.find()").await;
    assert_eq!(ran.page.unwrap().documents.len(), 3);
    run(&shell, "db.dropDatabase()").await;
}

#[tokio::test]
async fn the_statement_at_the_cursor_can_run_alone() {
    let Some((_connection, shell, _)) = shell("one").await else { return };
    let script = "'é😀'; 'b'\n// not this\nshow dbs\n\nif (true)\n  print('in')\n'last'\n\n";
    let cases = [
        (0, "é😀"),
        (script.find("'b'").unwrap(), "b"),
        // What ends right before it, unless something starts there.
        (script.find("; 'b").unwrap(), "é😀"),
        (script.find("\n//").unwrap(), "b"),
        // On a line with nothing to run too.
        (script.find("not").unwrap(), "b"),
        (script.find("dbs").unwrap(), "admin"),
        (script.find("\n\nif").unwrap() + 1, "admin"),
        (script.find("print").unwrap(), "in"),
        (script.len(), "last"),
    ];
    for (at, says) in cases {
        let said = Mutex::new(Vec::new());
        shell.run(script, Some(at), &|line| said.lock().unwrap().push(line)).await.unwrap();
        let said = said.into_inner().unwrap();
        assert!(said[0].starts_with('>'), "{said:?}");
        assert!(said[1].starts_with(says) && (said.len() == 2 || says == "admin"), "{at}: {said:?}");
    }
    let (ran, _) = tokio::join!(shell.run("", Some(0), &|_| {}), async {});
    assert!(!ran.unwrap().failed);
    let said = Mutex::new(Vec::new());
    let script = "1\n\n/* a */ print('x',\n  2)\n3";
    shell.run(script, Some(14), &|line| said.lock().unwrap().push(line)).await.unwrap();
    assert_eq!(said.into_inner().unwrap(), ["> /* a */ print('x', …", "x 2"]);
    // Without the rest, a statement that cannot be read is all there is.
    let ran = shell.run("1\nlet x = {;", Some(5), &|_| {}).await.unwrap();
    assert!(ran.failed);
    run(&shell, "db.dropDatabase()").await;
}

#[tokio::test]
async fn stopping_ends_what_runs() {
    let Some((_connection, shell, _)) = shell("stop").await else { return };
    run(&shell, "db.dropDatabase()").await;
    let said = Mutex::new(Vec::new());
    let say = |line| said.lock().unwrap().push(line);
    let (ran, _) = tokio::join!(shell.run("print(__filename); while (true) sleep(50)", None, &say), async {
        while said.lock().unwrap().len() < 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let file = std::path::PathBuf::from(&said.lock().unwrap()[1]);
        assert!(file.is_file(), "{file:?}");
        shell.stop();
        assert!(!file.exists());
    });
    assert_eq!(ran.unwrap_err(), "The shell was stopped.");
    assert_eq!(shell.run("1", None, &say).await.unwrap_err(), "The shell was stopped.");
}

#[tokio::test]
async fn it_signs_in_and_says_why_it_cannot_start() {
    let Ok(program) = std::env::var("MQLENS_TEST_MONGOSH") else { return };
    let (Ok(plain), Ok(auth)) = (std::env::var("MQLENS_TEST_MONGO_URI"), std::env::var("MQLENS_TEST_AUTH_URI")) else {
        return;
    };
    let connection = connected(&auth, "normal").await;
    let shell = connection.shell(&program, "it's-odd").await.unwrap();
    let who = "db.runCommand({ connectionStatus: 1 }).authInfo.authenticatedUsers[0].user";
    assert_eq!(run(&shell, who).await.1, ["root"]);
    assert_eq!(run(&shell, "1").await.0.database, "it's-odd");

    // Other programs can see what one is started with.
    let args = run(&shell, "process.argv.join(' ')").await.1.concat();
    assert!(args.contains("--nodb") && !args.contains("fixture-password"), "{args}");
    // It has the address the connection was made with, and never shows it.
    let hello = "db.adminCommand({ changeUserPassword: 1 })";
    assert!(!run(&shell, hello).await.1.concat().contains("fixture-password"));

    let error = connection.shell("no-such-program", "shop").await.err().unwrap();
    assert!(error.starts_with("mongosh could not be started: "), "{error}");
    let connection = connected(&plain, "read_only").await;
    let error = connection.shell(&program, "shop").await.err().unwrap();
    assert_eq!(error, READ_ONLY_MSG);
}
