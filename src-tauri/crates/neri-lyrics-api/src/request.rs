//! 请求头的读取与校验。先确认请求是冲着本机地址来的，再看方法、令牌和路径

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};

const HEADER_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_HEADER_BYTES: usize = 8 * 1024;
const MAX_BODY_BYTES: u64 = 8 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Endpoint {
    Current,
    Events,
}

/// 拒绝一个请求时的应答
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rejection {
    pub status: u16,
    pub reason: &'static str,
    pub code: &'static str,
    pub message: &'static str,
    pub header: Option<(&'static str, &'static str)>,
}

const fn reject(
    status: u16,
    reason: &'static str,
    code: &'static str,
    message: &'static str,
) -> Rejection {
    Rejection {
        status,
        reason,
        code,
        message,
        header: None,
    }
}

const MALFORMED: Rejection = reject(400, "Bad Request", "bad_request", "Malformed request.");
const QUERY: Rejection = reject(
    400,
    "Bad Request",
    "bad_request",
    "Query parameters are not allowed; use the Authorization header.",
);
const BODY: Rejection = reject(
    400,
    "Bad Request",
    "bad_request",
    "GET requests must not contain a body.",
);
const BODY_TOO_LARGE: Rejection = reject(
    413,
    "Payload Too Large",
    "payload_too_large",
    "GET requests must not contain a body.",
);
const FORBIDDEN_HOST: Rejection = reject(
    403,
    "Forbidden",
    "forbidden_host",
    "The Host header must be 127.0.0.1:<port>.",
);
const NOT_FOUND: Rejection = reject(404, "Not Found", "not_found", "Unknown endpoint.");
const HEADERS_TOO_LARGE: Rejection = reject(
    431,
    "Request Header Fields Too Large",
    "headers_too_large",
    "Request headers are too large.",
);
const UNAUTHORIZED: Rejection = Rejection {
    header: Some(("WWW-Authenticate", "Bearer")),
    ..reject(
        401,
        "Unauthorized",
        "unauthorized",
        "Missing or invalid Bearer token.",
    )
};
const METHOD: Rejection = Rejection {
    header: Some(("Allow", "GET")),
    ..reject(
        405,
        "Method Not Allowed",
        "method_not_allowed",
        "Only GET requests are supported.",
    )
};
pub(crate) const TOO_MANY: Rejection = reject(
    429,
    "Too Many Requests",
    "too_many_connections",
    "The event stream limit is reached.",
);
pub(crate) const BUSY: Rejection = reject(
    503,
    "Service Unavailable",
    "service_unavailable",
    "Too many connections.",
);

/// 收齐请求头并校验。对端断开或迟迟不发完时返回 None，直接关连接
pub(crate) async fn read(
    stream: &mut (impl AsyncRead + Unpin),
    port: u16,
    token: &str,
) -> Option<Result<Endpoint, Rejection>> {
    // 总时限：慢速对端不能在鉴权前长期占着连接名额
    tokio::time::timeout(HEADER_TIMEOUT, read_head(stream))
        .await
        .ok()
        .flatten()
        .map(|head| check(&head?, port, token))
}

async fn read_head(stream: &mut (impl AsyncRead + Unpin)) -> Option<Result<Vec<u8>, Rejection>> {
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        // 结束标记可能跨两次读取
        let from = buffer.len().saturating_sub(3);
        buffer.extend_from_slice(&chunk[..read]);
        let end = buffer[from..]
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .map(|index| from + index);
        match end {
            Some(end) if end <= MAX_HEADER_BYTES => {
                buffer.truncate(end);
                return Some(Ok(buffer));
            }
            Some(_) => return Some(Err(HEADERS_TOO_LARGE)),
            None if buffer.len() > MAX_HEADER_BYTES => return Some(Err(HEADERS_TOO_LARGE)),
            None => {}
        }
    }
}

