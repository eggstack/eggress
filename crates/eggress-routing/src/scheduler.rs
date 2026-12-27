use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::health::is_eligible;
use crate::upstream::{UpstreamGroup, UpstreamRuntime};
use crate::RouteRequest;

pub trait RandomIndex: Send + Sync {
    fn index(&self, upper: usize) -> Option<usize>;
}

/// Random source backed by fastrand's process-global generator.
pub struct FastrandRandom;

impl RandomIndex for FastrandRandom {
    fn index(&self, upper: usize) -> Option<usize> {
        (upper > 0).then(|| fastrand::usize(0..upper))
    }
}

/// Repeatable random source for tests and deterministic callers.
///
/// Values are consumed in order and wrap when the input list is exhausted;
/// the call counter uses wrapping arithmetic at `usize::MAX`.
pub struct DeterministicRandom {
    values: Mutex<Vec<usize>>,
    counter: AtomicUsize,
}

impl DeterministicRandom {
    pub fn new(values: Vec<usize>) -> Self {
        Self {
            values: Mutex::new(values),
            counter: AtomicUsize::new(0),
        }
    }
}

impl RandomIndex for DeterministicRandom {
    fn index(&self, upper: usize) -> Option<usize> {
        let idx = self.counter.fetch_add(1, Ordering::Relaxed);
        let values = self
            .values
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if values.is_empty() || upper == 0 {
            return None;
        }
        Some(values[idx % values.len()] % upper)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedulerKind {
    FirstAvailable,
    RoundRobin,
    Random,
    LeastConnections,
}

pub trait Scheduler: Send + Sync {
    fn select(
        &self,
        group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>>;

    /// Select among enabled members without considering health state.
    ///
    /// This is used only for `use-unhealthy` fallback. Normal selection must
    /// continue to use [`Scheduler::select`], which excludes unhealthy peers.
    fn select_enabled(
        &self,
        group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        self.select(group, candidates, request)
    }

    fn preview(
        &self,
        group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        self.select(group, candidates, request)
    }

    /// Preview selection among enabled members without considering health
    /// state. This mirrors [`Scheduler::select_enabled`] without advancing
    /// scheduler state; the default reports the first enabled candidate.
    fn preview_enabled(
        &self,
        _group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        _request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        candidates.iter().find(|m| m.is_enabled()).cloned()
    }
}

pub struct FirstAvailableScheduler;

impl Scheduler for FirstAvailableScheduler {
    fn select(
        &self,
        _group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        _request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        candidates.iter().find(|m| is_eligible(m)).cloned()
    }

    fn select_enabled(
        &self,
        _group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        _request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        candidates.iter().find(|m| m.is_enabled()).cloned()
    }

    fn preview_enabled(
        &self,
        _group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        _request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        candidates.iter().find(|m| m.is_enabled()).cloned()
    }
}

pub struct RoundRobinScheduler {
    cursor: AtomicU64,
}

impl RoundRobinScheduler {
    pub fn new() -> Self {
        Self {
            cursor: AtomicU64::new(0),
        }
    }
}

impl Default for RoundRobinScheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl Scheduler for RoundRobinScheduler {
    fn select(
        &self,
        _group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        _request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        select_round_robin(&self.cursor, candidates, is_eligible)
    }

    fn select_enabled(
        &self,
        _group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        _request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        select_round_robin(
            &self.cursor,
            candidates,
            super::upstream::UpstreamRuntime::is_enabled,
        )
    }

    fn preview(
        &self,
        _group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        _request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        preview_round_robin(&self.cursor, candidates, is_eligible)
    }

    fn preview_enabled(
        &self,
        _group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        _request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        preview_round_robin(
            &self.cursor,
            candidates,
            super::upstream::UpstreamRuntime::is_enabled,
        )
    }
}

pub struct RandomScheduler {
    rng: Arc<dyn RandomIndex>,
}

impl RandomScheduler {
    pub fn new() -> Self {
        Self {
            rng: Arc::new(FastrandRandom),
        }
    }

    pub fn with_rng(rng: Arc<dyn RandomIndex>) -> Self {
        Self { rng }
    }
}

impl Default for RandomScheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl Scheduler for RandomScheduler {
    fn select(
        &self,
        _group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        _request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        select_random(&*self.rng, candidates, is_eligible)
    }

    fn select_enabled(
        &self,
        _group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        _request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        select_random(
            &*self.rng,
            candidates,
            super::upstream::UpstreamRuntime::is_enabled,
        )
    }

    fn preview(
        &self,
        _group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        _request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        // A preview must not consume a random draw; report the first eligible
        // member deterministically.
        candidates.iter().find(|m| is_eligible(m)).cloned()
    }

    fn preview_enabled(
        &self,
        _group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        _request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        // Random enabled selection is not predictable without consuming the
        // RNG, so report the first enabled candidate deterministically.
        candidates.iter().find(|m| m.is_enabled()).cloned()
    }
}

/// Selects the least-loaded eligible member, rotating ties for fairness.
pub struct LeastConnectionsScheduler {
    cursor: AtomicU64,
}

impl LeastConnectionsScheduler {
    pub fn new() -> Self {
        Self {
            cursor: AtomicU64::new(0),
        }
    }
}

impl Default for LeastConnectionsScheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl Scheduler for LeastConnectionsScheduler {
    fn select(
        &self,
        _group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        _request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        select_least_connections(&self.cursor, candidates, is_eligible)
    }

    fn select_enabled(
        &self,
        _group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        _request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        select_least_connections(
            &self.cursor,
            candidates,
            super::upstream::UpstreamRuntime::is_enabled,
        )
    }

    fn preview(
        &self,
        _group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        _request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        preview_least_connections(&self.cursor, candidates, is_eligible)
    }

    fn preview_enabled(
        &self,
        _group: &UpstreamGroup,
        candidates: &[Arc<UpstreamRuntime>],
        _request: &RouteRequest<'_>,
    ) -> Option<Arc<UpstreamRuntime>> {
        preview_least_connections(
            &self.cursor,
            candidates,
            super::upstream::UpstreamRuntime::is_enabled,
        )
    }
}

/// Snapshot loads once so concurrent health/load changes cannot make the tie
/// pass disagree with the minimum pass, and return the tied lowest-load member
/// indices in candidate order.
fn least_connections_tied_indices<F>(candidates: &[Arc<UpstreamRuntime>], eligible: F) -> Vec<usize>
where
    F: Fn(&UpstreamRuntime) -> bool,
{
    let mut min_load: Option<u64> = None;
    let mut tied = Vec::new();
    for (idx, member) in candidates.iter().enumerate() {
        if !eligible(member) {
            continue;
        }
        let load = member.current_load();
        match min_load {
            Some(min) if load > min => {}
            Some(min) if load == min => tied.push(idx),
            _ => {
                min_load = Some(load);
                tied.clear();
                tied.push(idx);
            }
        }
    }
    tied
}

fn select_least_connections<F>(
    cursor: &AtomicU64,
    candidates: &[Arc<UpstreamRuntime>],
    eligible: F,
) -> Option<Arc<UpstreamRuntime>>
where
    F: Fn(&UpstreamRuntime) -> bool,
{
    let tied = least_connections_tied_indices(candidates, eligible);
    if tied.is_empty() {
        return None;
    }
    let pick = cursor.fetch_add(1, Ordering::Relaxed) as usize % tied.len();
    Some(candidates[tied[pick]].clone())
}

fn preview_least_connections<F>(
    cursor: &AtomicU64,
    candidates: &[Arc<UpstreamRuntime>],
    eligible: F,
) -> Option<Arc<UpstreamRuntime>>
where
    F: Fn(&UpstreamRuntime) -> bool,
{
    let tied = least_connections_tied_indices(candidates, eligible);
    if tied.is_empty() {
        return None;
    }
    let pick = cursor.load(Ordering::Relaxed) as usize % tied.len();
    Some(candidates[tied[pick]].clone())
}

fn pick_round_robin<F>(
    cursor_value: u64,
    eligible_count: usize,
    candidates: &[Arc<UpstreamRuntime>],
    eligible: F,
) -> Option<Arc<UpstreamRuntime>>
where
    F: Fn(&UpstreamRuntime) -> bool,
{
    let pick = cursor_value as usize % eligible_count;
    candidates
        .iter()
        .filter(|m| eligible(m))
        .nth(pick)
        .cloned()
        .or_else(|| candidates.iter().find(|m| eligible(m)).cloned())
}

fn select_round_robin<F>(
    cursor: &AtomicU64,
    candidates: &[Arc<UpstreamRuntime>],
    eligible: F,
) -> Option<Arc<UpstreamRuntime>>
where
    F: Fn(&UpstreamRuntime) -> bool,
{
    // Count eligible members first so the pick index is uniform over the
    // eligible set with no per-decision allocation.
    let eligible_count = candidates.iter().filter(|member| eligible(member)).count();
    if eligible_count == 0 {
        return None;
    }
    let cursor_value = cursor.fetch_add(1, Ordering::Relaxed);
    pick_round_robin(cursor_value, eligible_count, candidates, eligible)
}

fn preview_round_robin<F>(
    cursor: &AtomicU64,
    candidates: &[Arc<UpstreamRuntime>],
    eligible: F,
) -> Option<Arc<UpstreamRuntime>>
where
    F: Fn(&UpstreamRuntime) -> bool,
{
    let eligible_count = candidates.iter().filter(|member| eligible(member)).count();
    if eligible_count == 0 {
        return None;
    }
    pick_round_robin(
        cursor.load(Ordering::Relaxed),
        eligible_count,
        candidates,
        eligible,
    )
}

fn select_random<F>(
    rng: &dyn RandomIndex,
    candidates: &[Arc<UpstreamRuntime>],
    eligible: F,
) -> Option<Arc<UpstreamRuntime>>
where
    F: Fn(&UpstreamRuntime) -> bool,
{
    if candidates.is_empty() {
        return None;
    }
    let eligible_count = candidates.iter().filter(|member| eligible(member)).count();
    let mut pick = rng.index(eligible_count)?;
    for member in candidates.iter().filter(|m| eligible(m)) {
        if pick == 0 {
            return Some(member.clone());
        }
        pick -= 1;
    }
    None
}

pub fn resolve_scheduler(kind: SchedulerKind) -> Arc<dyn Scheduler> {
    match kind {
        SchedulerKind::FirstAvailable => Arc::new(FirstAvailableScheduler),
        SchedulerKind::RoundRobin => Arc::new(RoundRobinScheduler::new()),
        SchedulerKind::Random => Arc::new(RandomScheduler::new()),
        SchedulerKind::LeastConnections => Arc::new(LeastConnectionsScheduler::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upstream::{GroupFallback, UpstreamRuntime};
    use eggress_core::{ClientIdentity, ProtocolId, TargetAddr, TargetHost, UpstreamId};
    use eggress_uri::ProxyChainSpec;

    fn make_upstream(id: &str) -> Arc<UpstreamRuntime> {
        Arc::new(UpstreamRuntime::new(
            UpstreamId::new(id),
            ProxyChainSpec { hops: vec![] },
        ))
    }

    #[test]
    fn deterministic_random_index_returns_sequential_values() {
        let rng = DeterministicRandom::new(vec![2, 0, 1]);
        assert_eq!(rng.index(10), Some(2));
        assert_eq!(rng.index(10), Some(0));
        assert_eq!(rng.index(10), Some(1));
    }

    #[test]
    fn deterministic_random_index_wraps_around() {
        let rng = DeterministicRandom::new(vec![1, 3]);
        assert_eq!(rng.index(10), Some(1));
        assert_eq!(rng.index(10), Some(3));
        assert_eq!(rng.index(10), Some(1));
    }

    #[test]
    fn deterministic_random_index_modulo_upper() {
        let rng = DeterministicRandom::new(vec![5, 12, 7]);
        assert_eq!(rng.index(3), Some(2));
        assert_eq!(rng.index(3), Some(0));
        assert_eq!(rng.index(3), Some(1));
    }

    #[test]
    fn random_scheduler_deterministic_with_seed() {
        let rng = Arc::new(DeterministicRandom::new(vec![0, 1, 2, 0]));
        let scheduler = RandomScheduler::with_rng(rng);

        let a = make_upstream("a");
        let b = make_upstream("b");
        let c = make_upstream("c");

        let group = UpstreamGroup {
            id: crate::UpstreamGroupId("test".into()),
            scheduler: Arc::new(FirstAvailableScheduler),
            scheduler_kind: SchedulerKind::Random,
            members: Arc::from(vec![a.clone(), b.clone(), c.clone()]),
            fallback: GroupFallback::Reject,
        };

        let target = TargetAddr {
            host: TargetHost::Domain("example.com".to_string()),
            port: 80,
        };
        let identity = ClientIdentity::Anonymous;
        let request = crate::RouteRequest {
            target: &target,
            source: None,
            listener: "test",
            inbound_protocol: ProtocolId::Http,
            identity: &identity,
            transport: crate::TransportKind::Tcp,
        };

        let candidates = vec![a.clone(), b.clone(), c.clone()];

        let selected1 = scheduler.select(&group, &candidates, &request).unwrap();
        assert!(Arc::ptr_eq(&selected1, &a));

        let selected2 = scheduler.select(&group, &candidates, &request).unwrap();
        assert!(Arc::ptr_eq(&selected2, &b));

        let selected3 = scheduler.select(&group, &candidates, &request).unwrap();
        assert!(Arc::ptr_eq(&selected3, &c));

        let selected4 = scheduler.select(&group, &candidates, &request).unwrap();
        assert!(Arc::ptr_eq(&selected4, &a));
    }

    #[test]
    fn random_scheduler_preview_does_not_consume_rng() {
        let rng = Arc::new(DeterministicRandom::new(vec![1, 0]));
        let scheduler = RandomScheduler::with_rng(rng);
        let a = make_upstream("a");
        let b = make_upstream("b");
        let group = UpstreamGroup {
            id: crate::UpstreamGroupId("test".into()),
            scheduler: Arc::new(FirstAvailableScheduler),
            scheduler_kind: SchedulerKind::Random,
            members: Arc::from(vec![a.clone(), b.clone()]),
            fallback: GroupFallback::Reject,
        };
        let target = TargetAddr {
            host: TargetHost::Domain("example.com".to_string()),
            port: 80,
        };
        let identity = ClientIdentity::Anonymous;
        let request = crate::RouteRequest {
            target: &target,
            source: None,
            listener: "test",
            inbound_protocol: ProtocolId::Http,
            identity: &identity,
            transport: crate::TransportKind::Tcp,
        };
        let candidates = vec![a.clone(), b.clone()];

        for _ in 0..3 {
            let preview = scheduler.preview(&group, &candidates, &request).unwrap();
            assert!(Arc::ptr_eq(&preview, &a));
        }
        let first = scheduler.select(&group, &candidates, &request).unwrap();
        assert!(Arc::ptr_eq(&first, &b), "preview must not consume the RNG");
        let second = scheduler.select(&group, &candidates, &request).unwrap();
        assert!(Arc::ptr_eq(&second, &a));
    }

    #[test]
    fn least_connections_preview_does_not_advance_cursor() {
        let scheduler = LeastConnectionsScheduler::new();
        let a = make_upstream("a");
        let b = make_upstream("b");
        let group = UpstreamGroup {
            id: crate::UpstreamGroupId("test".into()),
            scheduler: Arc::new(FirstAvailableScheduler),
            scheduler_kind: SchedulerKind::LeastConnections,
            members: Arc::from(vec![a.clone(), b.clone()]),
            fallback: GroupFallback::Reject,
        };
        let target = TargetAddr {
            host: TargetHost::Domain("example.com".to_string()),
            port: 80,
        };
        let identity = ClientIdentity::Anonymous;
        let request = crate::RouteRequest {
            target: &target,
            source: None,
            listener: "test",
            inbound_protocol: ProtocolId::Http,
            identity: &identity,
            transport: crate::TransportKind::Tcp,
        };
        let candidates = vec![a.clone(), b.clone()];

        for _ in 0..3 {
            let preview = scheduler.preview(&group, &candidates, &request).unwrap();
            assert!(Arc::ptr_eq(&preview, &a));
        }
        let first = scheduler.select(&group, &candidates, &request).unwrap();
        assert!(
            Arc::ptr_eq(&first, &a),
            "preview must not advance the tie-breaking cursor"
        );
        let second = scheduler.select(&group, &candidates, &request).unwrap();
        assert!(Arc::ptr_eq(&second, &b));
    }

    fn make_unhealthy(member: &Arc<UpstreamRuntime>) {
        member.health.observe_failure(
            None,
            &crate::health::HealthConfig {
                failures_to_unhealthy: 1,
                ..Default::default()
            },
        );
    }

    fn test_group(members: Vec<Arc<UpstreamRuntime>>) -> UpstreamGroup {
        UpstreamGroup {
            id: crate::UpstreamGroupId("test".into()),
            scheduler: Arc::new(FirstAvailableScheduler),
            scheduler_kind: SchedulerKind::RoundRobin,
            members: Arc::from(members),
            fallback: GroupFallback::Reject,
        }
    }

    fn test_request_parts() -> (TargetAddr, ClientIdentity) {
        (
            TargetAddr {
                host: TargetHost::Domain("example.com".to_string()),
                port: 80,
            },
            ClientIdentity::Anonymous,
        )
    }

    #[test]
    fn round_robin_preview_matches_next_select_and_does_not_advance() {
        let scheduler = RoundRobinScheduler::new();
        let a = make_upstream("a");
        let b = make_upstream("b");
        let c = make_upstream("c");
        make_unhealthy(&b);
        let group = test_group(vec![a.clone(), b.clone(), c.clone()]);
        let (target, identity) = test_request_parts();
        let request = crate::RouteRequest {
            target: &target,
            source: None,
            listener: "test",
            inbound_protocol: ProtocolId::Http,
            identity: &identity,
            transport: crate::TransportKind::Tcp,
        };
        let candidates = vec![a.clone(), b.clone(), c.clone()];

        for _ in 0..3 {
            let preview = scheduler.preview(&group, &candidates, &request).unwrap();
            assert!(Arc::ptr_eq(&preview, &a));
        }
        for expected in [&a, &c, &a, &c] {
            let preview = scheduler.preview(&group, &candidates, &request).unwrap();
            assert!(
                Arc::ptr_eq(&preview, expected),
                "preview must match the next select"
            );
            let selected = scheduler.select(&group, &candidates, &request).unwrap();
            assert!(
                Arc::ptr_eq(&selected, expected),
                "select must match the preceding preview"
            );
        }
    }

    #[test]
    fn round_robin_falls_back_when_eligibility_changes_during_pick() {
        use std::cell::Cell;
        let a = make_upstream("a");
        let b = make_upstream("b");
        let candidates = vec![a.clone(), b.clone()];

        let checks = Cell::new(0u32);
        let eligible = |member: &UpstreamRuntime| {
            checks.set(checks.get() + 1);
            if std::ptr::eq(member, a.as_ref()) {
                checks.get() <= 2
            } else {
                true
            }
        };
        let cursor = AtomicU64::new(1);
        let selected = select_round_robin(&cursor, &candidates, eligible).unwrap();
        assert!(Arc::ptr_eq(&selected, &b));

        let checks = Cell::new(0u32);
        let eligible = |member: &UpstreamRuntime| {
            checks.set(checks.get() + 1);
            if std::ptr::eq(member, a.as_ref()) {
                checks.get() <= 2
            } else {
                true
            }
        };
        let cursor = AtomicU64::new(1);
        let preview = preview_round_robin(&cursor, &candidates, eligible).unwrap();
        assert!(Arc::ptr_eq(&preview, &b));
    }

    #[test]
    fn round_robin_preview_enabled_matches_next_select_enabled() {
        let scheduler = RoundRobinScheduler::new();
        let a = make_upstream("a");
        let b = make_upstream("b");
        let c = make_upstream("c");
        b.set_enabled(false);
        make_unhealthy(&c);
        let group = test_group(vec![a.clone(), b.clone(), c.clone()]);
        let (target, identity) = test_request_parts();
        let request = crate::RouteRequest {
            target: &target,
            source: None,
            listener: "test",
            inbound_protocol: ProtocolId::Http,
            identity: &identity,
            transport: crate::TransportKind::Tcp,
        };
        let candidates = vec![a.clone(), b.clone(), c.clone()];

        for expected in [&a, &c, &a, &c] {
            let preview = scheduler
                .preview_enabled(&group, &candidates, &request)
                .unwrap();
            assert!(
                Arc::ptr_eq(&preview, expected),
                "preview_enabled must match the next select_enabled"
            );
            let selected = scheduler
                .select_enabled(&group, &candidates, &request)
                .unwrap();
            assert!(
                Arc::ptr_eq(&selected, expected),
                "select_enabled must match the preceding preview_enabled"
            );
        }
    }

    #[test]
    fn least_connections_preview_matches_next_select_on_ties() {
        let scheduler = LeastConnectionsScheduler::new();
        let a = make_upstream("a");
        let b = make_upstream("b");
        let c = make_upstream("c");
        let d = make_upstream("d");
        a.active.store(2, Ordering::Relaxed);
        make_unhealthy(&b);
        c.active.store(1, Ordering::Relaxed);
        d.active.store(1, Ordering::Relaxed);
        let group = test_group(vec![a.clone(), b.clone(), c.clone(), d.clone()]);
        let (target, identity) = test_request_parts();
        let request = crate::RouteRequest {
            target: &target,
            source: None,
            listener: "test",
            inbound_protocol: ProtocolId::Http,
            identity: &identity,
            transport: crate::TransportKind::Tcp,
        };
        let candidates = vec![a.clone(), b.clone(), c.clone(), d.clone()];

        for expected in [&c, &d, &c, &d] {
            let preview = scheduler.preview(&group, &candidates, &request).unwrap();
            assert!(
                Arc::ptr_eq(&preview, expected),
                "preview must match the next select on ties"
            );
            let selected = scheduler.select(&group, &candidates, &request).unwrap();
            assert!(
                Arc::ptr_eq(&selected, expected),
                "select must match the preceding preview on ties"
            );
        }
    }

    #[test]
    fn least_connections_preview_enabled_matches_next_select_enabled() {
        let scheduler = LeastConnectionsScheduler::new();
        let a = make_upstream("a");
        let b = make_upstream("b");
        let c = make_upstream("c");
        let d = make_upstream("d");
        a.active.store(2, Ordering::Relaxed);
        b.set_enabled(false);
        c.active.store(1, Ordering::Relaxed);
        d.active.store(1, Ordering::Relaxed);
        make_unhealthy(&d);
        let group = test_group(vec![a.clone(), b.clone(), c.clone(), d.clone()]);
        let (target, identity) = test_request_parts();
        let request = crate::RouteRequest {
            target: &target,
            source: None,
            listener: "test",
            inbound_protocol: ProtocolId::Http,
            identity: &identity,
            transport: crate::TransportKind::Tcp,
        };
        let candidates = vec![a.clone(), b.clone(), c.clone(), d.clone()];

        for expected in [&c, &d, &c, &d] {
            let preview = scheduler
                .preview_enabled(&group, &candidates, &request)
                .unwrap();
            assert!(Arc::ptr_eq(&preview, expected));
            let selected = scheduler
                .select_enabled(&group, &candidates, &request)
                .unwrap();
            assert!(Arc::ptr_eq(&selected, expected));
        }
    }

    #[test]
    fn random_preview_enabled_does_not_consume_rng() {
        let rng = Arc::new(DeterministicRandom::new(vec![1, 0]));
        let scheduler = RandomScheduler::with_rng(rng);
        let a = make_upstream("a");
        let b = make_upstream("b");
        let c = make_upstream("c");
        b.set_enabled(false);
        let group = test_group(vec![a.clone(), b.clone(), c.clone()]);
        let (target, identity) = test_request_parts();
        let request = crate::RouteRequest {
            target: &target,
            source: None,
            listener: "test",
            inbound_protocol: ProtocolId::Http,
            identity: &identity,
            transport: crate::TransportKind::Tcp,
        };
        let candidates = vec![a.clone(), b.clone(), c.clone()];

        for _ in 0..3 {
            let preview = scheduler
                .preview_enabled(&group, &candidates, &request)
                .unwrap();
            assert!(Arc::ptr_eq(&preview, &a));
        }
        let first = scheduler
            .select_enabled(&group, &candidates, &request)
            .unwrap();
        assert!(Arc::ptr_eq(&first, &c), "preview must not consume the RNG");
        let second = scheduler
            .select_enabled(&group, &candidates, &request)
            .unwrap();
        assert!(Arc::ptr_eq(&second, &a));
    }
}
