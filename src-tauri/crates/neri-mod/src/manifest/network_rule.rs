/// 清单里 `@permission network` 后面的一条主机规则：`api.example.com`、`*.example.com`、`host:端口` 或 `*`
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NetworkRule {
    host: String,
    port: Option<u16>,
}

pub(crate) const ANY: &str = "*";

impl NetworkRule {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let pattern = text.trim().to_lowercase();
        let (host, port) = match pattern.rsplit_once(':') {
            Some((host, port)) => {
                let port = port.parse().ok().filter(|port| *port > 0)?;
                (host.to_owned(), Some(port))
            }
            None => (pattern, None),
        };
        (host == ANY && port.is_none() || is_host(&host)).then_some(Self { host, port })
    }

    pub(crate) fn matches(&self, host: &str, port: u16) -> bool {
        if self.host == ANY {
            return true;
        }
        if self.port.is_some_and(|expected| expected != port) {
            return false;
        }
        let host = host.to_lowercase();
        let host = host.trim_end_matches('.');
        match self.host.strip_prefix('*') {
            Some(suffix) => host.ends_with(suffix),
            None => host == self.host,
        }
    }
}

fn is_host(host: &str) -> bool {
    let (wildcard, plain) = match host.strip_prefix("*.") {
        Some(plain) => (true, plain),
        None => (false, host),
    };
    let labels: Vec<&str> = plain.split('.').collect();
    // "*.com" 等于放行整个顶级域，要全网访问就该直接写 "*" 让用户看清楚
    !(wildcard && labels.len() < 2) && labels.iter().all(|label| is_label(label))
}

fn is_label(label: &str) -> bool {
    let edge = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_';
    let bytes = label.as_bytes();
    (1..=63).contains(&bytes.len())
        && edge(bytes[0])
        && edge(bytes[bytes.len() - 1])
        && bytes.iter().all(|byte| edge(*byte) || *byte == b'-')
}
