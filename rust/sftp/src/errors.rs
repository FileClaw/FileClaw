//! Present SFTP failures without changing the typed errors used for recovery.
use std::time::Duration;

use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{Status, StatusCode};

use crate::trace::{Level, Trace};
use crate::transfer::TransferIssue;

fn status_message(status: &Status) -> String {
    let code = status.status_code;
    let message = status.error_message.trim();
    let label = code.to_string();
    let detail = !message.is_empty() && !message.trim_end_matches('.').eq_ignore_ascii_case(&label);
    match code {
        StatusCode::Failure if detail => message.to_owned(),
        StatusCode::Failure => "The server gave no reason".into(),
        StatusCode::BadMessage if !detail => "The server reported an invalid SFTP message".into(),
        StatusCode::OpUnsupported if !detail => "The server does not support this operation".into(),
        StatusCode::Eof if !detail => "Unexpected end of file".into(),
        _ if detail => format!("{label} ({message})"),
        _ => label,
    }
}

pub(crate) fn client_message(error: &SftpError) -> String {
    match error {
        SftpError::Status(status) => status_message(status),
        SftpError::Timeout => "The server stopped answering".into(),
        _ => error.to_string(),
    }
}

// Async file reads and writes can wrap the client error in an I/O error.
fn client_error<'a>(cause: &'a (dyn std::error::Error + 'static)) -> Option<&'a SftpError> {
    cause.downcast_ref().or_else(|| {
        cause
            .downcast_ref::<std::io::Error>()?
            .get_ref()?
            .downcast_ref()
    })
}

/// The proxy works, but could not reach the server.
#[derive(Debug)]
pub(crate) struct Unreachable(pub(crate) String);

impl std::fmt::Display for Unreachable {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(&self.0)
    }
}

impl std::error::Error for Unreachable {}

/// Whether connecting failed on the way to the server, so that the same attempt may work
/// later. Anything else, such as a refused login, needs an answer from the user, and trying
/// it over and over could get this computer blocked.
pub fn may_connect_later(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.is::<std::io::Error>()
            || cause.is::<tokio::time::error::Elapsed>()
            || cause.is::<Unreachable>()
            || matches!(
                cause.downcast_ref(),
                Some(SftpError::Timeout | SftpError::IO(_))
            )
            || matches!(
                cause.downcast_ref(),
                Some(
                    russh::Error::IO(_)
                        | russh::Error::Disconnect
                        | russh::Error::HUP
                        | russh::Error::ConnectionTimeout
                        | russh::Error::KeepaliveTimeout
                        | russh::Error::InactivityTimeout
                        | russh::Error::SendError
                        | russh::Error::RecvError
                        | russh::Error::Elapsed(_)
                        | russh::Error::ChannelOpenFailure(_)
                )
            )
    })
}

/// How long to wait for the replies that tidy up after a server stopped answering.
const TIDY_LIMIT: Duration = Duration::from_secs(5);

/// Whether the server left a request unanswered for as long as it was allowed to.
pub(crate) fn no_reply(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| matches!(client_error(cause), Some(SftpError::Timeout)))
}

/// Send a request that tidies up a transfer. If the server has stopped answering, as told
/// by [`no_reply`], it still gets the request, but not another long wait for its reply.
pub(crate) async fn tidy<T, E: From<SftpError>>(
    stopped: bool,
    request: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    if !stopped {
        return request.await;
    }
    tokio::time::timeout(TIDY_LIMIT, request)
        .await
        .unwrap_or_else(|_| Err(SftpError::Timeout.into()))
}

