//! Request origin and identity checks for the web gateway.

use axum::{
    Router,
    extract::{Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::{str::FromStr, sync::Arc};
use tower_http::set_header::SetResponseHeaderLayer;
use url::Url;

const FORBIDDEN_BODY: &str =
    r#"{"code":"forbidden","message":"request is not allowed","details":null}"#;
const TAILSCALE_USER_LOGIN: HeaderName = HeaderName::from_static("tailscale-user-login");

/// The origin a browser uses to reach `riffra web`.
#[derive(Clone, Debug)]
pub(crate) struct WebOrigin {
    authority: String,
    origin: String,
}

impl WebOrigin {
    fn matches_host(&self, host: &str) -> bool {
        host.eq_ignore_ascii_case(&self.authority)
    }

    fn matches_origin(&self, origin: &str) -> bool {
        origin.eq_ignore_ascii_case(&self.origin)
    }
}

impl FromStr for WebOrigin {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let url = Url::parse(value)
            .map_err(|error| format!("--origin must be an absolute URL: {error}"))?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err("--origin must not contain user information".into());
        }
        if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
            return Err("--origin must not contain a path, query, or fragment".into());
        }
        match url.scheme() {
            "https" => {}
            "http" => {
                if !url
                    .host_str()
                    .is_some_and(|host| host.eq_ignore_ascii_case("localhost"))
                {
                    return Err("--origin must use https, or http only for localhost".into());
                }
            }
            _ => return Err("--origin must use https, or http only for localhost".into()),
        }
        Ok(Self {
            authority: url.authority().to_owned(),
            origin: url.origin().ascii_serialization(),
        })
    }
}

/// Validates every request before it reaches a route or static file.
#[derive(Clone, Debug)]
pub(super) struct WebGuard {
    origin: WebOrigin,
    allowed_users: Vec<String>,
}

impl WebGuard {
    pub(super) fn new(origin: WebOrigin, allowed_users: Vec<String>) -> Self {
        Self {
            origin,
            allowed_users,
        }
    }

    fn authorize(
        &self,
        method: &Method,
        uri: &Uri,
        headers: &HeaderMap,
    ) -> Result<(), &'static str> {
        if uri.scheme().is_some() || uri.authority().is_some() {
            return Err("host");
        }
        single_header(headers, &axum::http::header::HOST)
            .and_then(|value| value.to_str().ok())
            .filter(|host| self.origin.matches_host(host))
            .ok_or("host")?;

        let websocket = headers
            .get(axum::http::header::UPGRADE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
        if *method == Method::POST || websocket {
            single_header(headers, &axum::http::header::ORIGIN)
                .and_then(|value| value.to_str().ok())
                .filter(|origin| self.origin.matches_origin(origin))
                .ok_or("origin")?;
        }

        let login = single_header(headers, &TAILSCALE_USER_LOGIN)
            .and_then(|value| value.to_str().ok())
            .ok_or("login")?;
        if !self
            .allowed_users
            .iter()
            .any(|allowed| login.eq_ignore_ascii_case(allowed))
        {
            return Err("login");
        }
        Ok(())
    }
}

fn single_header<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a HeaderValue> {
    let mut values = headers.get_all(name).iter();
    let first = values.next()?;
    if values.next().is_some() {
        return None;
    }
    Some(first)
}

/// Rejects any request that does not satisfy all origin and login checks.
pub(super) async fn require_allowed(
    State(guard): State<Arc<WebGuard>>,
    request: Request,
    next: Next,
) -> Response {
    if let Err(check) = guard.authorize(request.method(), request.uri(), request.headers()) {
        tracing::warn!(check, "web request was rejected");
        return forbidden_response();
    }
    next.run(request).await
}

pub(super) fn forbidden_response() -> Response {
    (
        StatusCode::FORBIDDEN,
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        FORBIDDEN_BODY,
    )
        .into_response()
}

