//! Messages as emails, handed to a mail server over an encrypted connection.
//!
//! This is the little of SMTP that it takes to hand over one text: RFC 5321
//! for the conversation, 3207 for going over to TLS, and 4954 for signing in.

use super::{Message, Target};
use crate::infra::connections::reach::{self, CONNECT, Failure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rustls_pki_types::ServerName;
use std::{net::SocketAddr, time::Duration};
use tokio::{
    io::{
        AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt,
        BufReader,
    },
    net::{TcpStream, lookup_host},
    time::timeout,
};
use tokio_rustls::TlsConnector;
use url::Url;
use uuid::Uuid;

/// Mail servers check a message while they take it.
const PATIENCE: Duration = Duration::from_secs(60);
/// The port where the encryption begins with the first byte. On all others
/// it begins after both sides agreed on it.
const TLS_PORT: u16 = 465;
const USUAL_PORT: u16 = 587;
/// No line and no reply of an honest server is longer.
const LONGEST_LINE: u64 = 2_000;
const MOST_LINES: usize = 100;

pub(super) fn check(target: &Target) -> Result<(), String> {
    server(&target.address)?;
    if !is_mailbox(&target.from) {
        return Err("Enter the address that the emails are from".into());
    }
    if target.to.is_empty() {
        return Err("Enter an address that the emails go to".into());
    }
    // It does not say which one: what is wrong in the file gets into the log
    // and to everybody who hears of trouble.
    if !target.to.iter().all(|to| is_mailbox(to)) {
        return Err("One of the addresses that the emails go to is no email \
                    address"
            .into());
    }
    Ok(())
}

/// Nothing in it can be taken for a part of the conversation.
fn is_mailbox(text: &str) -> bool {
    let plain = |c: char| c.is_ascii_graphic() && !"<>()[]\\,;:\"".contains(c);
    let sides = text.split_once('@');
    sides.is_some_and(|(name, host)| {
        !name.is_empty()
            && !host.is_empty()
            && !host.contains('@')
            && text.chars().all(plain)
    })
}

/// The machine and the port of a mail server, such as `mail.example.org:465`.
pub(super) fn server(address: &str) -> Result<(String, u16), String> {
    let wrong = || {
        "It needs the name of a mail server, such as mail.example.org:587"
            .to_owned()
    };
    let url = Url::parse(&format!("smtp://{address}")).map_err(|_| wrong())?;
    let host = url.host_str().unwrap_or_default();
    let alone = url.username().is_empty()
        && url.password().is_none()
        && matches!(url.path(), "" | "/")
        && url.query().is_none();
    if host.is_empty() || !alone {
        return Err(wrong());
    }
    let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    Ok((host, url.port().unwrap_or(USUAL_PORT)))
}

pub(super) async fn send(
    target: &Target,
    message: &Message,
    link: Option<&str>,
) -> Result<(), Failure> {
    let (host, port) = server(&target.address).map_err(Failure::lasting)?;
    let text = compose(target, message, link, Uuid::new_v4());
    let done = timeout(PATIENCE, hand_over(&host, port, target, &text));
    done.await.unwrap_or_else(|_| Err(Failure::silent()))
}

async fn hand_over(
    host: &str,
    port: u16,
    target: &Target,
    text: &str,
) -> Result<(), Failure> {
    let places = lookup_host((host, port)).await;
    let places: Vec<SocketAddr> =
        places.map_err(|_| Failure::unknown_name())?.collect();
    let stream = timeout(CONNECT, TcpStream::connect(&places[..])).await;
    let stream = stream
        .map_err(|_| Failure::silent())?
        .map_err(|error| Failure::on_the_way(&error))?;
    let us = match stream.local_addr() {
        Ok(SocketAddr::V4(us)) => format!("[{}]", us.ip()),
        Ok(SocketAddr::V6(us)) => format!("[IPv6:{}]", us.ip()),
        Err(_) => "localhost".into(),
    };
    let name = ServerName::try_from(host.to_owned())
        .map_err(|_| Failure::unknown_name())?;
    let tls = TlsConnector::from(reach::tls());
    let mut letter = Talk::with(stream);
    let mut mail = if port == TLS_PORT {
        let stream = tls.connect(name, letter.into_inner()).await;
        let stream = stream.map_err(|error| Failure::on_the_way(&error))?;
        let mut mail = Talk::with(stream);
        mail.greeting().await?;
        mail
    } else {
        letter.greeting().await?;
        let offers = letter.hello(&us).await?;
        if !offers.has("STARTTLS") {
            return Err(Failure::lasting(
                "The mail server offers no encryption at this port. Use its \
                 port 587 or 465",
            ));
        }
        let ready = letter.say("STARTTLS").await?;
        ready.expect(220, "The mail server begins no encryption")?;
        let stream = tls.connect(name, letter.into_inner()).await;
        let stream = stream.map_err(|error| Failure::on_the_way(&error))?;
        Talk::with(stream)
    };

    let offers = mail.hello(&us).await?;
    if !target.user.is_empty() {
        mail.sign_in(&offers, &target.user, &target.password)
            .await?;
    }
    let from = mail.say(&format!("MAIL FROM:<{}>", target.from)).await?;
    if from.code == 530 {
        let why = "The mail server asks for a name and a password";
        return Err(from.refuses(why));
    }
    let why = "The mail server does not let you send from this address";
    from.expect(250, why)?;
    for to in &target.to {
        let to = mail.say(&format!("RCPT TO:<{to}>")).await?;
        let why = "The mail server does not take emails to one of the \
                   recipients";
        // It passes them on, or promises to try.
        if !matches!(to.code, 250..=252) {
            return Err(to.refuses(why));
        }
    }
    let why = "The mail server does not take the message";
    mail.say("DATA").await?.expect(354, why)?;
    // No line of it begins with a dot, which would need special care.
    mail.say(&format!("{text}\r\n.")).await?.expect(250, why)?;
    // It has the message, however this ends.
    let _ = mail.say("QUIT").await;
    Ok(())
}

/// A conversation with a mail server.
struct Talk<S>(BufReader<S>);

struct Reply {
    code: u16,
    lines: Vec<String>,
}

impl Reply {
    fn expect(&self, code: u16, why: &str) -> Result<(), Failure> {
        if self.code == code {
            return Ok(());
        }
        Err(self.refuses(why))
    }

    /// What the server says may name people, so it is kept apart.
    fn refuses(&self, why: &str) -> Failure {
        let failure = match self.code {
            400..=499 => Failure::passing(why),
            _ => Failure::lasting(why),
        };
        let more = format!("{} {}", self.code, self.lines.join(" "));
        failure.with(&more)
    }

    /// Whether the answer to a greeting offers something.
    fn has(&self, what: &str) -> bool {
        self.lines
            .iter()
            .any(|line| line.eq_ignore_ascii_case(what))
    }

    /// The ways to sign in that it offers.
    fn ways(&self) -> Vec<String> {
        let lines = self.lines.iter().map(|line| line.to_ascii_uppercase());
        let ways = lines.filter_map(|line| {
            let ways = line.strip_prefix("AUTH ")?;
            Some(ways.split_whitespace().map(str::to_owned).collect())
        });
        ways.collect::<Vec<Vec<String>>>().concat()
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Talk<S> {
    fn with(stream: S) -> Self {
        Self(BufReader::new(stream))
    }

    fn into_inner(self) -> S {
        self.0.into_inner()
    }

    async fn greeting(&mut self) -> Result<(), Failure> {
        let greeting = self.hear().await?;
        greeting.expect(220, "The mail server turns Ferrex away")
    }

    async fn hello(&mut self, us: &str) -> Result<Reply, Failure> {
        let offers = self.say(&format!("EHLO {us}")).await?;
        offers.expect(250, "The mail server turns Ferrex away")?;
        Ok(offers)
    }

    async fn sign_in(
        &mut self,
        offers: &Reply,
        user: &str,
        password: &str,
    ) -> Result<(), Failure> {
        let ways = offers.ways();
        let has = |way: &str| ways.iter().any(|one| one == way);
        let end = if has("PLAIN") {
            let both = STANDARD.encode(format!("\0{user}\0{password}"));
            self.say(&format!("AUTH PLAIN {both}")).await?
        } else if has("LOGIN") {
            let why = "The mail server does not let anybody sign in";
            self.say("AUTH LOGIN").await?.expect(334, why)?;
            let name = self.say(&STANDARD.encode(user)).await?;
            name.expect(334, why)?;
            self.say(&STANDARD.encode(password)).await?
        } else {
            let known = "The mail server offers no way to sign in with a \
                         name and a password";
            return Err(Failure::lasting(known).with(&ways.join(" ")));
        };
        end.expect(
            235,
            "The mail server does not accept the name or the password. Many \
             providers want a password that is made for one app",
        )
    }

    async fn say(&mut self, line: &str) -> Result<Reply, Failure> {
        let line = format!("{line}\r\n");
        let stream = self.0.get_mut();
        let said = async {
            stream.write_all(line.as_bytes()).await?;
            stream.flush().await
        };
        said.await.map_err(|error| Failure::on_the_way(&error))?;
        self.hear().await
    }

    /// Reads a reply, which goes on as long as a `-` follows its number.
    async fn hear(&mut self) -> Result<Reply, Failure> {
        let mut lines = Vec::new();
        while lines.len() < MOST_LINES {
            let mut line = Vec::new();
            let mut some = (&mut self.0).take(LONGEST_LINE);
            let read = some.read_until(b'\n', &mut line).await;
            read.map_err(|error| Failure::on_the_way(&error))?;
            if line.is_empty() {
                return Err(Failure::passing("The mail server hung up"));
            }
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end();
            let code = line.get(..3).and_then(|code| code.parse().ok());
            let more = line.get(3..4).unwrap_or(" ");
            let (Some(code), true) = (code, matches!(more, " " | "-")) else {
                return Err(Failure::lasting(
                    "What answers there is no mail server. Check the port",
                ));
            };
            lines.push(line.get(4..).unwrap_or_default().to_owned());
            if more == " " {
                return Ok(Reply { code, lines });
            }
        }
        Err(Failure::lasting("The mail server never stops talking"))
    }
}

/// The message as an email.
fn compose(
    target: &Target,
    message: &Message,
    link: Option<&str>,
    id: Uuid,
) -> String {
    let host = target.from.rsplit('@').next().unwrap_or("localhost");
    let subject = subject(&format!("Ferrex: {}", message.title));
    let link = link.map(|link| format!("\r\n\r\nOpen the console: {link}"));
    let text = format!(
        "{}{}\r\n\r\n-- \r\nYour Ferrex server sent this. Choose in its \
         console under Connections what you want to hear of.\r\n",
        message.text.replace('\n', "\r\n"),
        link.unwrap_or_default()
    );
    let text = STANDARD.encode(text);
    let lines = text.as_bytes().chunks(76).map(String::from_utf8_lossy);
    let lines: Vec<_> = lines.collect();
    [
        format!("Date: {}", message.at.to_rfc2822()),
        format!("From: Ferrex <{}>", target.from),
        format!("To: {}", target.to.join(",\r\n ")),
        format!("Subject: {subject}"),
        format!("Message-ID: <{id}@{host}>"),
        // Nobody's holiday note should answer it.
        "Auto-Submitted: auto-generated".into(),
        "MIME-Version: 1.0".into(),
        "Content-Type: text/plain; charset=utf-8".into(),
        "Content-Transfer-Encoding: base64".into(),
        String::new(),
        lines.join("\r\n"),
    ]
    .join("\r\n")
}

/// A subject with any letters, in lines as short as RFC 2047 wants them.
fn subject(text: &str) -> String {
    /// 76 letters in a line, without `Subject: ` and what is around a part.
    const ROOM: usize = 39;
    if text.len() <= 65 && text.chars().all(|c| matches!(c, ' '..='~')) {
        return text.to_owned();
    }
    let mut parts = vec![String::new()];
    for letter in text.chars().filter(|c| !c.is_control()) {
        let last = parts.last_mut().expect("there is always one");
        if last.len() + letter.len_utf8() > ROOM {
            parts.push(letter.into());
        } else {
            last.push(letter);
        }
    }
    let parts = parts.iter().map(|part| STANDARD.encode(part));
    let parts = parts.map(|part| format!("=?utf-8?B?{part}?="));
    parts.collect::<Vec<_>>().join("\r\n ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::DateTime;
    use ferrex_console::connections::{By, Wish};

    fn target() -> Target {
        Target {
            name: "Mail".into(),
            by: By::Email,
            address: "mail.example.org".into(),
            user: "ferrex".into(),
            password: "secret".into(),
            from: "ferrex@example.org".into(),
            to: vec!["anna@example.org".into(), "ben@example.org".into()],
            wants: [Wish::Needs].into(),
        }
    }

    #[test]
    fn a_mail_server_is_a_name_and_a_port() {
        let read = |text: &str| server(text).ok();
        let some = |host: &str, port| Some((host.to_owned(), port));
        assert_eq!(read("Mail.example.org"), some("mail.example.org", 587));
        assert_eq!(read("10.0.0.2:465"), some("10.0.0.2", 465));
        assert_eq!(read("[2001:db8::1]:25"), some("2001:db8::1", 25));
        for wrong in ["", "https://a.b", "a.b/c", "anna@a.b", "a.b:x"] {
            assert_eq!(read(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn nobody_can_slip_something_into_the_conversation() {
        let with = |to: &str| Target {
            to: vec![to.into()],
            ..target()
        };
        assert_eq!(check(&target()), Ok(()));
        for wrong in ["anna", "a@b\r\nDATA", "a@b> <c@d", "a@b@c", "@", "ä@b"]
        {
            assert!(check(&with(wrong)).is_err(), "{wrong:?}");
        }
        assert!(
            check(&Target {
                to: Vec::new(),
                ..target()
            })
            .is_err()
        );
    }

    #[test]
    fn a_message_arrives_as_it_was_written() {
        let title = "Müllers „Größte Hits“ und noch viel mehr neue Filme";
        let text = "Zwölf neue Filme.\n.und ein Punkt\n".repeat(9);
        let message = Message {
            at: DateTime::from_timestamp(1_798_225_080, 0).unwrap(),
            ..Message::new(Wish::Titles, title.into(), text.clone())
        };
        let link = "https://films.example.org/#overview";
        let mail = compose(&target(), &message, Some(link), Uuid::nil());
        assert!(mail.lines().all(|line| {
            line.len() <= 78 && !line.starts_with('.') && line.is_ascii()
        }));
        let date = "Date: Fri, 25 Dec 2026 18:58:00 +0000\r\n";
        assert!(mail.starts_with(date), "{mail}");
        assert!(mail.contains("\r\nTo: anna@example.org,\r\n ben@"));

        let (head, body) = mail.split_once("\r\n\r\n").unwrap();
        let (_, coded) = head.split_once("Subject: ").unwrap();
        let (coded, _) = coded.split_once("\r\nMessage-ID").unwrap();
        let read = |text: &str| {
            String::from_utf8(STANDARD.decode(text).unwrap()).unwrap()
        };
        let parts = coded.split("\r\n ").map(|part| {
            let part = part.strip_prefix("=?utf-8?B?").unwrap();
            read(part.strip_suffix("?=").unwrap())
        });
        assert_eq!(parts.collect::<String>(), format!("Ferrex: {title}"));
        let body = read(&body.replace("\r\n", ""));
        assert!(body.starts_with(&text.replace('\n', "\r\n")), "{body}");
        let (told, _) = body.split_once("\r\n\r\n-- \r\n").unwrap();
        let last = told.lines().next_back();
        assert_eq!(last, Some(&*format!("Open the console: {link}")));
    }
}
