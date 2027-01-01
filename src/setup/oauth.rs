use super::*;
pub(super) fn client(kind: &str) -> Option<&'static str> {
    match kind {
        "onedrive" => option_env!("LUDOKEEP_ONEDRIVE_CLIENT_ID"),
        "dropbox" => option_env!("LUDOKEEP_DROPBOX_APP_KEY"),
        _ => None,
    }
    .filter(|id| !id.is_empty())
}
// Public desktop clients. The pinned rclone backends don't request PKCE
// themselves, so hand them a token after the system browser returns.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    time::Instant,
};
use url::Url;

const CALLBACK: &str = "http://localhost:53682/";
const GRAPH_SCOPES: &str = "Files.ReadWrite offline_access User.Read";
fn authorize_url(kind: &str, id: &str, state: &str, verifier: &str) -> Result<Url> {
    let mut url = Url::parse(match kind {
        "dropbox" => "https://www.dropbox.com/oauth2/authorize",
        "onedrive" => "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
        _ => anyhow::bail!("Unsupported login"),
    })?;
    url.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        ("client_id", id),
        ("redirect_uri", CALLBACK),
        ("state", state),
        ("code_challenge_method", "S256"),
        (
            "code_challenge",
            &URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
        ),
        if kind == "dropbox" {
            ("token_access_type", "offline")
        } else {
            ("scope", GRAPH_SCOPES)
        },
    ]);
    Ok(url)
}
fn parse_callback(line: &str, state: &str) -> Option<String> {
    let query = line.strip_prefix("GET /?")?.split_once(" HTTP/")?.0;
    let pairs = url::form_urlencoded::parse(query.as_bytes());
    let mut states = pairs.clone().filter(|(k, _)| k == "state");
    if states.next()?.1 != state || states.next().is_some() {
        return None;
    }
    Some(
        pairs
            .filter(|(k, _)| k == "code")
            .map(|(_, v)| v.into_owned())
            .next()
            .unwrap_or_default(),
    )
}
fn receive(listener: TcpListener, state: &str, cancel: &AtomicBool) -> Result<String> {
    listener.set_nonblocking(true)?;
    let start = Instant::now();
    while !cancel.load(Ordering::Relaxed) && start.elapsed() < Duration::from_secs(300) {
        let (mut stream, _) = match listener.accept() {
            Ok(p) => p,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(80));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut line = String::new();
        if BufReader::new((&stream).take(16384))
            .read_line(&mut line)
            .is_err()
        {
            continue;
        }
        let Some(code) = parse_callback(&line, state) else {
            continue;
        };
        let _=stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nReturn to LudoKeep to finish connecting.");
        ensure!(!code.is_empty(), "Sign-in was declined. Please try again.");
        return Ok(code);
    }
    anyhow::bail!("Sign-in canceled or timed out.")
}
#[derive(Deserialize)]
struct Token {
    access_token: String,
    refresh_token: String,
    expires_in: i64,
}
fn configure(s: &Session, kind: &str, id: &str, token: Token) -> Result<Step> {
    ensure!(
        matches!(kind, "onedrive" | "dropbox")
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !id.is_empty(),
        "Invalid app registration."
    );
    ensure!(
        !token.access_token.is_empty()
            && !token.refresh_token.is_empty()
            && (1..=31536000).contains(&token.expires_in),
        "Missing offline access."
    );
    let expiry = chrono::Utc::now() + chrono::Duration::seconds(token.expires_in);
    let data = serde_json::json!({"access_token":token.access_token,"refresh_token":token.refresh_token,"token_type":"Bearer","expiry":expiry.to_rfc3339()});
    let scope = if kind == "onedrive" {
        format!("access_scopes = {GRAPH_SCOPES}\n")
    } else {
        String::new()
    };
    fs::write(
        s.path(),
        format!(
            "[{}]\ntype = {kind}\nclient_id = {id}\n{scope}token = {data}\n",
            s.source()
        ),
    )?;
    s.resume_authorized()
}
pub(super) fn start(s: &Session, kind: &str, id: &str) -> Result<Step> {
    let listener = TcpListener::bind(("127.0.0.1", 53682))
        .context("Another sign-in is using port 53682. Finish it first.")?;
    let verifier = remote::random(32)?;
    let state = remote::random(32)?;
    let url = authorize_url(kind, id, &state, &verifier)?;
    webbrowser::open(url.as_str()).context("Couldn't open your browser.")?;
    let code = receive(listener, &state, &s.cancel)?;
    let endpoint = if kind == "dropbox" {
        "https://api.dropboxapi.com/oauth2/token"
    } else {
        "https://login.microsoftonline.com/common/oauth2/v2.0/token"
    };
    let response = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .redirects(0)
        .build()
        .post(endpoint)
        .send_form(&[
            ("code", &code),
            ("client_id", id),
            ("redirect_uri", CALLBACK),
            ("grant_type", "authorization_code"),
            ("code_verifier", &verifier),
        ])
        .map_err(|_| {
            anyhow::anyhow!("The provider couldn't complete sign-in. Try connecting again.")
        })?;
    let token = serde_json::from_reader(response.into_reader().take(65536))
        .context("The provider didn't return offline access.")?;
    configure(s, kind, id, token)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_state_and_uses_pkce() -> Result<()> {
        assert_eq!(
            parse_callback("GET /?code=A%2BB&state=y HTTP/1.1", "y").as_deref(),
            Some("A+B")
        );
        assert!(parse_callback("GET /?code=test&state=wrong HTTP/1.1", "y").is_none());
        assert!(parse_callback("GET /?code=test&state=y&state=z HTTP/1.1", "y").is_none());
        for kind in ["dropbox", "onedrive"] {
            let url = authorize_url(kind, "sample", "state", "private-verifier")?;
            assert!(!url.as_str().contains("private-verifier"));
            assert!(
                url.query_pairs()
                    .any(|(k, v)| k == "code_challenge_method" && v == "S256")
            );
            assert!(
                url.query_pairs()
                    .any(|(k, v)| k == "redirect_uri" && v == CALLBACK)
            );
        }
        Ok(())
    }
    #[test]
    #[ignore = "isolated rclone config"]
    fn accepts_public_client_token() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Disposable config required"
        );
        for kind in ["dropbox", "onedrive"] {
            let s = Session::new(
                Vault {
                    bin: "rclone".into(),
                    name: String::new(),
                },
                Arc::default(),
            )?;
            let q = configure(
                &s,
                kind,
                "sample",
                Token {
                    access_token: "sample".into(),
                    refresh_token: "example".into(),
                    expires_in: 3600,
                },
            )?;
            assert_eq!(q.option.as_ref().unwrap().name, "config_refresh_token");
            let next = s.answer(&q, "false")?;
            assert_eq!(next.option.is_some(), kind == "onedrive");
        }
        Ok(())
    }
}
