use std::collections::{HashMap, HashSet};

use crate::contracts::{
    AiEventRecord, AiReconcilePair, AiReconcileReport, AiTimestampKind, AiUsageGranularity,
    AI_RECONCILE_MIN_OUTPUT_TOKENS, DEFAULT_AI_RECONCILE_END_ALIGN_SECS,
};

#[derive(Debug, Clone)]
pub struct ReconcileParams {
    pub before_secs: i64,
    pub after_secs: i64,
    pub end_align_secs: i64,
}

impl Default for ReconcileParams {
    fn default() -> Self {
        Self {
            before_secs: crate::contracts::DEFAULT_AI_RECONCILE_BEFORE_SECS,
            after_secs: crate::contracts::DEFAULT_AI_RECONCILE_AFTER_SECS,
            end_align_secs: DEFAULT_AI_RECONCILE_END_ALIGN_SECS,
        }
    }
}

/// Computes the Route 2 reference interval `[net_min, net_max]` without mutating
/// either source ledger.
///
/// - Confirmed duplicates: explicit user verdicts (`verdict == 'duplicate'`) OR
///   unique verified `shared_request_key` matches with compatible counts.
/// - Possible duplicates: indirect evidence only (time window + compatible token
///   counts). Model aliases only help deterministic candidate ordering and never
///   trigger auto-deduction.
/// - `net_min` solves a 1-to-1 maximum-weight matching (weight = local token total)
///   over the remaining possible candidates so no single event is ever deducted twice.
pub fn compute_reconcile_report(
    local_events: &[AiEventRecord],
    domain_events: &[AiEventRecord],
    aliases: &HashSet<(String, String, String, String)>,
    decisions: &[(String, String, String)],
    params: &ReconcileParams,
    incomplete_scope: bool,
) -> AiReconcileReport {
    let raw_local_total: i64 = local_events.iter().map(AiEventRecord::total_tokens).sum();
    let raw_domain_total: i64 = domain_events.iter().map(AiEventRecord::total_tokens).sum();
    let raw_total_tokens = raw_local_total.saturating_add(raw_domain_total);

    let local_idx: HashMap<&str, usize> = local_events
        .iter()
        .enumerate()
        .map(|(i, e)| (e.event_key.as_str(), i))
        .collect();
    let domain_idx: HashMap<&str, usize> = domain_events
        .iter()
        .enumerate()
        .map(|(i, e)| (e.event_key.as_str(), i))
        .collect();

    let mut used_local = vec![false; local_events.len()];
    let mut used_domain = vec![false; domain_events.len()];
    let mut separated: HashSet<(&str, &str)> = HashSet::new();
    let mut confirmed_count = 0usize;
    let mut confirmed_deduct_tokens = 0i64;

    // 1. Apply explicit manual verdicts first.
    for (lk, dk, verdict) in decisions {
        if verdict == "separate" {
            separated.insert((lk.as_str(), dk.as_str()));
            continue;
        }
        if verdict == "duplicate" {
            if let (Some(&li), Some(&di)) = (local_idx.get(lk.as_str()), domain_idx.get(dk.as_str())) {
                if !used_local[li] && !used_domain[di] {
                    used_local[li] = true;
                    used_domain[di] = true;
                    confirmed_count += 1;
                    // Retain domain usage/cost and deduct local duplicate.
                    confirmed_deduct_tokens =
                        confirmed_deduct_tokens.saturating_add(local_events[li].total_tokens());
                }
            }
        }
    }

    // 2. Match unique verified shared_request_key pairs with compatible token counts.
    let mut local_by_shared: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut domain_by_shared: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, e) in local_events.iter().enumerate() {
        if !used_local[i] && is_candidate(e) {
            if let Some(k) = e.shared_request_key.as_deref().filter(|s| !s.is_empty()) {
                local_by_shared.entry(k).or_default().push(i);
            }
        }
    }
    for (j, e) in domain_events.iter().enumerate() {
        if !used_domain[j] && is_candidate(e) {
            if let Some(k) = e.shared_request_key.as_deref().filter(|s| !s.is_empty()) {
                domain_by_shared.entry(k).or_default().push(j);
            }
        }
    }
    for (shared, ls) in local_by_shared {
        let Some(ds) = domain_by_shared.get(shared) else {
            continue;
        };
        if ls.len() == 1 && ds.len() == 1 {
            let li = ls[0];
            let di = ds[0];
            let le = &local_events[li];
            let de = &domain_events[di];
            if separated.contains(&(le.event_key.as_str(), de.event_key.as_str())) {
                continue;
            }
            if tokens_compatible(le, de) {
                used_local[li] = true;
                used_domain[di] = true;
                confirmed_count += 1;
                confirmed_deduct_tokens = confirmed_deduct_tokens.saturating_add(le.total_tokens());
            }
        }
    }

    // 3. Collect possible duplicate edges (never auto-deducted).
    let mut edges: Vec<(usize, usize, i64, bool, &'static str)> = Vec::new();
    for (li, le) in local_events.iter().enumerate() {
        if used_local[li] || !is_candidate(le) {
            continue;
        }
        for (di, de) in domain_events.iter().enumerate() {
            if used_domain[di] || !is_candidate(de) {
                continue;
            }
            if separated.contains(&(le.event_key.as_str(), de.event_key.as_str())) {
                continue;
            }
            let Some((diff, time_reason)) = time_aligned(le, de, params) else {
                continue;
            };
            if !tokens_compatible(le, de) {
                continue;
            }
            let alias_matched = aliases.contains(&(
                le.source_id.clone(),
                le.model_raw.clone(),
                de.source_id.clone(),
                de.model_raw.clone(),
            ));
            edges.push((li, di, diff, alias_matched, time_reason));
        }
    }

    // Deterministic presentation ordering: alias match, smallest time diff, event keys.
    edges.sort_by(|a, b| {
        b.3.cmp(&a.3)
            .then_with(|| a.2.abs().cmp(&b.2.abs()))
            .then_with(|| local_events[a.0].event_key.cmp(&local_events[b.0].event_key))
            .then_with(|| domain_events[a.1].event_key.cmp(&domain_events[b.1].event_key))
    });

    let possible_pairs: Vec<AiReconcilePair> = edges
        .iter()
        .map(|&(li, di, diff, alias_matched, reason)| AiReconcilePair {
            local: local_events[li].clone(),
            domain: domain_events[di].clone(),
            ts_diff_secs: diff,
            reason: if alias_matched {
                format!("{reason} · 已记录别名")
            } else {
                reason.to_string()
            },
            alias_matched,
        })
        .collect();

    // 4. Compute exact upper bound on possible deduction using 1-to-1 matching
    //    over active candidate vertices (weight = local event's total tokens).
    let possible_deduct_max_tokens = max_one_to_one_local_deduction(local_events, domain_events, &edges);

    let net_max_tokens = raw_total_tokens.saturating_sub(confirmed_deduct_tokens);
    let net_min_tokens = net_max_tokens.saturating_sub(possible_deduct_max_tokens).max(0);

    AiReconcileReport {
        raw_total_tokens,
        net_min_tokens,
        net_max_tokens,
        confirmed_count,
        confirmed_deduct_tokens,
        possible_deduct_max_tokens,
        possible_pairs,
        incomplete_scope,
    }
}