fn check(head: &[u8], port: u16, token: &str) -> Result<Endpoint, Rejection> {
    let head = std::str::from_utf8(head).map_err(|_| MALFORMED)?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (first.next(), first.next(), first.next(), first.next())
    else {
        return Err(MALFORMED);
    };
    if method.is_empty() || !version.starts_with("HTTP/1.") {
        return Err(MALFORMED);
    }

    let mut headers = Vec::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(MALFORMED)?;
        // 名字里带空白的行可能被别的实现读成另一个头
        if name.is_empty() || name.contains(|c: char| c.is_ascii_whitespace()) {
            return Err(MALFORMED);
        }
        headers.push((name, value.trim()));
    }
    let values = |wanted: &str| {
        headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(wanted))
            .map(|(_, value)| *value)
            .collect::<Vec<_>>()
    };

    // 网页可以让自己的域名解析到 127.0.0.1 再来访问，Host 对不上的一律不理
    if values("host") != [format!("127.0.0.1:{port}")] {
        return Err(FORBIDDEN_HOST);
    }
    if method != "GET" {
        return Err(METHOD);
    }
    if target.contains('?') {
        return Err(QUERY);
    }
    check_body(
        &values("content-length"),
        !values("transfer-encoding").is_empty(),
    )?;
    if !authorized(&values("authorization"), token) {
        return Err(UNAUTHORIZED);
    }
    match target {
        "/v1/current" => Ok(Endpoint::Current),
        "/v1/events" => Ok(Endpoint::Events),
        _ => Err(NOT_FOUND),
    }
}

fn check_body(lengths: &[&str], chunked: bool) -> Result<(), Rejection> {
    if chunked {
        return Err(BODY);
    }
    match lengths {
        [] => Ok(()),
        [length] => match length.parse::<u64>() {
            Ok(0) => Ok(()),
            Ok(length) if length > MAX_BODY_BYTES => Err(BODY_TOO_LARGE),
            _ => Err(BODY),
        },
        _ => Err(MALFORMED),
    }
}

fn authorized(values: &[&str], token: &str) -> bool {
    let [value] = values else {
        return false;
    };
    let Some((scheme, given)) = value.split_once(' ') else {
        return false;
    };
    scheme.eq_ignore_ascii_case("bearer") && same_secret(given.trim().as_bytes(), token.as_bytes())
}