// Keep the OS explanation, without the numeric errno in the normal log.
fn cause_message(cause: &(dyn std::error::Error + 'static)) -> String {
    if let Some(client) = client_error(cause) {
        return client_message(client);
    }
    let mut message = cause.to_string();
    if (cause.is::<std::io::Error>() || cause.is::<rustix::io::Errno>())
        && let Some((text, _)) = message.rsplit_once(" (os error ")
    {
        message.truncate(text.len());
    }
    message
}

/// Preserve operation context and user-facing causes. Timed operations already
/// explain which step timed out, so omit Tokio's duplicate "deadline has elapsed".
pub fn error_message(error: &anyhow::Error) -> String {
    let mut chain = error.chain();
    let mut message = cause_message(chain.next().expect("anyhow errors have a cause"));
    for cause in chain {
        if !cause.is::<tokio::time::error::Elapsed>() {
            message.push_str(": ");
            message.push_str(&cause_message(cause));
        }
    }
    message
}

pub(crate) fn trace_status(trace: &Trace, error: &anyhow::Error) {
    if !trace.enabled(Level::Debug) {
        return;
    }
    let cause = match error.downcast_ref::<TransferIssue>() {
        Some(TransferIssue::PublicationUncertain { cause, .. }) => Some(cause),
        _ => error.chain().find_map(client_error),
    };
    if let Some(SftpError::Status(status)) = cause {
        trace.log(Level::Debug, "Response:", || {
            let code = status.status_code;
            let name = match code {
                StatusCode::Ok => "OK",
                StatusCode::Eof => "EOF",
                StatusCode::NoSuchFile => "NO_SUCH_FILE",
                StatusCode::PermissionDenied => "PERMISSION_DENIED",
                StatusCode::Failure => "FAILURE",
                StatusCode::BadMessage => "BAD_MESSAGE",
                StatusCode::NoConnection => "NO_CONNECTION",
                StatusCode::ConnectionLost => "CONNECTION_LOST",
                StatusCode::OpUnsupported => "OP_UNSUPPORTED",
            };
            format!(
                "SSH_FX_{name} ({}), request {}: {:?}",
                code as u32, status.id, status.error_message
            )
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(code: StatusCode, message: &str) -> anyhow::Error {
        SftpError::Status(Status {
            id: 17,
            status_code: code,
            error_message: message.into(),
            language_tag: String::new(),
        })
        .into()
    }

    #[test]
    fn only_trouble_on_the_way_to_the_server_is_worth_another_attempt() {
        use anyhow::{Context, anyhow};
        let refused = || std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
        let later: [anyhow::Error; 4] = [
            anyhow::Error::from(refused()).context("Could not connect to nas:22"),
            russh::Error::IO(refused()).into(),
            Err::<(), _>(russh::Error::Disconnect)
                .context("Connecting to the SSH proxy")
                .unwrap_err(),
            anyhow::Error::from(Unreachable("The proxy refused the connection".into()))
                .context("Connecting"),
        ];
        for error in later {
            assert!(may_connect_later(&error), "{error:#}");
        }
        let never = [
            anyhow!("Authentication failed for \"user\""),
            russh::Error::UnknownKey.into(),
            russh::Error::NotAuthenticated.into(),
            failure(StatusCode::PermissionDenied, "Permission denied"),
        ];
        for error in never {
            assert!(!may_connect_later(&error), "{error:#}");
        }
    }

    #[test]
    fn explains_generic_responses_and_keeps_specific_reasons() {
        for (code, message, expected) in [
            (StatusCode::Failure, "Failure", "The server gave no reason"),
            (StatusCode::Failure, "", "The server gave no reason"),
            (
                StatusCode::Failure,
                "Directory not empty",
                "Directory not empty",
            ),
            (
                StatusCode::BadMessage,
                "Bad message",
                "The server reported an invalid SFTP message",
            ),
            (
                StatusCode::PermissionDenied,
                " permission DENIED. ",
                "Permission denied",
            ),
            (
                StatusCode::PermissionDenied,
                "Quota exceeded",
                "Permission denied (Quota exceeded)",
            ),
        ] {
            let error = failure(code, message).context("Operation");
            assert_eq!(error_message(&error), format!("Operation: {expected}"));
            assert!(error.is::<SftpError>());
        }
        let client = failure(StatusCode::Failure, "Failure")
            .downcast::<SftpError>()
            .unwrap();
        let wrapped = anyhow::Error::new(std::io::Error::from(client)).context("Writing");
        assert_eq!(
            error_message(&wrapped),
            "Writing: The server gave no reason"
        );
        let refused = anyhow::Error::new(std::io::Error::from_raw_os_error(
            rustix::io::Errno::CONNREFUSED.raw_os_error(),
        ))
        .context("Could not connect to localhost:22");
        assert_eq!(
            error_message(&refused),
            "Could not connect to localhost:22: Connection refused"
        );
        let error = anyhow::anyhow!("Disconnected").context("Reading");
        assert_eq!(error_message(&error), "Reading: Disconnected");
    }

    #[tokio::test]
    async fn only_debug_reports_protocol_details() {
        let (send, recv) = std::sync::mpsc::channel();
        let trace = Trace::new(move |level, label, text| send.send((level, label, text)).unwrap());
        for level in 0..=4 {
            trace.set_level(level);
            let error = failure(StatusCode::Failure, "Failure").context("Could not create folder");
            let result = trace.scope(async { Err::<(), _>(error) }).await;
            assert_eq!(
                error_message(&result.unwrap_err()),
                "Could not create folder: The server gave no reason"
            );
            if level == 4 {
                assert_eq!(
                    recv.try_recv().unwrap(),
                    (
                        Level::Debug,
                        "Response:",
                        r#"SSH_FX_FAILURE (4), request 17: "Failure""#.into()
                    )
                );
            }
            assert!(recv.try_recv().is_err());
        }
    }
}
