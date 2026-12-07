pub mod compat;
pub mod explain;
pub mod health;
pub mod lease;
pub mod matcher;
pub mod model;
pub mod router;
pub mod rule;
pub mod scheduler;
pub mod upstream;

pub use compat::{CompatRegexRule, RegexError};
pub use matcher::{normalize_host_for_exact, MatchExpr, PortMatcher};
pub use model::{
    RouteActionSpec, RouteDecision, RouteError, RouteExplanation, RouteRequest, RouteService,
    RuleId, SelectedRoute, SelectionReason, TransportKind, UpstreamExplanation, UpstreamGroupId,
};
pub use router::{Router, RoutingServiceInner, SharedRoutingService};
pub use rule::CompiledRule;

#[cfg(test)]
#[allow(deprecated)]
mod tests;
