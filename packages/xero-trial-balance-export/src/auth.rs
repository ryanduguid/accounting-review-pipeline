//! OAuth loopback consent with state checks and bounded accepted connections.
use crate::{
    Failure, Result,
    http::{self, Credentials, Http},
    tokens::{self, TokenSession},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    time::{Duration, Instant},
};

pub const SCOPES: &str =
    "offline_access accounting.reports.trialbalance.read accounting.settings.read";
pub const AUTHORIZE_URL: &str = "https://login.xero.com/identity/connect/authorize";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallbackConfig {
    pub host: String,
    pub port: u16,
    pub path: String,
}

#[expect(
    clippy::too_many_lines,
    reason = "validates the callback URI as one sequence"
)]
pub fn callback_config(uri: &str) -> Result<CallbackConfig> {
    let normalised: String = uri
        .trim_start_matches(|ch: char| ch as u32 <= 32)
        .chars()
        .filter(|&ch| !matches!(ch, '\t' | '\r' | '\n'))
        .collect();
    let uri = normalised.as_str();
    let scheme = uri
        .split_once(":")
        .map(|(s, _)| s.to_ascii_lowercase())
        .unwrap_or_default();
    if scheme != "http" {
        return Err(Failure::message(
            "XERO_REDIRECT_URI must use http for this local callback server",
        ));
    }
    let authority = uri
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(""))
        .unwrap_or("");
    if authority.is_empty() {
        return Err(Failure::message("XERO_REDIRECT_URI must include a host"));
    }
    let hostport = authority.rsplit('@').next().unwrap();
    let raw_host = if let Some(bracketed) = hostport.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or("")
    } else {
        hostport.split(':').next().unwrap_or("")
    };
    if raw_host.is_empty() {
        return Err(Failure::message("XERO_REDIRECT_URI must include a host"));
    }
    if !raw_host.eq_ignore_ascii_case("localhost") {
        return Err(Failure::message(
            "XERO_REDIRECT_URI must use localhost for this local callback server",
        ));
    }
    let parsed = reqwest::Url::parse(uri)
        .map_err(|_| Failure::message("XERO_REDIRECT_URI has an invalid port"))?;
    // The scheme is http and the authority is non-empty, and an http URL that parses
    // always has a host.
    let host = parsed.host_str().expect("a parsed http URL has a host");
    if host != "localhost" {
        return Err(Failure::message(
            "XERO_REDIRECT_URI must use localhost for this local callback server",
        ));
    }
    let port = parsed.port_or_known_default().unwrap_or(80);
    if port == 0 {
        return Err(Failure::message(
            "XERO_REDIRECT_URI port must be between 1 and 65535",
        ));
    }
    let after_authority = uri.split_once("://").map(|(_, rest)| rest).unwrap_or("");
    let after_authority = after_authority.split(['?', '#']).next().unwrap_or("");
    let path_start = after_authority.find('/');
    let path = path_start
        .map(|i| after_authority[i..].split(['?', '#']).next().unwrap_or("/"))
        .unwrap_or("/");
    Ok(CallbackConfig {
        host: host.into(),
        port,
        path: without_parameters(path).into(),
    })
}

fn without_parameters(path: &str) -> &str {
    path.rfind(';')
        .filter(|&index| path.rfind('/').is_none_or(|slash| index > slash))
        .map_or(path, |index| &path[..index])
}

pub fn bind(config: &CallbackConfig) -> Result<TcpListener> {
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    );
    #[cfg(test)]
    let socket = crate::faults::check("socket", std::path::Path::new("")).and(socket);
    let socket = socket.map_err(|e| bind_error(config, e))?;
    let reused = socket.set_reuse_address(false);
    #[cfg(test)]
    let reused = crate::faults::check("reuse_address", std::path::Path::new("")).and(reused);
    reused.map_err(|e| bind_error(config, e))?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        set_exclusive_address(socket.as_raw_socket() as usize, config)?;
    }
    socket
        .bind(&SocketAddrV4::new(Ipv4Addr::LOCALHOST, config.port).into())
        .map_err(|e| bind_error(config, e))?;
    socket.listen(128).map_err(|e| bind_error(config, e))?;
    let listener: TcpListener = socket.into();
    let nonblocking = listener.set_nonblocking(true);
    #[cfg(test)]
    let nonblocking =
        crate::faults::check("nonblocking", std::path::Path::new("")).and(nonblocking);
    nonblocking.map_err(|e| bind_error(config, e))?;
    Ok(listener)
}

