// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! The HTTP seam is synchronous to callers; connect and read timeouts are separate.
use crate::{
    Failure, Result,
    pyjson::{self, Json},
    tokens::TokenSession,
};
use std::{borrow::Cow, time::Duration};

pub const TOKEN_URL: &str = "https://identity.xero.com/connect/token";
pub const CONNECTIONS_URL: &str = "https://api.xero.com/connections";
pub const REPORT_URL: &str = "https://api.xero.com/api.xro/2.0/Reports/TrialBalance";
pub const ORGANISATION_URL: &str = "https://api.xero.com/api.xro/2.0/Organisation";

pub struct Credentials {
    pub id: String,
    pub secret: String,
}

pub struct Response {
    pub status: u16,
    pub body: String,
    pub retry_after: Option<String>,
}

pub trait Http {
    fn post(&self, url: &str, credentials: &Credentials, form: &[(&str, &str)])
    -> Result<Response>;
    fn get(
        &self,
        url: &str,
        access_token: &str,
        tenant_id: Option<&str>,
        query: &[(&str, &str)],
    ) -> Result<Response>;
}

pub struct NativeHttp {
    client: reqwest::Client,
    /// Follows no redirect: a 307 or 308 would re-send the token form to the target.
    token_client: reqwest::Client,
    runtime: tokio::runtime::Runtime,
}

fn certificates(custom: Option<&std::path::Path>) -> Result<Vec<reqwest::Certificate>> {
    let (roots, parse_error) = if let Some(path) = custom {
        let roots = std::fs::read(path).map_err(|_| {
            Failure::message(
                "error: the configured TLS CA bundle cannot be read; no Xero request was made.",
            )
        })?;
        (
            Cow::Owned(roots),
            "error: the configured TLS CA bundle is malformed; no Xero request was made.",
        )
    } else {
        (
            Cow::Borrowed(include_bytes!("../data/cacert.pem").as_slice()),
            "error: bundled Xero TLS roots are unreadable",
        )
    };
    let certificates =
        reqwest::Certificate::from_pem_bundle(&roots).map_err(|_| Failure::message(parse_error))?;
    if certificates.is_empty() {
        return Err(Failure::message(
            "error: the TLS CA bundle contains no certificates; no Xero request was made.",
        ));
    }
    Ok(certificates)
}

fn client_with_roots(
    builder: reqwest::ClientBuilder,
    custom: Option<&std::path::Path>,
) -> Result<reqwest::Client> {
    builder
        .tls_certs_only(certificates(custom)?)
        .build()
        .map_err(|e| {
            let context = if custom.is_some() {
                " using the configured TLS CA bundle"
            } else {
                ""
            };
            Failure::message(format!(
                "error: could not initialise the Xero HTTP client{context} ({e})"
            ))
        })
}

impl NativeHttp {
    pub fn new(environment: &crate::config::Environment) -> Result<Self> {
        Self::build(environment, true)
    }

    #[cfg(test)]
    fn allowing_http(environment: &crate::config::Environment) -> Result<Self> {
        Self::build(environment, false)
    }

    fn build(environment: &crate::config::Environment, https_only: bool) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let runtime = runtime.map_err(|e| Failure::message(e.to_string()))?;
        let (client, token_client) = {
            let _entered = runtime.enter();
            let configured_roots = environment
                .process_only("REQUESTS_CA_BUNDLE")
                .filter(|v| !v.is_empty())
                .or_else(|| {
                    environment
                        .process_only("CURL_CA_BUNDLE")
                        .filter(|v| !v.is_empty())
                })
                .map(|path| crate::pypath::encode_os(&path));
            let build = |redirect| {
                // Proxies come from reqwest's process-environment default, never the cwd .env.
                let builder = reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(30))
                    .read_timeout(Duration::from_secs(30))
                    .retry(reqwest::retry::never())
                    .redirect(redirect)
                    .https_only(https_only)
                    .http1_only()
                    .user_agent("python-requests/2.34.2");
                #[cfg(test)]
                let builder = if environment.is_isolated() {
                    builder.no_proxy()
                } else {
                    builder
                };
                client_with_roots(
                    builder,
                    configured_roots.as_deref().map(std::path::Path::new),
                )
            };
            (
                build(reqwest::redirect::Policy::limited(30))?,
                build(reqwest::redirect::Policy::none())?,
            )
        };
        Ok(Self {
            client,
            token_client,
            runtime,
        })
    }

    fn send(&self, builder: reqwest::RequestBuilder) -> Result<Response> {
        self.send_with(builder, false)
    }

    /// `refuse_redirect` turns any 3xx answer into an error naming its redacted target.
    fn send_with(
        &self,
        builder: reqwest::RequestBuilder,
        refuse_redirect: bool,
    ) -> Result<Response> {
        self.runtime.block_on(async {
            let response = builder.send().await.map_err(transport)?;
            let status = response.status().as_u16();
            if refuse_redirect && response.status().is_redirection() {
                let target = response
                    .headers()
                    .get("Location")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| response.url().join(v).ok())
                    .map(|url| crate::redact::url(url.as_str()))
                    .map_or_else(String::new, |url| format!(" to {url}"));
                return Err(Failure::message(format!(
                    "error: the Xero token endpoint answered HTTP {status}{target}; the redirect was not followed and nothing was sent there."
                )));
            }
            let retry_after = response
                .headers()
                .get("Retry-After")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let body = response.text().await.map_err(transport)?;
            Ok(Response {
                status,
                body,
                retry_after,
            })
        })
    }
}

