use super::cookies::unix_time;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const WRITE_SCOPE: &str = "https://www.googleapis.com/auth/youtube";
pub const READ_SCOPE: &str = "https://www.googleapis.com/auth/youtube.readonly";

#[derive(Clone, Serialize, Deserialize)]
pub struct Credentials {
    pub client_id: String,
    pub client_secret: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub scope: String,
    pub expires_at: u64,
}

impl Tokens {
    pub fn writable(&self) -> bool {
        self.scope
            .split_whitespace()
            .any(|scope| scope == WRITE_SCOPE)
    }

    pub fn readable(&self) -> bool {
        self.writable()
            || self
                .scope
                .split_whitespace()
                .any(|scope| scope == READ_SCOPE)
    }
}

#[derive(Clone)]
pub struct UserCode {
    pub verification_url: String,
    pub user_code: String,
}

#[derive(Deserialize)]
struct DeviceCode {
    #[serde(alias = "verification_uri")]
    verification_url: String,
    user_code: String,
    device_code: String,
    expires_in: u64,
    #[serde(default = "default_interval")]
    interval: u64,
}

fn default_interval() -> u64 {
    5
}

#[derive(Deserialize)]
struct TokenReply {
    access_token: Option<String>,
    refresh_token: Option<String>,
    scope: Option<String>,
    expires_in: Option<u64>,
    error: Option<String>,
}

impl TokenReply {
    fn tokens(self, old: Option<&Tokens>) -> Result<Tokens, &'static str> {
        let tokens = Tokens {
            access_token: self
                .access_token
                .filter(|s| !s.is_empty())
                .ok_or("Google не выдал токен YouTube")?,
            refresh_token: self
                .refresh_token
                .or_else(|| old.and_then(|t| t.refresh_token.clone())),
            scope: self
                .scope
                .or_else(|| old.map(|t| t.scope.clone()))
                .unwrap_or_default(),
            expires_at: unix_time().saturating_add(self.expires_in.unwrap_or(3600)),
        };
        if !tokens.readable() {
            return Err("Google не выдал разрешение YouTube");
        }
        Ok(tokens)
    }
}

pub struct OAuth<'a> {
    agent: &'a ureq::Agent,
    base: &'a str,
}