/// 不因前几个字符相同而更晚返回，令牌不能靠计时逐位猜出来
fn same_secret(given: &[u8], expected: &[u8]) -> bool {
    !expected.is_empty()
        && given.len() == expected.len()
        && given
            .iter()
            .zip(expected)
            .fold(0u8, |difference, (left, right)| difference | (left ^ right))
            == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "test-token";

    fn head(line: &str, headers: &[&str]) -> String {
        std::iter::once(line)
            .chain(headers.iter().copied())
            .collect::<Vec<_>>()
            .join("\r\n")
    }

    fn status(line: &str, headers: &[&str]) -> u16 {
        match check(head(line, headers).as_bytes(), 47832, TOKEN) {
            Ok(_) => 200,
            Err(rejection) => rejection.status,
        }
    }

    const HOST: &str = "Host: 127.0.0.1:47832";
    const AUTH: &str = "Authorization: Bearer test-token";

    #[test]
    fn accepts_the_two_endpoints() {
        let check = |line| check(head(line, &[HOST, AUTH]).as_bytes(), 47832, TOKEN);
        assert_eq!(check("GET /v1/current HTTP/1.1"), Ok(Endpoint::Current));
        assert_eq!(check("GET /v1/events HTTP/1.1"), Ok(Endpoint::Events));
    }

    #[test]
    fn only_serves_requests_addressed_to_loopback() {
        for host in [
            "Host: localhost:47832",
            "Host: 127.0.0.1",
            "Host: 127.0.0.1:47831",
            "Host: example.com:47832",
            "X-Host: 127.0.0.1:47832",
        ] {
            assert_eq!(status("GET /v1/current HTTP/1.1", &[host, AUTH]), 403);
        }
        assert_eq!(status("GET /v1/current HTTP/1.1", &[HOST, HOST, AUTH]), 403);
    }

    #[test]
    fn requires_exactly_one_matching_token() {
        for headers in [
            &[HOST][..],
            &[HOST, "Authorization: Bearer wrong-tokn"],
            &[HOST, "Authorization: Bearer test-token-and-more"],
            &[HOST, "Authorization: Basic test-token"],
            &[HOST, "Authorization: test-token"],
            &[HOST, AUTH, AUTH],
        ] {
            assert_eq!(status("GET /v1/current HTTP/1.1", headers), 401);
        }
        // 没有令牌时不透露路径是否存在
        assert_eq!(status("GET /nope HTTP/1.1", &[HOST]), 401);
        assert_eq!(status("GET /nope HTTP/1.1", &[HOST, AUTH]), 404);
    }

    #[test]
    fn an_unset_token_never_matches() {
        let request = head(
            "GET /v1/current HTTP/1.1",
            &[HOST, "Authorization: Bearer "],
        );
        assert_eq!(check(request.as_bytes(), 47832, ""), Err(UNAUTHORIZED));
    }

    #[test]
    fn is_read_only_and_refuses_queries_and_bodies() {
        for method in ["POST", "OPTIONS", "HEAD", "DELETE"] {
            assert_eq!(
                status(&format!("{method} /v1/current HTTP/1.1"), &[HOST, AUTH]),
                405
            );
        }
        assert_eq!(
            status("GET /v1/current?token=test-token HTTP/1.1", &[HOST, AUTH]),
            400
        );
        let with = |extra| status("GET /v1/current HTTP/1.1", &[HOST, AUTH, extra]);
        assert_eq!(with("Content-Length: 0"), 200);
        assert_eq!(with("Content-Length: 5"), 400);
        assert_eq!(with("Content-Length: nope"), 400);
        assert_eq!(with("Content-Length: 9000"), 413);
        assert_eq!(with("Transfer-Encoding: chunked"), 400);
    }

    #[test]
    fn refuses_malformed_requests() {
        assert_eq!(status("GET /v1/current", &[HOST, AUTH]), 400);
        assert_eq!(status("GET  /v1/current HTTP/1.1", &[HOST, AUTH]), 400);
        assert_eq!(status("GET /v1/current HTTP/2", &[HOST, AUTH]), 400);
        assert_eq!(
            status("GET /v1/current HTTP/1.1", &[HOST, AUTH, "no colon"]),
            400
        );
        assert_eq!(
            status("GET /v1/current HTTP/1.1", &["Host : 127.0.0.1:47832"]),
            400
        );
        assert_eq!(check(b"GET /\xff HTTP/1.1", 47832, TOKEN), Err(MALFORMED));
    }

    #[tokio::test]
    async fn reads_split_headers_and_caps_their_size() {
        let request = format!(
            "{}\r\n\r\n",
            head("GET /v1/current HTTP/1.1", &[HOST, AUTH])
        );
        let (mut client, mut server) = tokio::io::duplex(7);
        let writer = tokio::spawn(async move {
            tokio::io::AsyncWriteExt::write_all(&mut client, request.as_bytes()).await
        });
        assert_eq!(
            read(&mut server, 47832, TOKEN).await,
            Some(Ok(Endpoint::Current))
        );
        writer.await.unwrap().unwrap();

        let oversized = vec![b'a'; MAX_HEADER_BYTES + 1];
        assert_eq!(
            read(&mut oversized.as_slice(), 47832, TOKEN).await,
            Some(Err(HEADERS_TOO_LARGE))
        );
        assert_eq!(read(&mut &b"GET /"[..], 47832, TOKEN).await, None);
    }
}