/// After a redirect the error's URL is the server's choice, so its password and
/// parameter values are redacted before it is shown.
fn transport(error: reqwest::Error) -> Failure {
    let url = error.url().map(|url| crate::redact::url(url.as_str()));
    let target = url.map_or_else(String::new, |url| format!(" for url ({url})"));
    Failure::message(format!(
        "error: could not reach Xero ({}{target}) - re-run later.",
        error.without_url()
    ))
}

impl Http for NativeHttp {
    fn post(
        &self,
        url: &str,
        credentials: &Credentials,
        form: &[(&str, &str)],
    ) -> Result<Response> {
        self.send_with(
            self.token_client
                .post(url)
                .basic_auth(&credentials.id, Some(&credentials.secret))
                .form(form),
            true,
        )
    }
    fn get(
        &self,
        url: &str,
        access_token: &str,
        tenant_id: Option<&str>,
        query: &[(&str, &str)],
    ) -> Result<Response> {
        let mut request = self
            .client
            .get(url)
            .bearer_auth(access_token)
            .header("Accept", "application/json")
            .query(query);
        if let Some(tenant) = tenant_id.filter(|s| !s.is_empty()) {
            request = request.header("Xero-tenant-id", tenant);
        }
        self.send(request)
    }
}

fn status(response: &Response, url: &str) -> Result<()> {
    if response.status < 400 {
        return Ok(());
    }
    Err(Failure::message(format!(
        "error: Xero returned HTTP {} for {url}.",
        response.status
    )))
}

pub fn exchange(
    http: &impl Http,
    credentials: &Credentials,
    code: &str,
    redirect: &str,
) -> Result<Json> {
    let response = http.post(
        TOKEN_URL,
        credentials,
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect),
        ],
    )?;
    if response.status == 400 && response.body.contains("invalid_grant") {
        return Err(Failure::message(
            "Xero rejected the authorisation code (already used or expired). Nothing was saved. Run again and complete the consent promptly.",
        ));
    }
    if response.status == 401 {
        return Err(Failure::message(
            "Xero rejected this app's credentials when exchanging the authorisation code (HTTP 401). Check XERO_CLIENT_ID and XERO_CLIENT_SECRET in .env against the app at developer.xero.com. Nothing was saved.",
        ));
    }
    status(&response, TOKEN_URL)?;
    pyjson::loads_response(&response.body).map_err(|_| {
        Failure::message("error: Xero returned a non-JSON token response. Nothing was saved.")
    })
}

pub fn refresh(http: &impl Http, credentials: &Credentials, refresh_token: &str) -> Result<Json> {
    let response = http.post(
        TOKEN_URL,
        credentials,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
        ],
    )?;
    if response.status == 400 && response.body.contains("invalid_grant") {
        return Err(Failure::message(
            "Refresh token rejected (already used or expired). Re-authorise with: xero-tb-auth",
        ));
    }
    if response.status == 401 {
        return Err(Failure::message(
            "Xero rejected this app's credentials when refreshing the token (HTTP 401). Check XERO_CLIENT_ID and XERO_CLIENT_SECRET in .env against the app at developer.xero.com; token.json was left as it was.",
        ));
    }
    status(&response, TOKEN_URL)?;
    pyjson::loads_response(&response.body).map_err(|_| Failure::message("error: Xero returned a non-JSON token response; the existing token cache was left untouched."))
}

pub fn retry_after(value: Option<&str>, now: jiff::Timestamp) -> u64 {
    let Some(value) = value else {
        return 5;
    };
    let value = crate::pytext::strip(value);
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        let digits = value.trim_start_matches('0');
        if digits.len() > 5 {
            return 86400;
        }
        return digits.parse::<u64>().unwrap_or(0).min(86400);
    }
    let parsed = crate::http_date::parse(value);
    match parsed {
        Some(time) => {
            // Whole milliseconds since the epoch, rounded down for an instant before it.
            let milliseconds = time.as_millis() - now.as_nanosecond().div_euclid(1_000_000);
            if milliseconds <= 0 {
                0
            } else {
                (milliseconds as u64).div_ceil(1000).min(86400)
            }
        }
        None => 5,
    }
}