#[cfg(windows)]
fn set_exclusive_address(socket: usize, config: &CallbackConfig) -> Result<()> {
    use windows_sys::Win32::Networking::WinSock::{
        SO_EXCLUSIVEADDRUSE, SOCKET_ERROR, SOL_SOCKET, WSAGetLastError, setsockopt,
    };
    let enabled = 1i32;
    // SAFETY: enabled points to the four-byte option value. Winsock rejects invalid sockets.
    // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
    let status = unsafe {
        setsockopt(
            socket,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            (&enabled as *const i32).cast(),
            4,
        )
    };
    if status == SOCKET_ERROR {
        // SAFETY: reads this thread's error immediately after setsockopt failed.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        let error = unsafe { WSAGetLastError() };
        return Err(bind_error(config, std::io::Error::from_raw_os_error(error)));
    }
    Ok(())
}

fn bind_error(config: &CallbackConfig, error: std::io::Error) -> Failure {
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        Failure::message(format!(
            "error: not permitted to listen on {}:{} for the OAuth callback ({error}). Ports below 1024 usually need elevated rights, and a redirect URI with no port uses 80. Point XERO_REDIRECT_URI at a port such as 8400 and add the same URI to the app at developer.xero.com.",
            config.host, config.port
        ))
    } else {
        Failure::message(format!(
            "error: cannot listen on {}:{} for the OAuth callback ({error}). Something else holds that port. Close it, or point XERO_REDIRECT_URI at a free port and add the same URI to the app at developer.xero.com.",
            config.host, config.port
        ))
    }
}

#[derive(Clone, PartialEq, Eq, Default)]
pub struct Callback {
    pub code: Option<String>,
    pub error: Option<String>,
    pub state: Option<String>,
}

/// The authorisation code is a credential, so `Debug` shows only whether it came.
impl std::fmt::Debug for Callback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Callback")
            .field("code", &self.code.as_ref().map(|_| crate::redact::MARKER))
            .field("error", &self.error)
            .field("state", &self.state)
            .finish()
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "reads one OAuth callback within its budget"
)]
fn receive(
    stream: &mut TcpStream,
    config: &CallbackConfig,
    read_budget: Duration,
    connection_budget: Duration,
) -> Option<Callback> {
    let deadline = Instant::now() + connection_budget;
    let mut bytes = Vec::new();
    let mut byte = [0u8; 1];
    let (mut line_length, mut lines) = (0, 0);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        stream
            .set_read_timeout(Some(read_budget.min(remaining)))
            .ok()?;
        match stream.read(&mut byte) {
            Ok(1) => {
                bytes.push(byte[0]);
                line_length += 1;
            }
            _ => return None,
        }
        if line_length > 65536 {
            return None;
        }
        if byte[0] == b'\n' {
            lines += 1;
            line_length = 0;
            if lines == 1 {
                let line: String = bytes.iter().map(|&b| char::from(b)).collect();
                if line.split_whitespace().count() == 2 {
                    break;
                }
            }
            if lines > 101 {
                return None;
            }
        }
        if bytes.ends_with(b"\r\n\r\n") || bytes.ends_with(b"\n\n") {
            break;
        }
    }
    let line = bytes.split(|&b| b == b'\n').next()?;
    let line: String = line.iter().map(|&b| char::from(b)).collect();
    let parts: Vec<_> = line.split_whitespace().collect();
    if !matches!(parts.len(), 2 | 3) {
        return None;
    }
    if parts.len() == 3 {
        let version = parts[2].strip_prefix("HTTP/")?;
        let (major, minor) = version.split_once('.')?;
        if [major, minor]
            .iter()
            .any(|v| v.is_empty() || v.len() > 10 || !v.bytes().all(|b| b.is_ascii_digit()))
            || major.parse::<u64>().ok()? >= 2
        {
            return None;
        }
    }
    let method = parts[0];
    let target = parts[1];
    if method != "GET" {
        respond(stream, 501, "");
        return None;
    }
    let target = target.split('#').next().unwrap();
    let target = if target.starts_with("//") {
        format!("/{}", target.trim_start_matches('/'))
    } else {
        target.into()
    };
    let target = target.as_str();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let path = without_parameters(path);
    if path != config.path {
        respond(stream, 404, "");
        return None;
    }
    let parsed = reqwest::Url::parse(&format!("http://localhost/?{query}")).ok()?;
    let mut callback = Callback::default();
    for (key, value) in parsed.query_pairs().filter(|(_, value)| !value.is_empty()) {
        let slot = match key.as_ref() {
            "code" => &mut callback.code,
            "error" => &mut callback.error,
            "state" => &mut callback.state,
            _ => continue,
        };
        if slot.is_none() {
            *slot = Some(value.into_owned());
        }
    }
    let body = if callback.error.is_some() {
        "<h3>Authorisation was not completed. You can close this tab.</h3>"
    } else {
        "<h3>Authorised. You can close this tab.</h3>"
    };
    respond(stream, 200, body);
    Some(callback)
}

