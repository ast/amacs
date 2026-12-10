//! Sending a message: SMTP, as much of it as handing one message to a
//! server takes (RFC 5321), with TLS begun on the connection (RFC 3207)
//! and a login with a name and a password (RFC 4954, PLAIN).
//!
//! The connection is made for the message and closed after it. Its TLS is
//! that of the account, with the same certificate believed as for IMAP.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufStream};

use crate::connect::{Stream, Tls};
use crate::protocol::{Security, ServerParams};

/// What a server answered: its number and its lines.
struct Reply {
    code: u16,
    lines: Vec<String>,
}

impl Reply {
    fn text(&self) -> String {
        self.lines.join(" ")
    }
}

struct Connection {
    stream: BufStream<Stream>,
    host: String,
}

impl Connection {
    /// Reads an answer, which is one or more lines with the same number,
    /// the last with a space after it.
    async fn reply(&mut self) -> Result<Reply, String> {
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            let read = self.stream.read_line(&mut line).await.map_err(|error| {
                format!("The mail server {} did not answer: {error}.", self.host)
            })?;
            let line = line.trim_end();
            let code = line.get(..3).and_then(|code| code.parse::<u16>().ok());
            let (Some(code), true) = (code, read > 0) else {
                return Err(format!(
                    "The mail server {} closed the connection or said what is no answer.",
                    self.host
                ));
            };
            lines.push(line.get(4..).unwrap_or("").to_owned());
            if line.as_bytes().get(3) != Some(&b'-') {
                return Ok(Reply { code, lines });
            }
        }
    }

    /// Sends a command and reads the answer to it, which must have the
    /// number that is expected. `what` says what was being done, for the
    /// sentence when it has another.
    async fn command(&mut self, line: &str, expected: u16, what: &str) -> Result<Reply, String> {
        let failed =
            |error: std::io::Error| format!("The mail server did not take what was sent: {error}.");
        self.stream
            .write_all(format!("{line}\r\n").as_bytes())
            .await
            .map_err(failed)?;
        self.stream.flush().await.map_err(failed)?;
        let reply = self.reply().await?;
        if reply.code == expected {
            Ok(reply)
        } else {
            Err(format!(
                "The mail server {} did not {what}: {} {}",
                self.host,
                reply.code,
                reply.text()
            ))
        }
    }

    async fn hello(&mut self) -> Result<Reply, String> {
        // The name that the rules ask for is given as the address of this
        // computer on itself: which computer this is, is not the server's
        // to know.
        self.command("EHLO [127.0.0.1]", 250, "greet").await
    }
}

/// The lines of a message as DATA sends them: each ends in CR LF, and one
/// that starts with a dot gets another before it.
fn data_lines(message: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(message.len() + 64);
    for line in message.split_inclusive(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.first() == Some(&b'.') {
            out.push(b'.');
        }
        out.extend_from_slice(line);
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// Hands a message to a server for those it is to: `from` and `to` are
/// addresses alone. The error is a sentence.
pub async fn send(
    server: &ServerParams,
    tls: &Tls,
    user: &str,
    password: &str,
    from: &str,
    to: &[String],
    message: &[u8],
) -> Result<(), String> {
    let host = server.host.clone();
    let tcp = tokio::net::TcpStream::connect((host.as_str(), server.port))
        .await
        .map_err(|error| {
            format!(
                "The mail server {host}:{} cannot be reached: {error}.",
                server.port
            )
        })?;
    let stream = if server.security == Security::Tls {
        tls.secure(&host, tcp).await?
    } else {
        Stream::Plain(tcp)
    };
    let mut connection = Connection {
        stream: BufStream::new(stream),
        host: host.clone(),
    };
    let greeting = connection.reply().await?;
    if greeting.code != 220 {
        return Err(format!(
            "The mail server {host} does not take mail now: {} {}",
            greeting.code,
            greeting.text()
        ));
    }
    let mut offers = connection.hello().await?;
    if server.security == Security::Starttls {
        if !offers
            .lines
            .iter()
            .any(|line| line.eq_ignore_ascii_case("STARTTLS"))
        {
            return Err(format!(
                "The mail server {host} has no STARTTLS. Nothing was sent."
            ));
        }
        connection.command("STARTTLS", 220, "start TLS").await?;
        let Stream::Plain(tcp) = connection.stream.into_inner() else {
            unreachable!("the connection was made plain");
        };
        connection = Connection {
            stream: BufStream::new(tls.secure(&host, tcp).await?),
            host: host.clone(),
        };
        // What the server offers is asked again: it may be more now.
        offers = connection.hello().await?;
    }
    let plain = offers.lines.iter().any(|line| {
        let mut words = line.split_ascii_whitespace();
        words
            .next()
            .is_some_and(|word| word.eq_ignore_ascii_case("AUTH"))
            && words.any(|word| word.eq_ignore_ascii_case("PLAIN"))
    });
    if !plain {
        return Err(format!(
            "The mail server {host} does not take a name and a password the plain way (AUTH PLAIN). Nothing was sent."
        ));
    }
    let login = BASE64.encode(format!("\0{user}\0{password}"));
    connection
        .command(
            &format!("AUTH PLAIN {login}"),
            235,
            &format!("let {user} in"),
        )
        .await?;
    connection
        .command(
            &format!("MAIL FROM:<{from}>"),
            250,
            &format!("take mail from {from}"),
        )
        .await?;
    for address in to {
        let reply = connection
            .command(
                &format!("RCPT TO:<{address}>"),
                250,
                &format!("take mail to {address}"),
            )
            .await;
        // 251 is yes too: the server passes it on.
        if let Err(problem) = reply
            && !problem.contains(": 251 ")
        {
            return Err(problem);
        }
    }
    connection.command("DATA", 354, "take the message").await?;
    let failed =
        |error: std::io::Error| format!("The mail server did not take the message: {error}.");
    connection
        .stream
        .write_all(&data_lines(message))
        .await
        .map_err(failed)?;
    connection.command(".", 250, "take the message").await?;
    // The message is the server's now; how the goodbye goes changes nothing.
    let _ = connection.command("QUIT", 221, "say goodbye").await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_a_message_end_in_cr_lf_and_dots_are_doubled() {
        assert_eq!(
            data_lines(b"Subject: x\r\n\r\n.hidden\nlast"),
            b"Subject: x\r\n\r\n..hidden\r\nlast\r\n"
        );
        assert_eq!(data_lines(b"a\r\n.\r\nb\r\n"), b"a\r\n..\r\nb\r\n");
        assert_eq!(data_lines(b""), b"");
    }
}