fn is_candidate(ev: &AiEventRecord) -> bool {
    ev.day > 0
        && ev.ts > 0
        && ev.usage_granularity == AiUsageGranularity::Request
        && ev.request_count == Some(1)
        && ev.output_tokens.max(ev.total_output_tokens) >= AI_RECONCILE_MIN_OUTPUT_TOKENS
}

fn time_aligned(
    local: &AiEventRecord,
    domain: &AiEventRecord,
    p: &ReconcileParams,
) -> Option<(i64, &'static str)> {
    let local_end = match (local.timestamp_kind, local.duration_ms) {
        (AiTimestampKind::End, _) => Some(local.ts),
        (AiTimestampKind::Start, Some(ms)) if ms >= 0 => Some(local.ts.saturating_add(ms / 1000)),
        _ => None,
    };
    let domain_end = match (domain.timestamp_kind, domain.duration_ms) {
        (AiTimestampKind::End, _) => Some(domain.ts),
        (AiTimestampKind::Start, Some(ms)) if ms >= 0 => Some(domain.ts.saturating_add(ms / 1000)),
        _ => None,
    };

    if let (Some(le), Some(de)) = (local_end, domain_end) {
        let diff = de.saturating_sub(le);
        if diff.abs() <= p.end_align_secs {
            return Some((diff, "结束时间相近"));
        }
        return None;
    }

    if local.timestamp_kind == AiTimestampKind::Start && domain_end.is_some() {
        let diff = domain_end.unwrap().saturating_sub(local.ts);
        if diff >= -p.before_secs && diff <= p.after_secs {
            return Some((diff, "时间窗吻合"));
        }
        return None;
    }

    // Unknown timestamp semantics: still allow hinting within wider asymmetric envelope.
    let diff = domain.ts.saturating_sub(local.ts);
    if diff >= -p.after_secs.max(p.before_secs) && diff <= p.after_secs.max(p.before_secs) {
        Some((diff, "时间语义未知（仅候选）"))
    } else {
        None
    }
}

fn tokens_compatible(a: &AiEventRecord, b: &AiEventRecord) -> bool {
    let out_match = a.output_tokens == b.output_tokens
        || a.total_output_tokens == b.output_tokens
        || a.output_tokens == b.total_output_tokens
        || a.total_output_tokens == b.total_output_tokens;
    if !out_match {
        return false;
    }
    a.input_tokens == b.input_tokens
        || a.total_input_tokens == b.input_tokens
        || a.input_tokens == b.total_input_tokens
        || a.total_input_tokens == b.total_input_tokens
}

