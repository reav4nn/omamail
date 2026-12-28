pub use self::rfc3501::*;
pub use self::rfc5464::*;

mod rfc3501;
mod rfc4551;
mod rfc5464;

use crate::types::{MailboxDatum, Response, ResponseCode, Status};

/// Parses one response. A remark of the server without anything `imap` needs,
/// such as `* NO [ALERT] Mailbox is at 95% of quota` or `* OK Searched 34%`,
/// may come at any time (RFC 3501, 7.1), but `imap` 2.4 fails or panics on
/// it; it gets an empty list of flags instead, which `imap` skips.
pub fn parse_response(msg: &[u8]) -> ParseResult {
    let (rest, response) = rfc3501::parse_response(msg)?;
    Ok((rest, match response {
        Response::Data {
            status: Status::Ok,
            code: Some(ResponseCode::UidValidity(_) | ResponseCode::UidNext(_) | ResponseCode::Unseen(_) | ResponseCode::PermanentFlags(_)),
            ..
        } => response,
        Response::Data { .. } => Response::MailboxData(MailboxDatum::Flags(vec![])),
        other => other,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remarks_are_skipped_and_what_select_needs_is_kept() {
        for remark in ["* NO [ALERT] Mailbox is at 95% of quota", "* OK Searched 34% of the mailbox, ETA 0:15", "* BAD odd", "* BYE", "* BYE later"] {
            let line = format!("{}\r\n", remark);
            match parse_response(line.as_bytes()) {
                Ok((b"", Response::MailboxData(MailboxDatum::Flags(flags)))) => assert!(flags.is_empty()),
                Err(_) if remark == "* BYE" => {} // not a whole response
                other => panic!("{}: {:?}", remark, other),
            }
        }
        match parse_response(b"* OK [UIDNEXT 5] next\r\n") {
            Ok((b"", Response::Data { status: Status::Ok, code: Some(ResponseCode::UidNext(5)), .. })) => {}
            other => panic!("{:?}", other),
        }
        match parse_response(b"a1 NO [ALERT] no\r\n") {
            Ok((b"", Response::Done { status: Status::No, .. })) => {}
            other => panic!("{:?}", other),
        }
    }
}
