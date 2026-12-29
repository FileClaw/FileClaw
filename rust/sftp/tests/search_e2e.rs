//! Remote search against a real OpenSSH server. Start one with `bash tools/sftp-fixture.sh`,
//! which runs no commands, or `bash tools/sftp-fixture.sh 40222 --with-shell`, which does, and
//! run with the printed values:
//!   SFTP_FIXTURE_DIR=… SFTP_FIXTURE_PORT=… SFTP_FIXTURE_USER=… [SFTP_FIXTURE_SHELL=1] \
//!     cargo test -p fileclaw-sftp --test search_e2e -- --ignored

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use fileclaw_sftp::browser::{
    Authentication, BrowserSession, DialOptions, Endpoint, KeyPreferences, MAX_FOUND, Prompt,
    RemotePath, SearchEnd, SearchEvent, SearchOutcome, SearchRequest, TrustDecision,
};
use fileclaw_sftp::files::EntryKind;
use tokio::sync::watch;

async fn session() -> Result<BrowserSession> {
    let endpoint = Endpoint::parse(
        "127.0.0.1",
        &std::env::var("SFTP_FIXTURE_USER")?,
        &std::env::var("SFTP_FIXTURE_PORT")?,
    )?;
    let key = Path::new(&std::env::var("SFTP_FIXTURE_DIR")?).join("client_key");
    let trust = tempfile::tempdir()?;
    let (prompts, mut answers) = tokio::sync::mpsc::unbounded_channel();
    let connection = BrowserSession::connect_with_keys(
        endpoint,
        Authentication::KeyFile(key),
        trust.path().to_owned(),
        prompts,
        DialOptions::default(),
        KeyPreferences::default(),
    );
    tokio::pin!(connection);
    loop {
        tokio::select! {
            result = &mut connection => return result,
            Some(prompt) = answers.recv() => {
                if let Prompt::HostKey { answer, .. } = prompt {
                    let _ = answer.send(TrustDecision::Once);
                }
            }
        }
    }
}

fn has_shell() -> bool {
    std::env::var_os("SFTP_FIXTURE_SHELL").is_some()
}

fn request(folder: &Path, use_find: bool) -> SearchRequest {
    SearchRequest {
        folder: RemotePath::from(folder.to_str().unwrap()),
        wanted: Box::new(|name| name.to_lowercase().contains("größe")),
        pattern: "*gr*e*".into(),
        files: true,
        folders: true,
        hidden: false,
        use_find,
    }
}

