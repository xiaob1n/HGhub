//! 所有入站请求先检查头部，再交给可能读取正文的处理器。
use super::command::failure;
use axum::{
    extract::{Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri},
    middleware::Next,
    response::Response,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use hghub_hpp::PluginError;
use sha2::{Digest, Sha256};
use std::{io, sync::Arc};
use subtle::ConstantTimeEq;

const APP_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; connect-src 'self' https://api.github.com; worker-src 'self' blob:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";
const MEDIA_CSP: &str = "sandbox; default-src 'none'";

pub(super) struct Access {
    origin: String,
    authority: String,
    credential_hash: [u8; 32],
}

impl Access {
    pub fn new(username: &str, password: &str, raw_origin: &str) -> io::Result<Self> {
        let invalid = |message| io::Error::new(io::ErrorKind::InvalidInput, message);
        if username.is_empty() || username.contains(':') || username.chars().any(char::is_control) {
            return Err(invalid("HGHUB_USERNAME 不得为空或包含冒号、控制字符"));
        }
        if password.chars().count() < 16 || password.chars().any(char::is_control) {
            return Err(invalid(
                "HGHUB_PASSWORD 至少需要 16 个字符且不得包含控制字符",
            ));
        }
        let origin_error =
            || invalid("HGHUB_PUBLIC_ORIGIN 必须为不带认证、路径、查询或片段的 HTTP(S) origin");
        let uri: Uri = raw_origin.parse().map_err(|_| origin_error())?;
        if !matches!(uri.scheme_str(), Some("http" | "https"))
            || uri.authority().is_none_or(|a| a.as_str().contains('@'))
            || uri
                .path_and_query()
                .is_some_and(|p| !matches!(p.as_str(), "" | "/"))
            || raw_origin.contains(['#', '\\'])
            || raw_origin.chars().any(char::is_control)
        {
            return Err(origin_error());
        }
        let url = url::Url::parse(raw_origin).map_err(|_| origin_error())?;
        let origin = url.origin().ascii_serialization();
        let authority = origin
            .split_once("://")
            .ok_or_else(origin_error)?
            .1
            .to_string();
        Ok(Self {
            origin,
            authority,
            credential_hash: Sha256::digest(format!("{username}:{password}").as_bytes()).into(),
        })
    }

    fn authenticated(&self, headers: &HeaderMap) -> bool {
        let Some((scheme, encoded)) = one_header(headers, header::AUTHORIZATION.as_str())
            .and_then(|value| value.split_once(' '))
        else {
            return false;
        };
        if !scheme.eq_ignore_ascii_case("basic") {
            return false;
        }
        let Ok(credentials) = STANDARD.decode(encoded) else {
            return false;
        };
        // 固定长度摘要常时比较，不按用户名或密码的匹配前缀提前返回。
        let actual: [u8; 32] = Sha256::digest(credentials).into();
        bool::from(self.credential_hash.ct_eq(&actual))
    }

    fn check(&self, method: &Method, path: &str, headers: &HeaderMap) -> Result<(), Response> {
        if !self.authenticated(headers) {
            let mut response = failure(
                StatusCode::UNAUTHORIZED,
                PluginError::new("AUTH_REQUIRED", "请先登录 HGhub"),
            );
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Basic realm=\"HGhub\", charset=\"UTF-8\""),
            );
            return Err(response);
        }
        if !one_header(headers, header::HOST.as_str())
            .is_some_and(|host| host.eq_ignore_ascii_case(&self.authority))
        {
            return Err(failure(
                StatusCode::BAD_REQUEST,
                PluginError::invalid("请求 Host 与公开地址不一致"),
            ));
        }
        let origin = one_header(headers, header::ORIGIN.as_str());
        if headers.contains_key(header::ORIGIN) && origin != Some(self.origin.as_str()) {
            return Err(failure(
                StatusCode::FORBIDDEN,
                PluginError::invalid("请求 Origin 与公开地址不一致"),
            ));
        }
        if method == Method::POST && path == "/api/command" {
            if origin != Some(self.origin.as_str())
                || one_header(headers, "x-hghub-client") != Some("web")
                || headers.contains_key("sec-fetch-site")
                    && !matches!(
                        one_header(headers, "sec-fetch-site"),
                        Some("same-origin" | "none")
                    )
            {
                return Err(failure(
                    StatusCode::FORBIDDEN,
                    PluginError::invalid("命令请求必须来自同源 HGhub 界面"),
                ));
            }
            if !one_header(headers, header::CONTENT_TYPE.as_str()).is_some_and(|value| {
                value
                    .split(';')
                    .next()
                    .unwrap()
                    .trim()
                    .eq_ignore_ascii_case("application/json")
            }) {
                return Err(failure(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    PluginError::invalid("命令请求必须使用 application/json"),
                ));
            }
        }
        Ok(())
    }
}

fn one_header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

pub(super) async fn protect(
    State(access): State<Arc<Access>>,
    mut request: Request,
    next: Next,
) -> Response {
    let head = request.method() == Method::HEAD;
    let media = request.uri().path() == "/hpp" || request.uri().path().starts_with("/hpp/");
    let mut response = match access.check(request.method(), request.uri().path(), request.headers())
    {
        Ok(()) => {
            // 入站 Basic 凭据只用于此层认证，绝不交给媒体提供者或插件。
            request.headers_mut().remove(header::AUTHORIZATION);
            next.run(request).await
        }
        Err(response) => response,
    };
    for (name, value) in [
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-resource-policy", "same-origin"),
        ("cache-control", "no-store"),
        (
            "content-security-policy",
            if media { MEDIA_CSP } else { APP_CSP },
        ),
    ] {
        response
            .headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    // middleware 直接生成的认证/参数错误同样遵守 HEAD 不发送正文的约定。
    if head {
        *response.body_mut() = axum::body::Body::empty();
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configuration_rejects_unsafe_origins_and_weak_credentials() {
        for origin in [
            "file:///private",
            "https://user:secret@example.com",
            "https://@example.com",
            "https://example.com/path",
            "https://example.com?x=1",
            "https://example.com#fragment",
            "https://example.com/a/..",
            "https://example.com/\\other",
            "https://example.com\n",
        ] {
            assert!(
                Access::new("用户", "0123456789abcdef", origin).is_err(),
                "{origin}"
            );
        }
        for username in ["", "user:name", "user\nname"] {
            assert!(Access::new(username, "0123456789abcdef", "https://example.com").is_err());
        }
        assert!(Access::new("user", "0123456789abcde", "https://example.com").is_err());
        assert!(Access::new("user", "0123456789abcdef\n", "https://example.com").is_err());
        let access = Access::new(
            "用户",
            "密码密码密码密码密码密码密码密码",
            "https://example.com/",
        )
        .unwrap();
        assert_eq!(access.origin, "https://example.com");
        assert_eq!(access.authority, "example.com");
        let ipv6 = Access::new("user", "0123456789abcdef", "http://[::1]:8080").unwrap();
        assert_eq!(ipv6.authority, "[::1]:8080");
    }
}