impl<'a> OAuth<'a> {
    pub fn new(agent: &'a ureq::Agent) -> Self {
        Self {
            agent,
            base: "https://oauth2.googleapis.com",
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture(agent: &'a ureq::Agent, base: &'a str) -> Self {
        Self { agent, base }
    }

    fn post<T: serde::de::DeserializeOwned>(
        &self,
        endpoint: &str,
        values: &[(&str, &str)],
    ) -> Result<T, &'static str> {
        let mut response = match self
            .agent
            .post(format!("{}{endpoint}", self.base))
            .config()
            .http_status_as_error(false)
            .build()
            .send_form(values.iter().copied())
        {
            Ok(response) => response,
            Err(_) => return Err("Сервис входа Google недоступен"),
        };
        response
            .body_mut()
            .with_config()
            .limit(64 * 1024)
            .read_json()
            .map_err(|_| "Некорректный ответ Google. Проверь настройки OAuth-клиента")
    }

    pub fn login(
        &self,
        credentials: &Credentials,
        write_scope: bool,
        cancel: &AtomicBool,
        show_code: impl FnOnce(UserCode),
    ) -> Result<Tokens, &'static str> {
        if cancel.load(Ordering::Acquire) {
            return Err("Вход отменён");
        }
        let client_id = credentials.client_id.as_str();
        let client_secret = credentials.client_secret.as_str();
        let scope = if write_scope { WRITE_SCOPE } else { READ_SCOPE };
        let code: DeviceCode = self.post(
            "/device/code",
            &[("client_id", client_id), ("scope", scope)],
        )?;
        let url = url::Url::parse(&code.verification_url)
            .ok()
            .filter(|url| {
                url.scheme() == "https"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && matches!(
                        url.host_str(),
                        Some("www.google.com" | "google.com" | "accounts.google.com")
                    )
            })
            .ok_or("Google вернул неизвестный адрес входа")?;
        if code.user_code.is_empty()
            || code.user_code.len() > 32
            || !code
                .user_code
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return Err("Google вернул некорректный код входа");
        }
        show_code(UserCode {
            verification_url: url.into(),
            user_code: code.user_code,
        });
        let deadline = Instant::now() + Duration::from_secs(code.expires_in.min(3600));
        let mut interval = Duration::from_secs(code.interval.max(1));
        loop {
            let next = Instant::now() + interval.min(Duration::from_secs(3600));
            loop {
                if cancel.load(Ordering::Acquire) {
                    return Err("Вход отменён");
                }
                let now = Instant::now();
                if now >= deadline {
                    return Err("Срок действия кода истёк");
                }
                if now >= next {
                    break;
                }
                std::thread::sleep((next.min(deadline) - now).min(Duration::from_millis(100)));
            }
            let reply: TokenReply = self.post(
                "/token",
                &[
                    ("client_id", client_id),
                    ("client_secret", client_secret),
                    ("device_code", &code.device_code),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ],
            )?;
            if cancel.load(Ordering::Acquire) {
                return Err("Вход отменён");
            }
            match reply.error.as_deref() {
                Some("authorization_pending") => {}
                Some("slow_down") => interval = interval.saturating_add(Duration::from_secs(5)),
                Some("access_denied") => return Err("В доступе к аккаунту отказано"),
                Some("expired_token") => return Err("Срок действия кода истёк"),
                Some(_) => return Err("Google отклонил вход. Проверь OAuth-клиент"),
                None => return reply.tokens(None),
            }
        }
    }

    pub fn refresh(&self, credentials: &Credentials, old: &Tokens) -> Result<Tokens, &'static str> {
        let refresh_token = old.refresh_token.as_deref().ok_or("Войди по коду снова")?;
        let reply: TokenReply = self.post(
            "/token",
            &[
                ("client_id", &credentials.client_id),
                ("client_secret", &credentials.client_secret),
                ("refresh_token", refresh_token),
                ("grant_type", "refresh_token"),
            ],
        )?;
        if reply.error.is_some() {
            return Err("Не удалось обновить токен. Войди по коду снова");
        }
        reply.tokens(Some(old))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ytm::{innertube, test_http::server};
    use serde_json::json;

    fn credentials() -> Credentials {
        Credentials {
            client_id: "fixture-client".into(),
            client_secret: "fixture-secret".into(),
        }
    }

    fn device(expires_in: u64) -> serde_json::Value {
        json!({"verification_url": "https://www.google.com/device", "user_code": "TEST-123",
            "device_code": "fixture-poll", "interval": 1, "expires_in": expires_in})
    }

    #[test]
    fn device_flow_polls_pending_and_slow_down_then_refreshes_the_granted_scope() {
        let mut slowed = None;
        let (base, worker) = server(5, move |index, request| {
            assert_eq!(request.method, "POST");
            let form: std::collections::HashMap<_, _> = url::form_urlencoded::parse(&request.body)
                .into_owned()
                .collect();
            assert_eq!(form["client_id"], "fixture-client");
            if index == 0 {
                assert_eq!(request.target, "/device/code");
                assert_eq!(form["scope"], WRITE_SCOPE);
                return (200, device(20));
            }
            assert_eq!(request.target, "/token");
            assert_eq!(form["client_secret"], "fixture-secret");
            if index == 4 {
                assert_eq!(form["grant_type"], "refresh_token");
                assert_eq!(form["refresh_token"], "fixture-refresh");
                return (
                    200,
                    json!({"access_token": "fixture-new", "expires_in": 3600}),
                );
            }
            assert_eq!(form["device_code"], "fixture-poll");
            assert_eq!(
                form["grant_type"],
                "urn:ietf:params:oauth:grant-type:device_code"
            );
            match index {
                1 => (428, json!({"error": "authorization_pending"})),
                2 => {
                    slowed = Some(Instant::now());
                    (403, json!({"error": "slow_down"}))
                }
                _ => {
                    assert!(slowed.unwrap().elapsed() >= Duration::from_secs(5));
                    (
                        200,
                        json!({"access_token": "fixture-old", "refresh_token": "fixture-refresh",
                        "expires_in": 3600, "scope": format!("openid {READ_SCOPE}")}),
                    )
                }
            }
        });
        let agent = innertube::agent();
        let oauth = OAuth {
            agent: &agent,
            base: &base,
        };
        let creds = credentials();
        let tokens = oauth
            .login(&creds, true, &AtomicBool::new(false), |code| {
                assert_eq!(code.verification_url, "https://www.google.com/device");
                assert_eq!(code.user_code, "TEST-123");
            })
            .unwrap();
        assert!(tokens.readable() && !tokens.writable());
        let refreshed = oauth.refresh(&creds, &tokens).unwrap();
        assert_eq!(refreshed.access_token, "fixture-new");
        assert_eq!(refreshed.refresh_token, tokens.refresh_token);
        assert_eq!(refreshed.scope, tokens.scope);
        worker.join().unwrap();
    }

    #[test]
    fn device_flow_distinguishes_denial_expiry_and_cancellation() {
        for (error, expires, cancelled, expected) in [
            ("access_denied", 10, false, "В доступе к аккаунту отказано"),
            ("expired_token", 10, false, "Срок действия кода истёк"),
            ("", 0, false, "Срок действия кода истёк"),
            ("", 10, true, "Вход отменён"),
        ] {
            let count = if expires == 0 || cancelled { 1 } else { 2 };
            let (base, worker) = server(count, move |index, _| {
                if index == 0 {
                    (200, device(expires))
                } else {
                    (403, json!({"error": error}))
                }
            });
            let agent = innertube::agent();
            let oauth = OAuth {
                agent: &agent,
                base: &base,
            };
            let cancel = AtomicBool::new(false);
            let result = oauth.login(&credentials(), false, &cancel, |_| {
                cancel.store(cancelled, Ordering::Release);
            });
            assert_eq!(result.err(), Some(expected));
            worker.join().unwrap();
        }
    }
}
