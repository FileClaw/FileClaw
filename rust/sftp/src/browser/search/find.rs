//! A search with the server's own `find`, over the connection already open.
//!
//! The commands go to a plain `/bin/sh` on its input, not on the command line, so the user's
//! login shell never has to read them: those differ in how they quote. Nothing is sent until
//! that shell has answered, since a server may run some other program instead.
use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, ensure};
use futures_util::stream::{FuturesUnordered, StreamExt};
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf, client};
use russh_sftp::client::RawSftpSession;
use russh_sftp::protocol::File;

use super::{
    Found, MAX_FOUND, Report, SYSTEM, SearchEnd, SearchEvent, SearchOutcome, SearchRequest, Stop,
    is_stopped, stopped,
};
use crate::browser::RemotePath;
use crate::files::is_basename;

/// `printf` puts the greeting together, so a program that only repeats the command is not
/// taken for a shell.
const COMMAND: &str = r"printf 'fileclaw-%s\n' shell; exec /bin/sh";
const GREETING: &[u8] = b"fileclaw-shell\n";
/// How long the shell may take to start.
const START: Duration = Duration::from_secs(5);
/// Output before the greeting, such as a login message.
const MAX_NOTICE: usize = 64 * 1024;
/// Records that cannot be paths, which all start with "./": the folder's own entries have been
/// listed, and the search has ended with the status that follows.
const LISTED: &[u8] = b"/listed";
const ENDED: &[u8] = b"/ended ";
/// Longer than any path a server can open.
const MAX_RECORD: usize = 64 * 1024;
/// Requests for the details of matches waiting for the server at once.
const REQUESTS: usize = 64;

pub(super) enum Attempt {
    Done(SearchOutcome),
    /// The server runs no commands for this user.
    NoShell,
    /// The shell has no suitable `find`, or its folders are not the ones SFTP shows.
    Unusable,
}

pub(super) struct Search<'a, H: client::Handler> {
    pub ssh: &'a client::Handle<H>,
    pub sftp: &'a Arc<RawSftpSession>,
    pub request: &'a SearchRequest,
    pub folder: &'a RemotePath,
    pub skip_system: bool,
    pub report: Report<'a>,
}