/// Exact maximum-weight 1-to-1 bipartite matching where every edge incident on local vertex
/// `li` has identical weight `local_events[li].total_tokens()`.
/// By the matroid property of transversal matroids, sorting local vertices in descending
/// weight order and greedily checking Kuhn's augmenting path finds the exact global maximum!
fn max_one_to_one_local_deduction(
    local_events: &[AiEventRecord],
    domain_events: &[AiEventRecord],
    edges: &[(usize, usize, i64, bool, &'static str)],
) -> i64 {
    if edges.is_empty() {
        return 0;
    }
    let mut adj: HashMap<usize, Vec<usize>> = HashMap::new();
    for &(li, di, _, _, _) in edges {
        adj.entry(li).or_default().push(di);
    }
    let mut locals: Vec<usize> = adj.keys().copied().collect();
    locals.sort_by(|&a, &b| {
        local_events[b]
            .total_tokens()
            .cmp(&local_events[a].total_tokens())
            .then_with(|| a.cmp(&b))
    });

    let mut match_domain: Vec<Option<usize>> = vec![None; domain_events.len()];
    let mut total_deduct = 0i64;
    for li in locals {
        let mut visited = vec![false; domain_events.len()];
        if try_augment(li, &adj, &mut visited, &mut match_domain) {
            total_deduct = total_deduct.saturating_add(local_events[li].total_tokens());
        }
    }
    total_deduct
}

fn try_augment(
    li: usize,
    adj: &HashMap<usize, Vec<usize>>,
    visited: &mut [bool],
    match_domain: &mut [Option<usize>],
) -> bool {
    let Some(neighbors) = adj.get(&li) else {
        return false;
    };
    for &di in neighbors {
        if visited[di] {
            continue;
        }
        visited[di] = true;
        if match_domain[di].is_none()
            || try_augment(match_domain[di].unwrap(), adj, visited, match_domain)
        {
            match_domain[di] = Some(li);
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{AI_SOURCE_CUSTOM_DOMAIN_API, AI_SOURCE_LOCAL_TOOL};

    fn ev(
        key: &str,
        kind: &str,
        ts: i64,
        ts_kind: AiTimestampKind,
        duration_ms: Option<i64>,
        inp: i64,
        cache_r: i64,
        out: i64,
        reasoning: i64,
    ) -> AiEventRecord {
        AiEventRecord {
            event_key: key.to_string(),
            ts,
            day: 20270101,
            hour_ts: 1_798_800_000,
            duration_ms,
            timestamp_kind: ts_kind,
            usage_granularity: AiUsageGranularity::Request,
            source_kind: kind.to_string(),
            source_id: if kind == AI_SOURCE_LOCAL_TOOL {
                "antigravity".to_string()
            } else {
                "domain:y".to_string()
            },
            model_raw: "m".to_string(),
            model_norm: "m".to_string(),
            input_tokens: inp,
            cache_read_tokens: cache_r,
            output_tokens: out,
            reasoning_tokens: reasoning,
            request_count: Some(1),
            total_input_tokens: inp + cache_r,
            total_output_tokens: out + reasoning,
            ..Default::default()
        }
    }

    #[test]
    fn matches_reasoning_split_vs_combined_and_asymmetric_window() {
        let local = vec![ev(
            "l1",
            AI_SOURCE_LOCAL_TOOL,
            1_798_800_000,
            AiTimestampKind::Start,
            None,
            100,
            500,
            40,
            60,
        )];
        let domain = vec![ev(
            "d1",
            AI_SOURCE_CUSTOM_DOMAIN_API,
            1_798_800_075,
            AiTimestampKind::End,
            None,
            600,
            0,
            100,
            0,
        )];
        let rep = compute_reconcile_report(
            &local,
            &domain,
            &HashSet::new(),
            &[],
            &ReconcileParams::default(),
            false,
        );
        assert_eq!(rep.confirmed_count, 0);
        assert_eq!(rep.possible_pairs.len(), 1);
        assert_eq!(rep.net_max_tokens, 1400);
        assert_eq!(rep.net_min_tokens, 700);
    }

    #[test]
    fn alias_never_auto_deducts_and_shared_candidate_never_double_deducts() {
        let l1 = ev("l1", AI_SOURCE_LOCAL_TOOL, 1_798_800_000, AiTimestampKind::End, None, 100, 0, 50, 0);
        let l2 = ev("l2", AI_SOURCE_LOCAL_TOOL, 1_798_800_002, AiTimestampKind::End, None, 100, 0, 50, 0);
        let d1 = ev("d1", AI_SOURCE_CUSTOM_DOMAIN_API, 1_798_800_001, AiTimestampKind::End, None, 100, 0, 50, 0);
        let mut aliases = HashSet::new();
        aliases.insert(("antigravity".into(), "m".into(), "domain:y".into(), "m".into()));

        let rep = compute_reconcile_report(
            &[l1, l2],
            &[d1],
            &aliases,
            &[],
            &ReconcileParams::default(),
            false,
        );
        assert_eq!(rep.confirmed_count, 0, "alias must not auto-deduct");
        assert_eq!(rep.possible_deduct_max_tokens, 150, "only one local event can pair with d1");
        assert_eq!(rep.net_max_tokens, 450);
        assert_eq!(rep.net_min_tokens, 300);
    }
}
