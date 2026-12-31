pub mod api;
pub mod app_norm;
pub mod collector;
pub mod lifecycle;
pub mod transport;

pub use api::MihomoApi;
pub use app_norm::{classify_route, normalize_app, NormalizedApp, RouteInfo};
pub use collector::{CollectorCommand, CollectorHandle, CollectorSharedState, DeltaTracker};
pub use lifecycle::{
    detect_or_start_kernel, find_mihomo_binary, probe_external_endpoints, ManagedChild,
};
pub use transport::ControllerEndpoint;