impl<H: client::Handler> Search<'_, H> {
    /// `listed` is the folder as SFTP shows it.
    pub(super) async fn run(&self, listed: &[File], stop: &mut Stop) -> Result<Attempt> {
        let opened = tokio::time::timeout(START, self.ssh.channel_open_session()).await;
        // A server may allow only so many channels, and have one free the next time.
        let Ok(Ok(channel)) = opened else {
            return Ok(Attempt::Unusable);
        };
        let (mut output, input) = channel.split();
        let greeted = tokio::select! {
            greeted = tokio::time::timeout(START, greet(&mut output, &input)) => {
                matches!(greeted, Ok(Ok(())))
            }
            () = stopped(stop) => false,
        };
        let attempt = if greeted {
            self.search(&mut output, &input, listed, stop).await
        } else if is_stopped(stop) {
            Ok(Attempt::Unusable)
        } else {
            Ok(Attempt::NoShell)
        };
        // Ending its input also ends a search that is still running. Its output is read until
        // the server closes the channel: unread, it would hold up the connection. russh passes
        // on nothing more once this side has closed, not even that the server has too, so this
        // side closes first only if the server takes too long.
        let closed = tokio::spawn(async move {
            let ended = async {
                let _ = input.eof().await;
                while output.wait().await.is_some() {}
            };
            if tokio::time::timeout(START, ended).await.is_err() {
                let _ = input.close().await;
            }
        });
        if !is_stopped(stop) {
            // The server may allow no other channel before this one is gone.
            let _ = closed.await;
        }
        attempt
    }

    async fn search(
        &self,
        channel: &mut ChannelReadHalf,
        input: &ChannelWriteHalf<client::Msg>,
        listed: &[File],
        stop: &mut Stop,
    ) -> Result<Attempt> {
        let expression = expression(self.request, self.skip_system);
        input
            .data_bytes(script(self.folder.as_bytes(), &expression))
            .await?;

        let mut same = false;
        let mut names = BTreeSet::new();
        let (mut output, mut errors) = (Records::new(0), Records::new(b'\n'));
        let mut status = None;
        let mut open = true;
        // There are more matches than the search gives.
        let mut plenty = false;
        let mut matches = VecDeque::new();
        let mut details = FuturesUnordered::new();
        let (mut found, mut unreadable) = (0, 0);
        let end = loop {
            while details.len() < REQUESTS
                && let Some(path) = matches.pop_front()
            {
                let request = self.sftp.lstat::<RemotePath>(RemotePath::clone(&path));
                details.push(async move { (path, request.await) });
            }
            if details.is_empty() && plenty {
                break SearchEnd::Limit;
            }
            if details.is_empty() && !open {
                break match status {
                    // 1 is for folders it could not read.
                    Some(0 | 1) => SearchEnd::Complete,
                    _ => SearchEnd::Interrupted,
                };
            }
            tokio::select! {
                () = stopped(stop) => break SearchEnd::Stopped,
                // An entry that is gone by now is no match any more.
                Some((path, result)) = details.next(), if !details.is_empty() => {
                    if let Ok(result) = result {
                        if found == MAX_FOUND {
                            break SearchEnd::Limit;
                        }
                        found += 1;
                        (self.report)(SearchEvent::Found(Found::new(path, &result.attrs)));
                    }
                }
                // Read at once, whatever waits: the connection stops at a channel with too much
                // unread output, and the answers about the matches come over it as well.
                message = channel.wait(), if open => match message {
                    Some(ChannelMsg::Data { .. }) if plenty => {}
                    Some(ChannelMsg::Data { data }) => {
                        let Ok(records) = output.split(&data) else {
                            // Starting over would give the same matches again.
                            if same {
                                break SearchEnd::Interrupted;
                            }
                            return Ok(Attempt::Unusable);
                        };
                        for record in records {
                            if let Some(ended) = record.strip_prefix(ENDED) {
                                status = std::str::from_utf8(ended).ok().and_then(|s| s.parse().ok());
                            } else if record == LISTED {
                                if !is_listing(&names, listed) {
                                    return Ok(Attempt::Unusable);
                                }
                                same = true;
                                (self.report)(SearchEvent::Command(format!(
                                    "cd {} && find . {expression}",
                                    String::from_utf8_lossy(&quote(self.folder.as_bytes()))
                                )));
                            } else if !same {
                                names.insert(record);
                            } else if let Some(path) = self.matching(&record) {
                                matches.push_back(path);
                            }
                        }
                        if found + details.len() + matches.len() > MAX_FOUND {
                            plenty = true;
                            // This fails only without a connection, which ends the search too.
                            let _ = input.eof().await;
                        }
                    }
                    Some(ChannelMsg::ExtendedData { data, .. }) => {
                        // A line too long to be about a folder only fails to count.
                        let lines = errors.split(&data).unwrap_or_default();
                        unreadable += lines.iter().filter(|line| is_failure(line)).count();
                    }
                    Some(ChannelMsg::Eof | ChannelMsg::Close) | None => {
                        if !same {
                            return Ok(Attempt::Unusable);
                        }
                        open = false;
                    }
                    Some(_) => {}
                },
            }
        };
        Ok(Attempt::Done(SearchOutcome {
            end,
            unreadable,
            skipped_system: self.skip_system,
        }))
    }

    /// The full path of a match, from a record such as `./folder/name`.
    fn matching(&self, record: &[u8]) -> Option<RemotePath> {
        let relative = record.strip_prefix(b"./")?;
        let name = relative.rsplit(|byte| *byte == b'/').next()?;
        // `find` chose by the kind already.
        let wanted = self
            .request
            .wants(name, self.request.folders && !self.request.files);
        (wanted && relative.split(|byte| *byte == b'/').all(is_basename))
            .then(|| self.folder.join(relative))
    }
}

/// Waits for the shell to answer.
async fn greet(channel: &mut ChannelReadHalf, input: &ChannelWriteHalf<client::Msg>) -> Result<()> {
    input.exec(true, COMMAND).await?;
    let mut output = Vec::new();
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Data { data }) => {
                output.extend_from_slice(&data);
                if output.ends_with(GREETING) {
                    return Ok(());
                }
                ensure!(output.len() <= MAX_NOTICE, "The server sent no greeting");
            }
            Some(ChannelMsg::ExtendedData { .. } | ChannelMsg::Success) => {}
            Some(ChannelMsg::WindowAdjusted { .. }) => {}
            _ => anyhow::bail!("The server does not run commands"),
        }
    }
}