pub fn api_get(
    http: &impl Http,
    session: &TokenSession,
    credentials: &Credentials,
    url: &str,
    tenant: Option<&str>,
    query: &[(&str, &str)],
) -> Result<Json> {
    api_get_or_refuse(http, session, credentials, url, tenant, query, None)
}

/// `api_get`, reporting `refused` instead when Xero still answers 401 after a forced
/// refresh or answers 403: what a token without the endpoint's scope receives.
pub fn api_get_or_refuse(
    http: &impl Http,
    session: &TokenSession,
    credentials: &Credentials,
    url: &str,
    tenant: Option<&str>,
    query: &[(&str, &str)],
    refused: Option<&str>,
) -> Result<Json> {
    let token = |forced| {
        session.access_token(forced, |refresh_token| {
            refresh(http, credentials, refresh_token)
        })
    };
    let mut access = token(false)?;
    let (mut refreshed, mut waited, mut wait) = (false, false, 0);
    loop {
        let response = http.get(url, &access, tenant, query)?;
        if response.status == 429 {
            if waited {
                return Err(Failure::message(format!(
                    "error: Xero is still rate limiting after a {wait}s wait - re-run later."
                )));
            }
            wait = retry_after(response.retry_after.as_deref(), jiff::Timestamp::now());
            if wait > 60 {
                let asked = crate::amount::shown(response.retry_after.as_deref().unwrap_or("None"));
                let reset = (jiff::ZonedDateTime::now()
                    + jiff::SignedDuration::from_secs(wait as i64))
                .strftime("%Y-%m-%dT%H:%M:%S%:z");
                return Err(Failure::message(format!(
                    "error: Xero rate limit hit and sent Retry-After: {asked}, over the 60s cap this script will sleep for. The limit resets at or after {reset} - re-run after that (computed from the clamped {wait}s wait; the real reset may be later)."
                )));
            }
            std::thread::sleep(Duration::from_secs(wait));
            waited = true;
            continue;
        }
        if response.status == 401 && !refreshed {
            access = token(true)?;
            refreshed = true;
            continue;
        }
        if let Some(refused) = refused.filter(|_| matches!(response.status, 401 | 403)) {
            return Err(Failure::message(refused));
        }
        if response.status == 401 {
            return Err(Failure::message(
                "Xero rejected the access token even after a forced refresh. Re-authorise with: xero-tb-auth",
            ));
        }
        status(&response, url)?;
        return pyjson::loads_response(&response.body)
            .map_err(|_| Failure::message("error: Xero returned a non-JSON API response."));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Scratch;
    use std::{cell::RefCell, collections::VecDeque};
    struct Scripted {
        replies: RefCell<VecDeque<Response>>,
        posts: RefCell<Vec<String>>,
        gets: RefCell<Vec<String>>,
        session: TokenSession,
        /// A single-use reply for the next token POST, and the form it carried.
        next_reply: RefCell<Option<Response>>,
        form: RefCell<Vec<(String, String)>>,
    }
    fn pair(access: &str, refresh: &str) -> Json {
        Json::object([
            ("access_token", Json::str(access)),
            ("refresh_token", Json::str(refresh)),
            ("expires_in", Json::int(1800)),
        ])
    }
    fn response(status: u16, body: &str, retry: Option<&str>) -> Response {
        Response {
            status,
            body: body.into(),
            retry_after: retry.map(str::to_owned),
        }
    }
    fn credentials() -> Credentials {
        Credentials {
            id: "synthetic-id".into(),
            secret: "synthetic-secret".into(),
        }
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one table of token endpoint refusals"
    )]
    fn token_endpoint_refusals_are_reported_without_replaying_single_use_inputs() {
        for authorization in [false, true] {
            for (status, body, message) in [
                (400, "invalid_grant", "rejected"),
                (401, "{}", "app's credentials"),
                (503, "{}", "HTTP 503"),
                (200, "not JSON", "non-JSON token response"),
            ] {
                let scratch = Scratch::new();
                let endpoint = Scripted::new(&scratch.0.join("token.json"), Vec::new());
                *endpoint.next_reply.borrow_mut() = Some(response(status, body, None));
                let result = if authorization {
                    exchange(
                        &endpoint,
                        &credentials(),
                        "synthetic-code",
                        "http://localhost:8400/callback",
                    )
                } else {
                    refresh(&endpoint, &credentials(), "synthetic-refresh")
                };
                let failure = result.unwrap_err();
                assert!(failure.stderr.contains(message));
                assert!(endpoint.next_reply.borrow().is_none());
                assert!(
                    endpoint.posts.borrow().is_empty(),
                    "the token POST was replayed"
                );
                assert!(endpoint.gets.borrow().is_empty());
                let form = endpoint.form.borrow();
                assert!(
                    form.contains(&(
                        "grant_type".into(),
                        if authorization {
                            "authorization_code"
                        } else {
                            "refresh_token"
                        }
                        .into()
                    ))
                );
                assert!(
                    form.contains(&(
                        if authorization {
                            "code"
                        } else {
                            "refresh_token"
                        }
                        .into(),
                        if authorization {
                            "synthetic-code"
                        } else {
                            "synthetic-refresh"
                        }
                        .into()
                    ))
                );
                if authorization {
                    assert!(form.contains(&(
                        "redirect_uri".into(),
                        "http://localhost:8400/callback".into()
                    )));
                }
            }
        }
    }
    impl Scripted {
        fn new(path: &std::path::Path, replies: Vec<Response>) -> Self {
            let session = TokenSession::new(path).unwrap();
            session
                .save(&pair("synthetic-before-access", "synthetic-before-refresh"))
                .unwrap();
            Self {
                replies: RefCell::new(replies.into()),
                posts: RefCell::new(Vec::new()),
                gets: RefCell::new(Vec::new()),
                session,
                next_reply: RefCell::new(None),
                form: RefCell::new(Vec::new()),
            }
        }
    }
    impl Http for Scripted {
        fn post(&self, url: &str, creds: &Credentials, form: &[(&str, &str)]) -> Result<Response> {
            assert_eq!(url, TOKEN_URL);
            assert_eq!(creds.id, "synthetic-id");
            assert_eq!(creds.secret, "synthetic-secret");
            *self.form.borrow_mut() = form
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            // A scripted token reply is used once; a replayed POST falls through
            // to the refresh below, which the refusal tests would notice.
            if let Some(reply) = self.next_reply.borrow_mut().take() {
                return Ok(reply);
            }
            assert!(form.contains(&("grant_type", "refresh_token")));
            let refresh = form.iter().find(|(k, _)| *k == "refresh_token").unwrap().1;
            self.posts.borrow_mut().push(refresh.into());
            Ok(response(
                200,
                &pyjson::canonical(&pair("synthetic-after-access", "synthetic-after-refresh")),
                None,
            ))
        }
        fn get(
            &self,
            url: &str,
            access: &str,
            tenant: Option<&str>,
            query: &[(&str, &str)],
        ) -> Result<Response> {
            assert_eq!(url, REPORT_URL);
            assert_eq!(tenant, Some("synthetic-tenant"));
            assert_eq!(query, [("date", "2026-06-30")]);
            let persisted = self.session.load().unwrap();
            assert!(persisted.at("access_token").is_str(access));
            self.gets.borrow_mut().push(access.into());
            Ok(self
                .replies
                .borrow_mut()
                .pop_front()
                .expect("no extra HTTP call"))
        }
    }
    fn scripted_get(http: &Scripted) -> Result<Json> {
        api_get(
            http,
            &http.session,
            &credentials(),
            REPORT_URL,
            Some("synthetic-tenant"),
            &[("date", "2026-06-30")],
        )
    }

    #[test]
    fn trial_balance_fetch_propagates_the_http_refusal_without_replaying_it() {
        let scratch = Scratch::new();
        let http = Scripted::new(
            &scratch.0.join("token.json"),
            vec![response(403, "fabricated response body", None)],
        );
        let tenant = Json::object([("tenantId", Json::str("synthetic-tenant"))]);
        let failure = crate::export::fetch_rows(
            &http,
            &http.session,
            &credentials(),
            &tenant,
            "2026-06-30",
            false,
        )
        .unwrap_err();
        assert_eq!(
            failure,
            Failure::message(format!("error: Xero returned HTTP 403 for {REPORT_URL}."))
        );
        assert_eq!(&*http.gets.borrow(), &["synthetic-before-access"]);
        assert!(http.posts.borrow().is_empty());
    }

    #[test]
    fn retry_header_grammar_and_clamp() {
        let now = jiff::Timestamp::from_second(1780000000).unwrap();
        for (text, expected) in [
            ("0", 0),
            ("000010", 10),
            ("1_0", 5),
            ("+7", 5),
            ("٧", 5),
            ("999999999999999999999999", 86400),
        ] {
            assert_eq!(retry_after(Some(text), now), expected);
        }
        assert_eq!(retry_after(None, now), 5);
    }

    #[test]
    fn retry_headers_preserve_legacy_dates_and_refuse_invalid_dates() {
        let now = jiff::Timestamp::from_second(784111733).unwrap();
        for (header, seconds) in [
            ("Sun, 06 Nov 1994 08:49:37 GMT", 44),
            ("Sun,06 Nov 1994 08:49:37 GMT", 44),
            ("06 Nov 1994 09:49:37+0100", 44),
            ("06 Nov 1994 07:49:37-0100", 44),
            ("06 Nov GMT 08:49:37 1994", 44),
            ("06 Nov 1994 08.49.37 GMT", 44),
            ("06 Nov 1994 08:49:37:00 GMT", 5),
            ("06 Nov 10000 08:49:37 GMT", 5),
            ("06 Nov 1994 08:49 GMT", 7),
            ("06 Nov 1994 08:49:37 -2400", 5),
            ("06 Nov 1994 08:49:37 -2359", 86384),
        ] {
            assert_eq!(retry_after(Some(header), now), seconds, "{header}");
        }
    }

    #[test]
    fn retry_dates_count_whole_milliseconds_up_to_the_end_of_9999() {
        let at = |second, nanosecond| jiff::Timestamp::new(second, nanosecond).unwrap();
        for (header, now, seconds) in [
            // Half a millisecond before the epoch counts as one whole millisecond.
            ("Thu, 01 Jan 1970 00:00:00 GMT", at(-1, 999_500_000), 1),
            ("Thu, 01 Jan 1970 00:00:00 GMT", at(0, 0), 0),
            (
                "Sun, 06 Nov 1994 08:49:37 GMT",
                at(784111776, 999_500_000),
                1,
            ),
            ("Fri, 31 Dec 9999 23:59:59 -2359", at(1780000000, 0), 86400),
        ] {
            assert_eq!(retry_after(Some(header), now), seconds, "{header}");
        }
    }

    #[test]
    fn a_non_json_api_response_is_refused() {
        let scratch = Scratch::new();
        let http = Scripted::new(
            &scratch.0.join("token.json"),
            vec![response(200, "not JSON", None)],
        );
        assert_eq!(
            scripted_get(&http).unwrap_err().stderr.trim_end(),
            "error: Xero returned a non-JSON API response."
        );
    }

    #[test]
    fn long_rate_limit_names_the_reset_in_local_time_to_the_second() {
        let scratch = Scratch::new();
        let http = Scripted::new(
            &scratch.0.join("token.json"),
            vec![response(429, "", Some("86400"))],
        );
        let expected = jiff::Timestamp::now() + jiff::SignedDuration::from_secs(86400);
        let stderr = scripted_get(&http).unwrap_err().stderr;
        let reset = stderr
            .split("resets at or after ")
            .nth(1)
            .and_then(|rest| rest.split(" - re-run").next())
            .unwrap();
        // RFC 3339 with whole seconds and a numeric offset, never Z or a zone name.
        let bytes = reset.as_bytes();
        assert!(
            reset.len() == 25 && matches!(bytes[19], b'+' | b'-') && bytes[22] == b':',
            "{reset}"
        );
        let instant: jiff::Timestamp = reset.parse().unwrap();
        let local = instant.to_zoned_datetime(jiff::tz::TimeZone::system());
        assert_eq!(&reset[19..], local.strftime("%:z").to_string());
        assert!(instant.duration_since(expected).abs() < jiff::SignedDuration::from_secs(60));
    }

    #[test]
    fn one_rate_retry_and_one_forced_refresh_use_the_persisted_pair() {
        let scratch = Scratch::new();
        let http = Scripted::new(
            &scratch.0.join("token.json"),
            vec![
                response(429, "", Some("0")),
                response(401, "", None),
                response(200, "{\"ok\":true}", None),
            ],
        );
        assert!(matches!(
            scripted_get(&http).unwrap().at("ok"),
            Json::Bool(true)
        ));
        assert_eq!(*http.posts.borrow(), ["synthetic-before-refresh"]);
        assert_eq!(
            *http.gets.borrow(),
            [
                "synthetic-before-access",
                "synthetic-before-access",
                "synthetic-after-access"
            ]
        );
    }
    #[test]
    fn repeated_refusals_and_long_rate_limit_do_not_replay_forever() {
        let scratch = Scratch::new();
        for (index, replies, gets, posts) in [
            (
                0,
                vec![response(429, "", Some("0")), response(429, "", Some("0"))],
                2,
                0,
            ),
            (1, vec![response(429, "", Some("86400"))], 1, 0),
            (
                2,
                vec![response(401, "", None), response(401, "", None)],
                2,
                1,
            ),
        ] {
            let directory = scratch.0.join(index.to_string());
            std::fs::create_dir(&directory).unwrap();
            let http = Scripted::new(&directory.join("token.json"), replies);
            assert!(scripted_get(&http).is_err());
            assert_eq!(http.gets.borrow().len(), gets);
            assert_eq!(http.posts.borrow().len(), posts);
        }
    }
    #[test]
    fn configured_ca_bundle_refusals_distinguish_read_parse_and_empty() {
        let scratch = Scratch::new();
        let roots = scratch.0.join("synthetic-roots.pem");
        assert_eq!(
            certificates(Some(&roots)).err(),
            Some(Failure::message(
                "error: the configured TLS CA bundle cannot be read; no Xero request was made.",
            ))
        );
        for (contents, diagnostic) in [
            (
                "-----BEGIN CERTIFICATE-----\n!!\n-----END CERTIFICATE-----\n",
                "error: the configured TLS CA bundle is malformed; no Xero request was made.",
            ),
            (
                "",
                "error: the TLS CA bundle contains no certificates; no Xero request was made.",
            ),
        ] {
            std::fs::write(&roots, contents).unwrap();
            assert_eq!(
                certificates(Some(&roots)).err(),
                Some(Failure::message(diagnostic))
            );
        }
    }

    #[test]
    fn xero_client_refuses_invalid_certificates_with_a_bundle_diagnostic() {
        let scratch = Scratch::new();
        let roots = scratch.0.join("synthetic-roots.pem");
        std::fs::write(
            &roots,
            "-----BEGIN CERTIFICATE-----\nAA==\n-----END CERTIFICATE-----\n",
        )
        .unwrap();
        assert_eq!(certificates(Some(&roots)).unwrap().len(), 1);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let error =
            client_with_roots(reqwest::Client::builder().no_proxy(), Some(&roots)).unwrap_err();
        assert_eq!(
            error,
            Failure::message(
                "error: could not initialise the Xero HTTP client using the configured TLS CA bundle (builder error)"
            )
        );
    }

    #[test]
    fn xero_client_build_failure_with_bundled_roots_has_its_own_diagnostic() {
        let builder = reqwest::Client::builder()
            .no_proxy()
            .user_agent("invalid\nagent");
        let error = client_with_roots(builder, None).unwrap_err();
        assert_eq!(
            error,
            Failure::message("error: could not initialise the Xero HTTP client (builder error)")
        );
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one child process scenario with its checks"
    )]
    fn working_directory_dotenv_cannot_choose_tls_roots_or_a_proxy() {
        use std::{net::TcpListener, time::Instant};
        // Rerun in a child without process-level proxy, NO_PROXY, REQUEST_METHOD or CA
        // settings, so the runner's own environment cannot mask or fake a regression.
        const CHILD: &str = "XERO_TB_DOTENV_TRANSPORT_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child
                .args([
                    "--exact",
                    "http::tests::working_directory_dotenv_cannot_choose_tls_roots_or_a_proxy",
                ])
                .env(CHILD, "1");
            std::env::vars_os()
                .map(|(key, _)| key)
                .filter(|key| {
                    let name = key.to_string_lossy().to_ascii_uppercase();
                    name.ends_with("_PROXY")
                        || name.ends_with("_CA_BUNDLE")
                        || name == "REQUEST_METHOD"
                })
                .fold(&mut child, |child, key| child.env_remove(key));
            let output = child.output().unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{stdout}{stderr}"
            );
            return;
        }
        let scratch = Scratch::new();
        let settings = scratch.0.join("settings");
        for key in ["REQUESTS_CA_BUNDLE", "CURL_CA_BUNDLE"] {
            std::fs::write(&settings, format!("{key}=missing-synthetic-roots.pem\n")).unwrap();
            // Honouring the planted bundle would refuse to build the client.
            NativeHttp::new(&crate::config::Environment::load(&settings).unwrap()).unwrap();
        }
        let listener = || {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            listener
        };
        for (key, scheme) in [
            ("HTTP_PROXY", "http"),
            ("HTTPS_PROXY", "https"),
            ("ALL_PROXY", "https"),
        ] {
            let (proxy, target) = (listener(), listener());
            let address = target.local_addr().unwrap();
            let proxy_url = format!("http://{}", proxy.local_addr().unwrap());
            std::fs::write(&settings, format!("{key}={proxy_url}\n")).unwrap();
            let env = crate::config::Environment::load(&settings).unwrap();
            let http = if scheme == "http" {
                NativeHttp::allowing_http(&env).unwrap()
            } else {
                NativeHttp::new(&env).unwrap()
            };
            // The target accepts and drops the connection, so the request fails fast.
            let reached = std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut accepted = target.accept();
                while accepted
                    .as_ref()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
                    && Instant::now() < deadline
                {
                    std::thread::sleep(Duration::from_millis(5));
                    accepted = target.accept();
                }
                accepted.map(drop)
            });
            let _ = http.get(
                &format!("{scheme}://{address}/trial"),
                "synthetic-access",
                None,
                &[],
            );
            let reached = reached.join().unwrap();
            assert!(reached.is_ok(), "{key}: target accept failed: {reached:?}");
            assert_eq!(
                proxy.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock,
                "{key}: the request went through the planted proxy"
            );
        }
    }
    #[test]
    fn a_transport_error_redacts_the_url_a_redirect_chose() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
        };
        let http = NativeHttp::allowing_http(&crate::config::Environment::isolated()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let next = format!("http://{address}/next?code=ab&access_token=fake-access");
        let server = std::thread::spawn(move || {
            // A redirect carrying credentials, then a body cut short.
            for reply in [
                format!(
                    "HTTP/1.1 302 Found\r\nLocation: {next}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                ),
                "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n{}".into(),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(socket.try_clone().unwrap());
                let mut line = String::from("start");
                while !matches!(line.as_str(), "" | "\r\n") {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                }
                socket.write_all(reply.as_bytes()).unwrap();
            }
        });
        let failure = http
            .get(&format!("http://{address}/start"), "fake-bearer", None, &[])
            .err()
            .unwrap();
        server.join().unwrap();
        assert!(
            failure.stderr.ends_with(&format!(
                " for url (http://{address}/next?code=[REDACTED credential]&access_token=[REDACTED credential])) - re-run later.\n"
            )),
            "{}",
            failure.stderr
        );
        for secret in ["code=ab", "fake-access", "fake-bearer"] {
            assert!(!failure.stderr.contains(secret), "{}", failure.stderr);
        }
    }

    const FAKE_FORMS: [[(&str, &str); 2]; 2] = [
        [
            ("grant_type", "authorization_code"),
            ("code", "fake-auth-code"),
        ],
        [
            ("grant_type", "refresh_token"),
            ("refresh_token", "fake-refresh-token"),
        ],
    ];

    /// One token POST answered with `reply`: the call's result and the raw request.
    fn answer_token_post(reply: String, form: &[(&str, &str)]) -> (Result<Response>, String) {
        use std::{
            io::{BufRead, BufReader, Read, Write},
            net::TcpListener,
        };
        let http = NativeHttp::allowing_http(&crate::config::Environment::isolated()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let mut accepted = listener.accept();
            while accepted
                .as_ref()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(5));
                accepted = listener.accept();
            }
            let (mut socket, _) = accepted.expect("synthetic token accept");
            // Winsock inherits the listener's nonblocking mode on accept.
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let (mut request, mut line, mut length) = (String::new(), String::from("start"), 0);
            while !matches!(line.as_str(), "" | "\r\n") {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                request.push_str(&line);
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            request.push_str(&String::from_utf8(body).unwrap());
            socket.write_all(reply.as_bytes()).unwrap();
            request
        });
        let result = http.post(
            &format!("http://{address}/connect/token"),
            &credentials(),
            form,
        );
        (result, server.join().unwrap())
    }

    #[test]
    fn a_token_post_follows_no_redirect() {
        let elsewhere = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        elsewhere.set_nonblocking(true).unwrap();
        let target = format!("http://{}/collect", elsewhere.local_addr().unwrap());
        for form in FAKE_FORMS {
            let secret = form[1].1;
            for status in [301, 302, 303, 307, 308] {
                let (result, request) = answer_token_post(
                    format!(
                        "HTTP/1.1 {status} Moved\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    ),
                    &form,
                );
                assert!(result.is_err(), "{status} was not refused");
                assert_eq!(request.matches(secret).count(), 1, "{status}: {request}");
                assert_eq!(
                    elsewhere.accept().unwrap_err().kind(),
                    std::io::ErrorKind::WouldBlock,
                    "{status}: the redirect target was reached"
                );
            }
        }
    }

    #[test]
    fn a_refused_token_redirect_names_no_credential() {
        let query =
            "code=fake-auth-code&refresh_token=fake-refresh-token&client_secret=fake-client-secret";
        let masked = "code=[REDACTED credential]&refresh_token=[REDACTED credential]&client_secret=[REDACTED credential]";
        for form in FAKE_FORMS {
            for (location, shown) in [
                (
                    format!("Location: http://redirect.invalid/collect?{query}\r\n"),
                    format!(" to http://redirect.invalid/collect?{masked}"),
                ),
                (String::new(), String::new()),
            ] {
                let reply = format!(
                    "HTTP/1.1 307 Temporary Redirect\r\n{location}Content-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let failure = answer_token_post(reply, &form).0.err().unwrap();
                assert_eq!(
                    failure.stderr,
                    format!(
                        "error: the Xero token endpoint answered HTTP 307{shown}; the redirect was not followed and nothing was sent there.\n"
                    )
                );
            }
        }
    }

    #[test]
    fn a_refused_token_redirect_hides_a_password_in_any_location_form() {
        for location in [
            "//synthetic-user:fake-pw-q9@redirect.invalid/",
            "https:/synthetic-user:fake-pw-q9@redirect.invalid",
            r"https:\\synthetic-user:fake-pw-q9@redirect.invalid",
        ] {
            let reply = format!(
                "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let failure = answer_token_post(reply, &FAKE_FORMS[1]).0.err().unwrap();
            assert!(!failure.stderr.contains("fake-pw-q9"), "{}", failure.stderr);
            assert!(
                failure.stderr.contains(" to http")
                    && failure
                        .stderr
                        .contains(":[REDACTED credential]@redirect.invalid/;"),
                "{}",
                failure.stderr
            );
        }
        // A target that does not parse is left out.
        let reply = "HTTP/1.1 302 Found\r\nLocation: http://[fake-pw-q9\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let failure = answer_token_post(reply.into(), &FAKE_FORMS[1])
            .0
            .err()
            .unwrap();
        assert_eq!(
            failure.stderr,
            "error: the Xero token endpoint answered HTTP 302; the redirect was not followed and nothing was sent there.\n"
        );
    }

    #[test]
    fn a_retry_after_that_is_not_text_is_dropped() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
        };
        let http = NativeHttp::allowing_http(&crate::config::Environment::isolated()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
            }
            socket
                .write_all(b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: \xe9\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .unwrap();
        });
        let reply = http
            .send(http.client.get(format!("http://{address}/")))
            .unwrap();
        server.join().unwrap();
        assert_eq!(reply.status, 429);
        assert_eq!(reply.retry_after, None);
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one loopback request scenario and its checks"
    )]
    fn native_request_carries_headers_query_and_basic_auth_without_replaying_a_post() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
        };
        let environment = crate::config::Environment::isolated();
        let http = NativeHttp::allowing_http(&environment).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for _ in 0..2 {
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                let mut accepted = listener.accept();
                while accepted
                    .as_ref()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
                    && std::time::Instant::now() < deadline
                {
                    std::thread::sleep(Duration::from_millis(5));
                    accepted = listener.accept();
                }
                let (mut socket, _) = accepted.expect("synthetic HTTP accept");
                // Winsock inherits the listener's nonblocking mode on accept.
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(socket.try_clone().unwrap());
                let mut lines = String::new();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    lines.push_str(&line);
                    if line == "\r\n" {
                        break;
                    }
                }
                let length = lines
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .and_then(|value| value.parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                let mut body = vec![0; length];
                std::io::Read::read_exact(&mut reader, &mut body).unwrap();
                requests.push(lines);
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").unwrap();
            }
            requests
        });
        let url = format!("http://{address}/trial");
        http.get(
            &url,
            "synthetic-access",
            Some("synthetic-tenant"),
            &[("date", "2026-06-30")],
        )
        .unwrap();
        http.post(
            &url,
            &credentials(),
            &[
                ("grant_type", "authorization_code"),
                ("code", "synthetic-code"),
            ],
        )
        .unwrap();
        let requests = server.join().unwrap();
        let get = requests[0].to_ascii_lowercase();
        assert!(get.starts_with("get /trial?date=2026-06-30 http/1.1\r\n"));
        assert!(get.contains("authorization: bearer synthetic-access\r\n"));
        assert!(get.contains("xero-tenant-id: synthetic-tenant\r\n"));
        assert!(get.contains("accept: application/json\r\n"));
        assert!(requests[1].contains("Basic c3ludGhldGljLWlkOnN5bnRoZXRpYy1zZWNyZXQ="));
        assert!(
            requests[1]
                .to_ascii_lowercase()
                .contains("content-type: application/x-www-form-urlencoded\r\n")
        );
    }

    #[test]
    fn native_clients_refuse_plain_http_urls() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!(
            "http://{}/trial?date=2026-06-30",
            listener.local_addr().unwrap()
        );
        let http = NativeHttp::new(&crate::config::Environment::isolated()).unwrap();
        let get_err = http
            .get(&url, "fake-access", Some("fake-tenant"), &[])
            .err()
            .unwrap();
        assert!(
            get_err.stderr.contains("error: could not reach Xero ("),
            "{}",
            get_err.stderr
        );
        let post_err = http
            .post(&url, &credentials(), &FAKE_FORMS[0])
            .err()
            .unwrap();
        assert!(
            post_err.stderr.contains("error: could not reach Xero ("),
            "{}",
            post_err.stderr
        );
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "neither client may contact a plain http endpoint"
        );
    }
}
