//! Reasons browser access failed.

use super::state::BrowserAccessMode;
use thiserror::Error;

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub(super) enum BrowserAccessFailure {
    #[error("Tailscale is not installed. Install it, then restart Riffra.")]
    TailscaleNotInstalled,
    #[error("Tailscale is not connected. Sign in to Tailscale, then try again.")]
    TailscaleNotConnected,
    #[error("This computer is a tagged Tailscale device and has no user to allow.")]
    TaggedDevice,
    #[error("Turn on HTTPS certificates in the Tailscale admin console, then try again.")]
    HttpsDisabled,
    #[error("Port {0} is already used by another Tailscale Serve service. Choose another port.")]
    PortInUse(u16),
    #[error("Tailscale did not finish publishing. Check that Serve is allowed for your tailnet.")]
    PublishTimedOut,
    #[error("Browser access stopped: {0}")]
    WebStopped(String),
    #[error(
        "Browser access stopped, but port {0} is still published. Run: tailscale serve --https={0} off"
    )]
    WithdrawFailed(u16),
    #[error("Tailscale reported an error: {0}")]
    TailscaleFailed(String),
    #[error("Riffra is not connected to a Host.")]
    HostNotConnected,
}

impl From<BrowserAccessFailure> for BrowserAccessMode {
    fn from(failure: BrowserAccessFailure) -> Self {
        Self::Failed {
            reason: failure.to_string(),
        }
    }
}