/// Whether the shell found the entries that SFTP shows. An SFTP server can give a user other
/// folders under the same names, as network drives do.
fn is_listing(names: &BTreeSet<Vec<u8>>, listed: &[File]) -> bool {
    names.len() == listed.len()
        && listed
            .iter()
            .all(|entry| names.contains([b"./", entry.filename.as_bytes()].concat().as_slice()))
}

/// Whether a line of errors is about a folder `find` could not read. One removed during the
/// search is not.
fn is_failure(line: &[u8]) -> bool {
    let line = String::from_utf8_lossy(line);
    line.contains("find: ") && !line.contains("No such file")
}

/// `text` as one word for a POSIX shell.
fn quote(text: &[u8]) -> Vec<u8> {
    let mut word = vec![b'\''];
    for &byte in text {
        match byte {
            b'\'' => word.extend_from_slice(br"'\''"),
            byte => word.push(byte),
        }
    }
    word.push(b'\'');
    word
}

/// What `find .` is told to look for.
fn expression(request: &SearchRequest, skip_system: bool) -> String {
    let mut expression = String::new();
    if !request.hidden {
        // Not ".", the folder searched.
        expression.push_str("-name '.?*' -prune -o ");
    }
    if skip_system {
        let paths = SYSTEM.map(|name| format!("-path ./{}", String::from_utf8_lossy(name)));
        expression.push_str(&format!(r"\( {} \) -prune -o ", paths.join(" -o ")));
    }
    expression.push_str("! -name . ");
    match (request.files, request.folders) {
        (true, false) => expression.push_str("! -type d "),
        (false, true) => expression.push_str("-type d "),
        _ => {}
    }
    let pattern = quote(request.pattern.as_bytes());
    expression.push_str(&format!(
        "-iname {} -print0",
        String::from_utf8_lossy(&pattern)
    ));
    expression
}

/// The commands for the shell. The first `find` lists the folder itself with every test the
/// search may use, so one that lacks a test, or leaves out hidden names, is found out before
/// the search. The braces make the shell read everything before it runs anything.
///
/// Closing the shell's input ends the search: a `find` without matches writes nothing, so it
/// would not notice that nobody listens any more.
fn script(folder: &[u8], expression: &str) -> Vec<u8> {
    let mut script = b"{\ncd -- ".to_vec();
    script.extend(quote(folder));
    script.extend_from_slice(
        format!(
            r#" || exit
LC_ALL=C
export LC_ALL
find . ! -name . -prune \( -iname '*' -o -type d -o -path . \) -print0 || exit
printf '/listed\0'
exec 3<&0
find . {expression} </dev/null 3<&- &
search=$!
{{ cat <&3; kill "$search"; }} >/dev/null 2>&1 &
watch=$!
exec 3<&-
wait "$search"
status=$?
kill "$watch"
printf '/ended %s\0' "$status"
exit
}}
"#
        )
        .as_bytes(),
    );
    script
}

/// Splits output into records that end with one byte each.
struct Records {
    end: u8,
    rest: Vec<u8>,
}

impl Records {
    fn new(end: u8) -> Self {
        Self {
            end,
            rest: Vec::new(),
        }
    }