pub(super) fn with_security_headers<S>(router: Router<S>) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    router
        .layer(SetResponseHeaderLayer::overriding(
            axum::http::header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:",
            ),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            axum::http::header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            axum::http::header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::Body,
        http::{Request, StatusCode},
        middleware,
        routing::get,
    };
    use tower::ServiceExt;

    const ALLOWED_USER: &str = "tester@example.ts.net";

    fn guard(origin: &str) -> Arc<WebGuard> {
        Arc::new(WebGuard::new(
            origin.parse().unwrap(),
            vec![ALLOWED_USER.into()],
        ))
    }

    fn test_router(guard: Arc<WebGuard>) -> Router {
        with_security_headers(
            Router::new()
                .route("/", get(|| async { "static" }))
                .route("/api/commands", axum::routing::post(|| async { "command" }))
                .route("/api/events", get(|| async { "events" }))
                .layer(middleware::from_fn_with_state(guard, require_allowed)),
        )
    }

    fn request(method: Method, path: &str) -> axum::http::request::Builder {
        Request::builder().method(method).uri(path)
    }

    #[tokio::test]
    async fn static_and_api_requests_require_matching_headers() {
        // Arrange
        let app = test_router(guard("https://Studio.Example.ts.net:443"));
        let allowed = request(Method::GET, "/")
            .header("host", "studio.example.ts.net")
            .header("tailscale-user-login", "TESTER@example.ts.net");
        let cases = [
            (
                request(Method::GET, "/").header("tailscale-user-login", ALLOWED_USER),
                "missing host",
            ),
            (
                request(Method::GET, "/")
                    .header("host", "other.example.ts.net")
                    .header("tailscale-user-login", ALLOWED_USER),
                "wrong host",
            ),
            (
                request(Method::GET, "/")
                    .header("host", "studio.example.ts.net")
                    .header("tailscale-user-login", "other@example.ts.net"),
                "wrong login",
            ),
            (
                request(Method::GET, "/").header("host", "studio.example.ts.net"),
                "missing login",
            ),
            (
                request(Method::POST, "/api/commands")
                    .header("host", "studio.example.ts.net")
                    .header("tailscale-user-login", ALLOWED_USER),
                "missing origin",
            ),
            (
                request(Method::POST, "/api/commands")
                    .header("host", "studio.example.ts.net")
                    .header("origin", "https://other.example.ts.net")
                    .header("tailscale-user-login", ALLOWED_USER),
                "wrong origin",
            ),
            (
                request(Method::GET, "/api/output")
                    .header("host", "studio.example.ts.net")
                    .header("upgrade", "websocket")
                    .header("tailscale-user-login", ALLOWED_USER),
                "missing websocket origin",
            ),
            (
                request(Method::GET, "/other")
                    .header("host", "studio.example.ts.net")
                    .header("upgrade", "websocket")
                    .header("tailscale-user-login", ALLOWED_USER),
                "missing upgrade origin",
            ),
        ];

        // Act
        let allowed_response = app
            .clone()
            .oneshot(allowed.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let mut rejected = Vec::new();
        for (builder, label) in cases {
            let response = app
                .clone()
                .oneshot(builder.body(Body::empty()).unwrap())
                .await
                .unwrap();
            rejected.push((label, response));
        }

        // Assert
        assert_eq!(allowed_response.status(), StatusCode::OK);
        for (label, response) in rejected {
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{label}");
            assert_eq!(
                response.headers()["content-security-policy"],
                "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:"
            );
            assert_eq!(response.headers()["x-content-type-options"], "nosniff");
            assert_eq!(response.headers()["referrer-policy"], "no-referrer");
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            assert_eq!(body.as_ref(), FORBIDDEN_BODY.as_bytes(), "{label}");
        }
    }

    #[tokio::test]
    async fn absolute_form_request_targets_are_rejected() {
        // Arrange
        let app = test_router(guard("https://studio.example.ts.net"));
        let request = request(Method::GET, "https://studio.example.ts.net/")
            .header("host", "studio.example.ts.net")
            .header("tailscale-user-login", ALLOWED_USER);

        // Act
        let response = app
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();

        // Assert
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn static_requests_allow_http_localhost_and_do_not_require_origin() {
        // Arrange
        let app = test_router(guard("HTTP://LocalHost:1430"));
        let request = request(Method::GET, "/")
            .header("host", "localhost:1430")
            .header("tailscale-user-login", ALLOWED_USER);

        // Act
        let response = app
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();

        // Assert
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn ambiguous_or_duplicate_headers_are_rejected() {
        // Arrange
        let app = test_router(guard("https://studio.example.ts.net"));
        let duplicate_host = request(Method::GET, "/")
            .header("host", "studio.example.ts.net")
            .header("host", "studio.example.ts.net")
            .header("tailscale-user-login", ALLOWED_USER);
        let duplicate_login = request(Method::GET, "/")
            .header("host", "studio.example.ts.net")
            .header("tailscale-user-login", ALLOWED_USER)
            .header("tailscale-user-login", ALLOWED_USER);
        let duplicate_origin = request(Method::POST, "/api/commands")
            .header("host", "studio.example.ts.net")
            .header("origin", "https://studio.example.ts.net")
            .header("origin", "https://studio.example.ts.net")
            .header("tailscale-user-login", ALLOWED_USER);

        // Act
        let mut statuses = Vec::new();
        for builder in [duplicate_host, duplicate_login, duplicate_origin] {
            let response = app
                .clone()
                .oneshot(builder.body(Body::empty()).unwrap())
                .await
                .unwrap();
            statuses.push(response.status());
        }

        // Assert
        assert_eq!(
            statuses,
            [
                StatusCode::FORBIDDEN,
                StatusCode::FORBIDDEN,
                StatusCode::FORBIDDEN
            ]
        );
    }

    #[test]
    fn origin_parsing_normalizes_case_and_default_ports_and_rejects_paths() {
        // Arrange
        let https = "HTTPS://Studio.Example.TS.NET:443".parse::<WebOrigin>();
        let localhost = "http://LOCALHOST:1430".parse::<WebOrigin>();
        let default_localhost = "http://localhost:80".parse::<WebOrigin>();

        // Act
        let https = https.unwrap();
        let localhost = localhost.unwrap();
        let default_localhost = default_localhost.unwrap();

        // Assert
        assert_eq!(https.authority, "studio.example.ts.net");
        assert_eq!(https.origin, "https://studio.example.ts.net");
        assert_eq!(localhost.authority, "localhost:1430");
        assert_eq!(localhost.origin, "http://localhost:1430");
        assert_eq!(default_localhost.authority, "localhost");
        assert_eq!(default_localhost.origin, "http://localhost");
        assert!(
            "https://studio.example.ts.net/path"
                .parse::<WebOrigin>()
                .is_err()
        );
        assert!(
            "https://studio.example.ts.net?query"
                .parse::<WebOrigin>()
                .is_err()
        );
        assert!("http://example.com".parse::<WebOrigin>().is_err());
        assert!("ftp://example.com".parse::<WebOrigin>().is_err());
    }
}