/// Path, kind, size and time of a match.
type Row = (String, &'static str, Option<u64>, Option<i64>);

struct Done {
    outcome: SearchOutcome,
    found: Vec<Row>,
    command: Option<String>,
    over_sftp: bool,
}

async fn search(session: &BrowserSession, request: &SearchRequest) -> Result<Done> {
    let (_stop, stopped) = watch::channel(false);
    let (found, command) = (Mutex::new(Vec::new()), Mutex::new(None));
    let over_sftp = AtomicBool::new(false);
    let outcome = session
        .search(request, stopped, &|event| match event {
            SearchEvent::Found(entry) => {
                let kind = match entry.kind {
                    EntryKind::Directory => "folder",
                    EntryKind::File => "file",
                    EntryKind::Link => "link",
                    EntryKind::Other => "other",
                };
                let row = (entry.path.to_string(), kind, entry.size, entry.modified);
                found.lock().unwrap().push(row);
            }
            SearchEvent::Command(text) => *command.lock().unwrap() = Some(text),
            SearchEvent::OverSftp => over_sftp.store(true, Ordering::Relaxed),
            SearchEvent::Folders(_) => {}
        })
        .await?;
    let mut found = found.into_inner().unwrap();
    found.sort();
    Ok(Done {
        outcome,
        found,
        command: command.into_inner().unwrap(),
        over_sftp: over_sftp.into_inner(),
    })
}

/// The fixture allows two channels, and the one of the search before may still be closing.
async fn search_with_find(session: &BrowserSession, request: &SearchRequest) -> Result<Done> {
    for _ in 0..40 {
        let done = search(session, request).await?;
        if done.command.is_some() == has_shell() {
            return Ok(done);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    search(session, request).await
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn both_ways_of_searching_find_the_same_entries() -> Result<()> {
    let remote = Path::new(&std::env::var("SFTP_FIXTURE_DIR")?).join("remote");
    let root = tempfile::tempdir_in(remote)?;
    let at = |name: &str| root.path().join(name);
    std::fs::create_dir_all(at("it's a\nfolder/Größe"))?;
    std::fs::create_dir_all(at(".hidden"))?;
    for file in [
        "it's a\nfolder/Größe/die GRÖßE.txt",
        "grüne",
        ".hidden/größe",
        "größe [1]",
    ] {
        std::fs::write(at(file), "12345")?;
    }
    std::os::unix::fs::symlink("..", at("Größe link"))?;
    // Closed to everyone but root, who runs no tests.
    std::fs::create_dir(at("closed"))?;
    let set_mode = |mode| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(at("closed"), std::fs::Permissions::from_mode(mode))
    };
    set_mode(0o000)?;

    let session = session().await?;
    let walked = search(&session, &request(root.path(), false)).await?;
    let helped = search_with_find(&session, &request(root.path(), true)).await?;
    // Again, now that a server without a shell is known to have none.
    let started = Instant::now();
    let again = search(&session, &request(root.path(), true)).await?;
    ensure!(started.elapsed() < Duration::from_secs(2));
    set_mode(0o700)?;

    let kinds: Vec<_> = walked.found.iter().map(|row| (row.1, row.2)).collect();
    assert_eq!(
        kinds,
        [
            ("link", None),
            ("file", Some(5)),
            ("folder", None),
            ("file", Some(5))
        ],
        "{:?}",
        walked.found
    );
    assert_eq!(walked.found, helped.found);
    assert_eq!(walked.found, again.found);
    for done in [&walked, &helped, &again] {
        assert_eq!(done.outcome.end, SearchEnd::Complete);
        assert_eq!(done.outcome.unreadable, 1);
        assert_eq!(done.over_sftp, done.command.is_none());
    }
    assert!(walked.command.is_none());
    assert_eq!(
        helped.command.is_some(),
        has_shell(),
        "{:?}",
        helped.command
    );

    // A folder that cannot be read is an error, not a search without matches.
    for use_find in [true, false] {
        let missing = request(&at("missing"), use_find);
        assert!(search(&session, &missing).await.is_err());
    }
    Ok(())
}

/// The server lists names much faster than the client asks for their sizes. What waits must not
/// hold up the connection, which carries those answers too.
#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh"]
async fn far_too_many_matches_end_at_the_limit() -> Result<()> {
    let remote = Path::new(&std::env::var("SFTP_FIXTURE_DIR")?).join("remote");
    let root = tempfile::tempdir_in(remote)?;
    // Many small folders, so that the names come in many small pieces.
    for folder in 0..8 * MAX_FOUND / 20 {
        let folder = root.path().join(folder.to_string());
        std::fs::create_dir(&folder)?;
        for file in 0..20 {
            std::fs::File::create(folder.join(format!("größe {file}")))?;
        }
    }
    let session = session().await?;
    for use_find in [true, false] {
        let request = request(root.path(), use_find);
        let search = search(&session, &request);
        let done = tokio::time::timeout(Duration::from_secs(20), search).await??;
        assert_eq!(done.outcome.end, SearchEnd::Limit);
        assert_eq!(done.found.len(), MAX_FOUND);
        assert_eq!(done.command.is_some(), use_find && has_shell());
    }
    Ok(())
}

/// Other processes whose arguments contain `text`.
fn running(text: &str) -> usize {
    let own = std::process::id().to_string();
    std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let arguments = std::fs::read(entry.path().join("cmdline")).ok()?;
            let named = String::from_utf8_lossy(&arguments).contains(text);
            (named && entry.file_name().to_str() != Some(&own)).then_some(())
        })
        .count()
}

#[tokio::test]
#[ignore = "needs tools/sftp-fixture.sh --with-shell"]
async fn stopping_ends_the_servers_find() -> Result<()> {
    if !has_shell() {
        return Ok(());
    }
    let session = session().await?;
    // A large folder, for a name that nothing has.
    let mut slow = request(Path::new("/usr"), true);
    slow.pattern = format!("*no-such-name-{}*", std::process::id());
    let (stop, stopped) = watch::channel(false);
    let report = |event| {
        if matches!(event, SearchEvent::Command(_)) {
            stop.send_replace(true);
        }
    };
    let outcome = session.search(&slow, stopped, &report).await?;
    ensure!(outcome.end == SearchEnd::Stopped, "{outcome:?}");
    // Every search frees its channel, the stopped one as soon as its `find` has ended: the
    // fixture allows only two at a time.
    let home = std::env::var("SFTP_FIXTURE_DIR")?;
    for _ in 0..3 {
        let done = search_with_find(&session, &request(Path::new(&home), true)).await?;
        assert!(done.command.is_some());
    }
    assert_eq!(running(&slow.pattern), 0);
    Ok(())
}