    /// The records that `data` completes.
    fn split(&mut self, data: &[u8]) -> Result<Vec<Vec<u8>>> {
        let mut parts = data.split(|byte| *byte == self.end);
        self.rest
            .extend_from_slice(parts.next().unwrap_or_default());
        let mut records = Vec::new();
        for part in parts {
            records.push(std::mem::replace(&mut self.rest, part.to_vec()));
        }
        if self.rest.len() > MAX_RECORD {
            self.rest.clear();
            anyhow::bail!("The server's find sent an endless name");
        }
        Ok(records)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;
    use std::process::{Command, Stdio};

    fn request(pattern: &str) -> SearchRequest {
        SearchRequest {
            folder: RemotePath::from("/"),
            wanted: Box::new(|_| true),
            pattern: pattern.into(),
            files: true,
            folders: true,
            hidden: false,
            use_find: true,
        }
    }

    /// Runs the script for `folder` in this computer's shell. The records of the listing, of
    /// the search, and the status.
    fn run(folder: &[u8], request: &SearchRequest, skip_system: bool) -> [Vec<String>; 3] {
        let mut shell = Command::new("/bin/sh")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let script = script(folder, &expression(request, skip_system));
        let mut input = shell.stdin.take().unwrap();
        input.write_all(&script).unwrap();
        // The input stays open until the search has ended, as over SSH.
        let output = shell.wait_with_output().unwrap();
        drop(input);
        let mut parts = [Vec::new(), Vec::new(), Vec::new()];
        let mut part = 0;
        for record in Records::new(0).split(&output.stdout).unwrap() {
            if record == LISTED {
                part = 1;
            } else if let Some(status) = record.strip_prefix(ENDED) {
                parts[2].push(String::from_utf8_lossy(status).into_owned());
            } else {
                parts[part].push(String::from_utf8_lossy(&record).into_owned());
            }
        }
        parts[0].sort();
        parts[1].sort();
        parts
    }

    fn tree() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let at = |name: &str| root.path().join(name);
        for folder in ["it's $(here)\n", ".hidden", "proc", "reports"] {
            std::fs::create_dir(at(folder)).unwrap();
            std::fs::write(at(folder).join("Report 1.TXT"), "").unwrap();
        }
        std::fs::write(at(".report.txt"), "").unwrap();
        symlink("reports", at("report-link")).unwrap();
        root
    }

    #[test]
    fn the_shell_finds_names_of_every_kind() {
        let root = tree();
        let folder = root.path().as_os_str().as_bytes();
        let mut request = request("*report*");
        let [listed, found, status] = run(folder, &request, true);
        assert_eq!(
            listed,
            [
                "./.hidden",
                "./.report.txt",
                "./it's $(here)\n",
                "./proc",
                "./report-link",
                "./reports"
            ]
        );
        let inside = "./it's $(here)\n/Report 1.TXT";
        assert_eq!(
            found,
            [
                inside,
                "./report-link",
                "./reports",
                "./reports/Report 1.TXT"
            ]
        );
        assert_eq!(status, ["0"]);

        request.hidden = true;
        let [_, found, _] = run(folder, &request, false);
        assert_eq!(found.len(), 7, "{found:?}");
        request.folders = false;
        let [_, found, _] = run(folder, &request, false);
        assert_eq!(found.len(), 6, "{found:?}");
        (request.files, request.folders) = (false, true);
        assert_eq!(run(folder, &request, false)[1], ["./reports"]);
        request.pattern = "Report 1*".into();
        assert!(run(folder, &request, false)[1].is_empty());
        (request.files, request.folders) = (true, false);
        assert_eq!(run(folder, &request, false)[1].len(), 4);

        // A folder with a name like this is searched, not run.
        let folder = root.path().join("it's $(here)\n");
        assert_eq!(
            run(folder.as_os_str().as_bytes(), &request, false)[1],
            ["./Report 1.TXT"]
        );
        // A hidden folder is searched when it is the one asked for.
        request.hidden = false;
        let folder = root.path().join(".hidden");
        assert_eq!(
            run(folder.as_os_str().as_bytes(), &request, false)[1],
            ["./Report 1.TXT"]
        );
    }

    #[test]
    fn a_folder_the_shell_cannot_enter_is_not_searched() {
        let missing = OsStr::new("/no such folder").as_bytes();
        let [listed, found, status] = run(missing, &request("*"), false);
        assert!(listed.is_empty() && found.is_empty() && status.is_empty());
    }

    #[test]
    fn records_continue_across_reads() {
        let mut records = Records::new(0);
        assert!(records.split(b"./a").unwrap().is_empty());
        assert_eq!(
            records.split(b"b\0./c\0./").unwrap(),
            [&b"./ab"[..], b"./c"]
        );
        assert_eq!(records.split(b"d\0").unwrap(), [b"./d"]);
        assert!(records.split(&[b'x'; MAX_RECORD + 1]).is_err());
    }
}
