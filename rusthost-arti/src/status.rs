//! What the operator sees about the onion service.

use arti_client::status::{BlockageKind, BootstrapStatus};
use rusthost_plugin::{Service, protocol::ServiceState};
use serde::Serialize;
use tor_hsservice::status::State;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    Opening,
    Bootstrapping,
    Publishing,
    Published,
    Reconnecting,
}

/// The status data, as in `schemas/status.json`.
#[derive(Serialize)]
struct Data<'a> {
    phase: Phase,
    #[serde(skip_serializing_if = "Option::is_none")]
    onion_address: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bootstrap_percent: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub state: ServiceState,
    pub phase: Phase,
    pub message: String,
    pub percent: Option<u8>,
}

impl Report {
    pub fn new(state: ServiceState, phase: Phase, message: impl Into<String>) -> Self {
        Self {
            state,
            phase,
            message: message.into(),
            percent: None,
        }
    }

    /// While the plugin connects to the Tor network for the first time.
    pub fn bootstrapping(status: &BootstrapStatus) -> Self {
        let report = obstacle(status).map_or_else(
            || {
                Self::new(
                    ServiceState::Starting,
                    Phase::Bootstrapping,
                    "Connecting to the Tor network",
                )
            },
            |obstacle| {
                Self::new(
                    ServiceState::Degraded,
                    Phase::Bootstrapping,
                    format!("Not connected to Tor yet: {obstacle}"),
                )
            },
        );
        Self {
            percent: Some(percent(status.as_frac())),
            ..report
        }
    }

    /// Once the service was launched. Only Arti's confirmation that Tor's
    /// directory has the service's descriptor counts as published.
    pub fn launched(state: State, published_before: bool, obstacle: Option<&str>) -> Self {
        match (state, obstacle) {
            (State::Running, None) => Self::new(
                ServiceState::Ready,
                Phase::Published,
                "The site is published on the Tor network",
            ),
            (State::DegradedReachable, None) => Self::new(
                ServiceState::Ready,
                Phase::Published,
                "The site is published on the Tor network, but not at every point yet",
            ),
            (_, Some(obstacle)) if published_before => Self::new(
                ServiceState::Degraded,
                Phase::Reconnecting,
                format!("Visitors may not reach the site: {obstacle}"),
            ),
            (_, Some(obstacle)) => Self::new(
                ServiceState::Degraded,
                Phase::Publishing,
                format!("The site is not published yet: {obstacle}"),
            ),
            (_, None) if published_before => Self::new(
                ServiceState::Degraded,
                Phase::Reconnecting,
                "Visitors may not reach the site while its connections to Tor are renewed",
            ),
            (State::Broken | State::DegradedUnreachable, None) => Self::new(
                ServiceState::Degraded,
                Phase::Publishing,
                "The site could not be published yet; Tor tries again by itself",
            ),
            (_, None) => Self::new(
                ServiceState::Starting,
                Phase::Publishing,
                "Connected to Tor; publishing the site",
            ),
        }
    }
}

/// Why Arti makes no progress, in words that name no relay or address.
pub fn obstacle(status: &BootstrapStatus) -> Option<&'static str> {
    Some(match status.blocked()?.kind() {
        // Arti only waits for this plugin to begin.
        BlockageKind::Disabled => return None,
        BlockageKind::Offline => "this computer seems to be offline",
        BlockageKind::Filtering => "something on the network seems to block Tor",
        BlockageKind::ClockSkewed => "the clock of this computer seems to be wrong",
        BlockageKind::CantBootstrap => "the Tor directory cannot be downloaded",
        _ => "the Tor network cannot be reached",
    })
}

/// Rounded down, so that 100 means finished.
fn percent(fraction: f32) -> u8 {
    (0..=100_u8)
        .rev()
        .find(|percent| f32::from(*percent) <= fraction * 100.0)
        .unwrap_or(0)
}

/// Sends a report to `RustHost` whenever something changed.
pub struct Reporter<'a> {
    service: &'a Service,
    onion_address: Option<String>,
    last: Option<Report>,
}

impl<'a> Reporter<'a> {
    pub const fn new(service: &'a Service) -> Self {
        Self {
            service,
            onion_address: None,
            last: None,
        }
    }

    pub fn set_address(&mut self, address: String) {
        self.onion_address = Some(address);
    }

    pub fn report(&mut self, report: Report) {
        if self.last.as_ref() == Some(&report) {
            return;
        }
        let data = Data {
            phase: report.phase,
            onion_address: self.onion_address.as_deref(),
            bootstrap_percent: report.percent,
        };
        self.service
            .status(report.state, Some(&report.message), Some(&data));
        // The log shows each step once, without the progress in between.
        if self
            .last
            .as_ref()
            .is_none_or(|last| last.message != report.message)
        {
            crate::log(&report.message);
        }
        self.last = Some(report);
    }
}

#[cfg(test)]
#[path = "../tests/unit/status.rs"]
mod tests;