fn respond(stream: &mut TcpStream, status: u16, body: &str) {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        _ => "Not Implemented",
    };
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let _ = write!(
        stream,
        "HTTP/1.0 {status} {reason}\r\nContent-Type: text/html\r\n\r\n{body}"
    );
}

pub fn wait_for_callback(
    listener: &TcpListener,
    config: &CallbackConfig,
    budget: Duration,
) -> Result<Callback> {
    wait_with_budgets(
        listener,
        config,
        budget,
        Duration::from_secs(2),
        Duration::from_secs(10),
    )
}

pub fn wait_with_budgets(
    listener: &TcpListener,
    config: &CallbackConfig,
    budget: Duration,
    read_budget: Duration,
    connection_budget: Duration,
) -> Result<Callback> {
    let deadline = Instant::now() + budget;
    loop {
        if Instant::now() >= deadline {
            return Err(Failure::message(format!(
                "error: no Xero callback arrived within {} seconds. Nothing was saved. Run again and complete the consent in the browser.",
                budget.as_secs()
            )));
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                if let Some(callback) = receive(&mut stream, config, read_budget, connection_budget)
                    && (callback.code.is_some() || callback.error.is_some())
                {
                    return Ok(callback);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(Failure::message(format!(
                    "error: OAuth callback listener failed ({e}); nothing was saved."
                )));
            }
        }
    }
}

pub fn verify_callback<'a>(callback: &'a Callback, expected_state: &str) -> Result<&'a str> {
    let state = callback.state.as_deref().unwrap_or("");
    let same = state.len() == expected_state.len()
        && state
            .bytes()
            .zip(expected_state.bytes())
            .fold(0u8, |bits, (a, b)| bits | (a ^ b))
            == 0;
    if !same {
        return Err(Failure::message(
            "State mismatch - possible CSRF or stale callback. Run again.",
        ));
    }
    if let Some(error) = &callback.error {
        let message = if !error.is_empty()
            && error.len() <= 64
            && error
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            format!("Xero returned '{error}' - consent was denied or cancelled. Run again.")
        } else {
            "Xero returned an error code this script could not read - consent was denied or cancelled. Run again.".into()
        };
        return Err(Failure::message(message));
    }
    callback.code.as_deref().ok_or_else(|| {
        Failure::message(
            "error: OAuth callback contained no authorisation code. Nothing was saved.",
        )
    })
}

