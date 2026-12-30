//! The signal a refused connection sends: one `WARN` line naming who asked
//! for it and one count, so a probe of the internal network can be alerted on
//! and the key behind it revoked. The caller itself is only told the host is
//! unreachable.

use std::sync::OnceLock;

use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;

/// The outbound path a guarded connection is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Path {
    /// A session's call to an agent's MCP server.
    McpCall,
    /// `mcp_oauth_validate`'s `initialize` to a credential's server.
    McpValidate,
    /// An `mcp_oauth` refresh to a credential's token endpoint.
    TokenRefresh,
    /// A webhook delivery to a configured endpoint.
    Webhook,
}

impl Path {
    /// The value the log line and the count carry.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::McpCall => "mcp_call",
            Self::McpValidate => "mcp_validate",
            Self::TokenRefresh => "token_refresh",
            Self::Webhook => "webhook",
        }
    }
}

/// Who a guarded connection is for, named when it is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    /// The path it is on.
    pub path: Path,
    /// The organization it is for.
    pub organization: String,
    /// The workspace it is for; empty for a webhook.
    pub workspace: String,
    /// The resource whose URL it is, such as `session sesn_… agent agent_… v3 server crm`.
    pub resource: String,
    /// The API key whose request it is, when a request made it.
    pub api_key: Option<String>,
}

fn refusals() -> &'static Counter<u64> {
    static ONCE: OnceLock<Counter<u64>> = OnceLock::new();
    ONCE.get_or_init(|| {
        opentelemetry::global::meter("agentd")
            .u64_counter("agentd.net.refused")
            .with_description("Connections refused because the host resolved to an internal address")
            .build()
    })
}

/// Send the signal for `caller`'s connection to `host`, refused at `ip`.
pub(super) fn record(caller: &Caller, host: &str, ip: &str) {
    tracing::warn!(
        path = caller.path.as_str(),
        organization = %caller.organization,
        workspace = %caller.workspace,
        resource = ?caller.resource,
        api_key = caller.api_key.as_deref().unwrap_or("none"),
        host,
        ip,
        "net: refused an internal address"
    );
    let labels = [
        KeyValue::new("path", caller.path.as_str()),
        KeyValue::new("organization", caller.organization.clone()),
    ];
    refusals().add(1, &labels);
}
