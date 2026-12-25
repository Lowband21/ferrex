//! Handing a message to a mail server. It is alone in this file, because it
//! chooses which certificates the whole process trusts.

use base64::{Engine, engine::general_purpose::STANDARD};
use ferrex_console::connections::{By, WantedTarget, Wish};
use ferrex_server::infra::connections::{ChangeError, Connections};
use rustls::ServerConfig;
use rustls_pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use std::sync::{Arc, Mutex};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpListener,
};
use tokio_rustls::TlsAcceptor;

/// What a mail server offers before and after the encryption begins.
#[derive(Clone, Copy)]
struct Offers {
    before: &'static str,
    after: &'static str,
}

const USUAL: Offers = Offers {
    before: "250-mail.example\r\n250-PIPELINING\r\n250 STARTTLS\r\n",
    after: "250-mail.example\r\n250-AUTH LOGIN PLAIN\r\n250 8BITMIME\r\n",
};

type Mails = Arc<Mutex<Vec<String>>>;

/// Speaks as much SMTP as the examples of RFC 5321, 3207 and 4954 show.
/// Returns whether the client wants to go over to TLS.
async fn talk<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
    offers: &'static str,
    mails: &Mails,
) -> bool {
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line).await.unwrap_or(0) == 0 {
            return false;
        }
        let line = line.trim_end();
        let word = line.split([' ', ':']).next().unwrap_or_default();
        let right = STANDARD.encode("\0ferrex\0right");
        let answer = match word {
            "EHLO" => offers,
            "STARTTLS" => "220 Go ahead\r\n",
            "AUTH" if line == format!("AUTH PLAIN {right}") => {
                "235 2.7.0 Authentication successful\r\n"
            }
            "AUTH" => "535 5.7.8 Authentication credentials invalid\r\n",
            "RCPT" if line.contains("nobody@") => {
                "550 5.1.1 <nobody@example.org>: Recipient address rejected\r\n"
            }
            "MAIL" | "RCPT" => "250 2.1.0 Ok\r\n",
            "DATA" => "354 End data with <CR><LF>.<CR><LF>\r\n",
            _ => "221 Bye\r\n",
        };
        stream.get_mut().write_all(answer.as_bytes()).await.unwrap();
        if word == "STARTTLS" {
            return true;
        }
        if word == "DATA" {
            let mut mail = String::new();
            while !mail.ends_with("\r\n.\r\n") {
                stream.read_line(&mut mail).await.unwrap();
            }
            mails.lock().unwrap().push(mail);
            let taken = b"250 2.0.0 Ok: queued as 12345\r\n";
            stream.get_mut().write_all(taken).await.unwrap();
        }
    }
}

async fn mail_server(tls: TlsAcceptor, offers: Offers) -> (u16, Mails) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let mails = Mails::default();
    let kept = Arc::clone(&mails);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            stream
                .write_all(b"220 mail.example ESMTP\r\n")
                .await
                .unwrap();
            let mut plain = BufReader::new(stream);
            if talk(&mut plain, offers.before, &kept).await
                && let Ok(stream) = tls.accept(plain.into_inner()).await
            {
                let mut safe = BufReader::new(stream);
                talk(&mut safe, offers.after, &kept).await;
            }
        }
    });
    (port, mails)
}

#[tokio::test]
async fn an_email_goes_out_encrypted_or_says_why_not() {
    let home = tempfile::tempdir().unwrap();
    let names = vec!["localhost".to_owned()];
    let made = rcgen::generate_simple_self_signed(names).unwrap();
    let file = home.path().join("authority.pem");
    std::fs::write(&file, made.cert.pem()).unwrap();
    // SAFETY: nothing else runs in this process yet.
    unsafe { std::env::set_var("SSL_CERT_FILE", &file) };
    let key = PrivatePkcs8KeyDer::from(made.signing_key.serialize_der());
    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![made.cert.der().clone()],
            PrivateKeyDer::Pkcs8(key),
        )
        .unwrap();
    let tls = TlsAcceptor::from(Arc::new(config));

    let all = Connections::open(home.path());
    let wanted = |port: u16, password: &str, to: &str| WantedTarget {
        name: "Mail".into(),
        by: By::Email,
        address: format!("localhost:{port}"),
        user: "ferrex".into(),
        password: Some(password.into()),
        from: "ferrex@example.org".into(),
        to: vec!["anna@example.org".into(), to.into()],
        wants: vec![Wish::Needs],
    };
    let ben = "ben@example.org";
    let (port, mails) = mail_server(tls.clone(), USUAL).await;
    let arrives = async |address: Option<&str>| {
        let target = wanted(port, "right", ben);
        all.try_target(None, target, address).await.unwrap();
        let mail = mails.lock().unwrap().remove(0);
        let subject = "\r\nSubject: Ferrex: Messages from Ferrex arrive";
        assert!(mail.contains(subject), "{mail}");
        let (_, body) = mail.split_once("\r\n\r\n").unwrap();
        let body = body.trim_end_matches("\r\n.\r\n").replace("\r\n", "");
        String::from_utf8(STANDARD.decode(body).unwrap()).unwrap()
    };
    let body = arrives(None).await;
    assert!(body.starts_with("This is only a test."), "{body}");
    assert!(!body.contains("Open the console"), "{body}");
    let body = arrives(Some("https://films.example.org")).await;
    let line = "\r\nOpen the console: https://films.example.org/#overview\r\n";
    assert!(body.contains(line), "{body}");

    let why = async |port, password: &str, to: &str| {
        let target = wanted(port, password, to);
        let tried = all.try_target(None, target, None).await;
        let Err(ChangeError::Refused(why)) = tried else {
            panic!()
        };
        why
    };
    let said = why(port, "wrong", ben).await;
    assert!(said.contains("does not accept the name or the"), "{said}");
    let said = why(port, "right", "nobody@example.org").await;
    assert!(said.contains("one of the recipients"), "{said}");
    assert!(said.ends_with("Recipient address rejected"), "{said}");
    let open = Offers {
        before: "250 mail.example\r\n",
        ..USUAL
    };
    let (port, _) = mail_server(tls, open).await;
    let said = why(port, "right", ben).await;
    assert!(said.contains("offers no encryption"), "{said}");
}