pub fn authorise(
    http: &impl Http,
    session: &TokenSession,
    credentials: &Credentials,
    redirect: &str,
) -> Result<()> {
    let config = callback_config(redirect)
        .map_err(|e| Failure::message(format!("Invalid XERO_REDIRECT_URI: {}", e.stderr.trim())))?;
    let mut state = [0u8; 16];
    let filled = getrandom::fill(&mut state);
    #[cfg(test)]
    let filled = crate::faults::check("random", std::path::Path::new(""))
        .map_or(Err(getrandom::Error::UNSUPPORTED), |()| filled);
    filled.map_err(|_| Failure::message("error: secure random bytes unavailable"))?;
    let state = URL_SAFE_NO_PAD.encode(state);
    let mut url = reqwest::Url::parse(AUTHORIZE_URL).expect("constant OAuth URL");
    url.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        ("client_id", &credentials.id),
        ("redirect_uri", redirect),
        ("scope", SCOPES),
        ("state", &state),
    ]);
    let listener = bind(&config)?;
    if open_browser(url.as_str()) {
        crate::outln!(
            "Opening browser for Xero consent...\nIf the browser did not open, paste this URL into one:"
        );
    } else {
        crate::outln!(
            "Could not open a browser (SSH or headless session?). Paste this URL into one:"
        );
    }
    crate::outln!("  {url}");
    let callback = wait_for_callback(&listener, &config, Duration::from_secs(300));
    drop(listener);
    let callback = callback?;
    let code = verify_callback(&callback, &state)?;
    let response = http::exchange(http, credentials, code, redirect)?;
    let (response, warning) = tokens::validate_rotated(&response)?;
    crate::err!("{warning}");
    session.save(&response)?;
    crate::outln!("Tokens saved to token.json. Next: export-tb --date 2026-06-30");
    Ok(())
}

#[cfg(windows)]
fn open_browser(url: &str) -> bool {
    use windows_sys::Win32::UI::{
        Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    };
    let url: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    let mut launch = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // The CLI reports launch failures itself and has no message loop.
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: windows_sys::w!("open"),
        lpFile: url.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: launch is writable and its UTF-16 strings remain alive through the call.
    unsafe { ShellExecuteExW(&raw mut launch) != 0 }
}

#[cfg(not(windows))]
fn browser_launcher(platform: &str) -> &'static str {
    if platform == "macos" {
        "open"
    } else {
        "xdg-open"
    }
}

