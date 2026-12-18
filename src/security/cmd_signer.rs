use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GatewayCommandKind {
    Ping,
    Identify,
    Reboot,
}

impl GatewayCommandKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ping" => Some(Self::Ping),
            "identify" => Some(Self::Identify),
            "reboot" => Some(Self::Reboot),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ping => "ping",
            Self::Identify => "identify",
            Self::Reboot => "reboot",
        }
    }

    pub const fn requires_admin(self) -> bool {
        matches!(self, Self::Reboot)
    }
}

pub fn sign_gateway_command(
    admin_user: &str,
    admin_pass: &str,
    cmd: GatewayCommandKind,
    seq: u32,
) -> String {
    let mut preimage = format!("{admin_user}:{admin_pass}:{}:{seq}", cmd.as_str());
    let digest = Sha256::digest(preimage.as_bytes());
    preimage.zeroize();
    hex::encode(digest)
}

pub fn build_signed_command_json(
    admin_user: &str,
    admin_pass: &str,
    cmd: GatewayCommandKind,
    seq: u32,
) -> String {
    let auth = sign_gateway_command(admin_user, admin_pass, cmd, seq);
    serde_json::json!({
        "cmd": cmd.as_str(),
        "seq": seq,
        "auth": auth
    })
    .to_string()
}