#[cfg(not(windows))]
fn open_browser(url: &str) -> bool {
    use std::process::{Command, Stdio};
    use std::sync::mpsc::{self, RecvTimeoutError};

    let mut launcher = Command::new(browser_launcher(std::env::consts::OS));
    launcher
        .arg(url)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let (finished, status) = mpsc::channel();
    // Some launchers run for the browser's lifetime. Reap the launcher off the
    // callback thread, whilst still reporting an immediate launch failure.
    // A thread that cannot start drops the sender with its closure, so the
    // receiver below sees a disconnection and reports the launch as failed.
    let _ = std::thread::Builder::new().spawn(move || {
        let opened = launcher.status().is_ok_and(|exit| exit.success());
        let _ = finished.send(opened);
    });
    matches!(
        status.recv_timeout(Duration::from_millis(500)),
        Ok(true) | Err(RecvTimeoutError::Timeout)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_setup_failures_name_the_callback_address() {
        for point in ["socket", "reuse_address", "nonblocking"] {
            let config = CallbackConfig {
                host: "localhost".into(),
                port: 0,
                path: "/callback".into(),
            };
            let _hook = crate::faults::install(move |at, _| {
                if at == point {
                    Err(std::io::Error::other("injected"))
                } else {
                    Ok(())
                }
            });
            let error = bind(&config).err().unwrap();
            assert!(
                error.stderr.starts_with(
                    "error: cannot listen on localhost:0 for the OAuth callback (injected). "
                ),
                "{point}: {}",
                error.stderr
            );
        }
    }

    #[test]
    fn unavailable_random_bytes_stop_authorisation_before_any_request() {
        let scratch = crate::testing::Scratch::new();
        let session = TokenSession::new(&scratch.0.join("token.json")).unwrap();
        let http = crate::http::NativeHttp::new(&crate::config::Environment::isolated()).unwrap();
        let credentials = Credentials {
            id: "synthetic-client".into(),
            secret: "synthetic-secret".into(),
        };
        let _hook = crate::faults::install(|point, _| {
            assert_eq!(point, "random");
            Err(std::io::Error::other("injected"))
        });
        let error = authorise(
            &http,
            &session,
            &credentials,
            "http://localhost:8400/callback",
        )
        .err()
        .unwrap();
        assert_eq!(
            error.stderr.trim_end(),
            "error: secure random bytes unavailable"
        );
        assert!(!scratch.0.join("token.json").exists());
    }

    #[cfg(windows)]
    #[test]
    fn windows_exclusive_address_reports_the_native_socket_error() {
        use windows_sys::Win32::Networking::WinSock::{INVALID_SOCKET, WSAENOTSOCK};

        // Initialise Winsock through socket2 before calling the native wrapper.
        let _socket =
            socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
        let config = callback_config("http://localhost:8400/callback").unwrap();
        let failure = set_exclusive_address(INVALID_SOCKET, &config).unwrap_err();
        let expected = bind_error(&config, std::io::Error::from_raw_os_error(WSAENOTSOCK));
        assert_eq!(failure.code, expected.code);
        assert_eq!(failure.stderr, expected.stderr);
    }

    #[cfg(not(windows))]
    #[test]
    fn browser_launcher_selects_the_command_for_each_platform() {
        assert_eq!(browser_launcher("macos"), "open");
        assert_eq!(browser_launcher("linux"), "xdg-open");
    }

    #[cfg(windows)]
    #[test]
    fn windows_browser_launcher_reports_a_missing_target() {
        let scratch = crate::testing::Scratch::new();
        let missing = scratch.0.join("missing-target.exe");
        assert!(!missing.exists());
        assert!(!open_browser(missing.to_str().unwrap()));
    }

    #[test]
    fn permission_denied_callback_bind_explains_the_registration_fix() {
        let config = callback_config("http://localhost/callback").unwrap();
        let error = std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "fabricated callback bind refusal",
        );
        let failure = bind_error(&config, error);
        assert_eq!(failure.code, 1);
        assert!(failure.stdout.is_empty());
        assert_eq!(
            failure.stderr,
            "error: not permitted to listen on localhost:80 for the OAuth callback (fabricated callback bind refusal). Ports below 1024 usually need elevated rights, and a redirect URI with no port uses 80. Point XERO_REDIRECT_URI at a port such as 8400 and add the same URI to the app at developer.xero.com.\n"
        );
    }

    #[test]
    fn configuration_checks_the_parsed_host_and_final_path_segment() {
        for (uri, diagnostic) in [
            ("http://user@/callback", "must include a host"),
            (
                r"http://example.invalid\@localhost/callback",
                "must use localhost",
            ),
        ] {
            assert!(
                callback_config(uri)
                    .unwrap_err()
                    .stderr
                    .contains(diagnostic)
            );
        }
        assert_eq!(
            callback_config(
                " \tHTTP://LOCALHOST:8400/before;keep/callback;discard?ignored=1#fragment"
            )
            .unwrap(),
            CallbackConfig {
                host: "localhost".into(),
                port: 8400,
                path: "/before;keep/callback".into(),
            }
        );
    }

    fn exchange_request(request: Vec<u8>) -> (Option<Callback>, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let peer = std::thread::spawn(move || {
            client.write_all(&request).unwrap();
            client.shutdown(std::net::Shutdown::Write).unwrap();
            let mut response = String::new();
            client.read_to_string(&mut response).unwrap();
            response
        });
        let (mut server, _) = listener.accept().unwrap();
        let callback = receive(
            &mut server,
            &CallbackConfig {
                host: "localhost".into(),
                port: 0,
                path: "/callback".into(),
            },
            Duration::from_secs(2),
            Duration::from_secs(5),
        );
        // Drain only after the production parser decides, so refusal cannot race
        // the peer's write or discard its response through a TCP reset.
        server.read_to_end(&mut Vec::new()).unwrap();
        drop(server);
        (callback, peer.join().unwrap())
    }

    #[test]
    fn callback_request_line_and_header_limits_accept_the_boundary_only() {
        let prefix = "GET /callback?code=fabricated&padding=";
        let suffix = " HTTP/1.1\r\n";
        for length in [65536, 65537] {
            let padding = "x".repeat(length - prefix.len() - suffix.len());
            let request = format!("{prefix}{padding}{suffix}\r\n");
            let (callback, response) = exchange_request(request.into_bytes());
            if length == 65536 {
                assert_eq!(callback.unwrap().code.as_deref(), Some("fabricated"));
                assert!(response.starts_with("HTTP/1.0 200 OK\r\n"));
            } else {
                assert!(callback.is_none());
                assert!(response.is_empty());
            }
        }
        for count in [99, 100] {
            let headers = "X-Fabricated: header\r\n".repeat(count);
            let request = format!("GET /callback?code=fabricated HTTP/1.1\r\n{headers}\r\n");
            let (callback, response) = exchange_request(request.into_bytes());
            if count == 99 {
                assert_eq!(callback.unwrap().code.as_deref(), Some("fabricated"));
                assert!(response.starts_with("HTTP/1.0 200 OK\r\n"));
            } else {
                assert!(callback.is_none());
                assert!(response.is_empty());
            }
        }
    }

    #[test]
    fn callback_normalises_target_parts_and_reports_provider_denial() {
        let (callback, response) = exchange_request(
            b"GET //callback;ignored?unused=value&error=access_denied&state=fabricated#ignored HTTP/1.1\r\n\r\n"
                .to_vec(),
        );
        let callback = callback.unwrap();
        assert_eq!(callback.code, None);
        assert_eq!(callback.error.as_deref(), Some("access_denied"));
        assert_eq!(callback.state.as_deref(), Some("fabricated"));
        assert!(response.starts_with("HTTP/1.0 200 OK\r\n"));
        assert!(response.contains("Authorisation was not completed."));
        assert!(!response.contains("<h3>Authorised."));
        assert!(
            verify_callback(&callback, "fabricated")
                .unwrap_err()
                .stderr
                .contains("'access_denied'")
        );
    }

    #[test]
    fn malformed_callback_request_lines_are_refused() {
        for request in [
            b"GET\r\n\r\n".as_slice(),
            b"GET /callback HTTP/1.1 extra\r\n\r\n",
            b"GET /callback HTTP/1\r\n\r\n",
            b"GET /callback HTTP/.1\r\n\r\n",
            b"GET /callback HTTP/1.\r\n\r\n",
            b"GET /callback HTTP/1.x\r\n\r\n",
            b"GET /callback HTTP/00000000001.0\r\n\r\n",
            b"GET /callback HTTP/2.0\r\n\r\n",
        ] {
            let (callback, response) = exchange_request(request.to_vec());
            assert!(callback.is_none(), "{request:?}");
            assert!(response.is_empty(), "{request:?}");
        }
    }

    #[test]
    fn expired_connection_budget_refuses_even_a_ready_callback() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .write_all(b"GET /callback?code=fabricated HTTP/1.1\r\n\r\n")
            .unwrap();
        let (mut server, _) = listener.accept().unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        assert_eq!(server.peek(&mut [0]).unwrap(), 1);
        assert!(
            receive(
                &mut server,
                &CallbackConfig {
                    host: "localhost".into(),
                    port: 0,
                    path: "/callback".into(),
                },
                Duration::from_secs(2),
                Duration::ZERO,
            )
            .is_none()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_shutdown_listener_reports_failure_without_a_callback() {
        let config = CallbackConfig {
            host: "localhost".into(),
            port: 0,
            path: "/callback".into(),
        };
        let listener = bind(&config).unwrap();
        socket2::SockRef::from(&listener)
            .shutdown(std::net::Shutdown::Both)
            .unwrap();
        let failure = wait_with_budgets(
            &listener,
            &config,
            Duration::from_secs(1),
            Duration::from_millis(50),
            Duration::from_millis(100),
        )
        .unwrap_err();
        assert!(
            failure
                .stderr
                .starts_with("error: OAuth callback listener failed (")
        );
        assert!(failure.stderr.ends_with("); nothing was saved.\n"));
    }

    #[test]
    fn configuration_and_state_refuse_wrong_boundaries() {
        assert_eq!(
            callback_config("http://localhost/callback").unwrap().port,
            80
        );
        for uri in [
            "https://localhost/callback",
            "http://example.com/callback",
            "http://localhost:0/callback",
            "http://localhost:65536/callback",
        ] {
            assert!(callback_config(uri).is_err(), "{uri}");
        }
        let callback = Callback {
            code: Some("synthetic-code".into()),
            error: Some("access_denied".into()),
            state: Some("wrong".into()),
        };
        assert!(
            verify_callback(&callback, "right")
                .unwrap_err()
                .stderr
                .starts_with("State mismatch")
        );
    }
    #[test]
    fn bounded_silent_connection_and_exclusive_port() {
        let config = CallbackConfig {
            host: "localhost".into(),
            port: 0,
            path: "/callback".into(),
        };
        let listener = bind(&config).unwrap();
        let address = listener.local_addr().unwrap();
        let config = CallbackConfig {
            port: address.port(),
            ..config
        };
        assert!(bind(&config).is_err());
        let _silent = TcpStream::connect(address).unwrap();
        let start = Instant::now();
        assert!(
            wait_with_budgets(
                &listener,
                &config,
                Duration::from_millis(50),
                Duration::from_millis(60),
                Duration::from_millis(100)
            )
            .is_err()
        );
        assert!(start.elapsed() < Duration::from_secs(1));
    }
    fn receive_request(request: &[u8]) -> Option<Callback> {
        let config = CallbackConfig {
            host: "localhost".into(),
            port: 0,
            path: "/callback".into(),
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client.write_all(request).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        receive(
            &mut server,
            &config,
            Duration::from_millis(50),
            Duration::from_millis(100),
        )
    }
    #[test]
    fn callback_query_uses_first_nonblank_value_and_ignores_unrelated_requests() {
        let callback=receive_request(b"GET /callback?code=&code=synthetic%2Bcode&code=other&state=synthetic+state HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        assert_eq!(callback.code.as_deref(), Some("synthetic+code"));
        assert_eq!(callback.state.as_deref(), Some("synthetic state"));
        assert!(receive_request(b"GET /favicon.ico?code=synthetic HTTP/1.1\r\n\r\n").is_none());
        assert!(receive_request(b"POST /callback?code=synthetic HTTP/1.1\r\n\r\n").is_none());
        assert!(receive_request(b"GET /callback?code=synthetic HTTP/2.0\r\n\r\n").is_none());
        assert!(receive_request(b"GET /callback?code=synthetic bad-version\r\n\r\n").is_none());
        assert!(receive_request(b"GET /callback?code=synthetic\r\n").is_some());
    }
    #[test]
    fn dribbling_peer_cannot_extend_the_absolute_connection_budget() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let drip = std::thread::spawn(move || {
            for byte in b"GET /callback?code=synthetic HTTP/1.1\r\n\r\n" {
                if client.write_all(&[*byte]).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let (mut server, _) = listener.accept().unwrap();
        let start = Instant::now();
        assert!(
            receive(
                &mut server,
                &CallbackConfig {
                    host: "localhost".into(),
                    port: 0,
                    path: "/callback".into()
                },
                Duration::from_millis(60),
                Duration::from_millis(100)
            )
            .is_none()
        );
        assert!(start.elapsed() < Duration::from_millis(400));
        drop(server);
        drip.join().unwrap();
    }
}
