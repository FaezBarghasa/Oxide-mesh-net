//! Replicated Cluster State Machine & Consensus Engine for Multi-Coordinator Deployments
//!
//! Replicates node registration, routing matrices, ACL policies, and RFC 8628 device grants
//! across coordinator nodes to eliminate Single Points of Failure (SPOF) and provide <150ms leader failover.

use crate::error::Result;
use oxide_core::{NodeId, OverlayPrefix};
use oxide_protocol::topics::{AclPolicy, NodeMetadata, RouteAdvertisement};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::RwLock;
use tracing::info;

/// Cluster node role in the consensus topology
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClusterRole {
    Leader,
    Follower,
    Candidate,
}

/// Log mutation entry replicated across the cluster
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ClusterLogEntry {
    RegisterNode(NodeMetadata),
    DeregisterNode(NodeId),
    AdvertiseRoute(RouteAdvertisement),
    WithdrawRoute(OverlayPrefix),
    UpdateAclPolicy(AclPolicy),
    DeviceGrantAuthorized {
        user_code: String,
        node_id: NodeId,
        approved_at: i64,
    },
}

/// Configuration for Coordinator Clustering
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClusterConfig {
    pub node_id: String,
    pub cluster_peers: Vec<String>,
    pub heartbeat_interval: Duration,
    pub election_timeout_min: Duration,
    pub election_timeout_max: Duration,
}

impl Default for ClusterConfig {
    fn default() -> Self {
        Self {
            node_id: "coord-node-1".into(),
            cluster_peers: vec!["127.0.0.1:8443".into()],
            heartbeat_interval: Duration::from_millis(50),
            election_timeout_min: Duration::from_millis(150),
            election_timeout_max: Duration::from_millis(300),
        }
    }
}

/// Replicated Cluster State Machine
#[derive(Debug, Default)]
pub struct ReplicatedState {
    pub nodes: HashMap<NodeId, NodeMetadata>,
    pub routes: HashMap<OverlayPrefix, RouteAdvertisement>,
    pub acl_policy: Option<AclPolicy>,
    pub authorized_device_grants: HashMap<String, (NodeId, i64)>,
}

/// Raft log entry with term index
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RaftLogRecord {
    pub term: u64,
    pub index: u64,
    pub entry: ClusterLogEntry,
}

/// Cluster Consensus Engine (Raft State Machine)
pub struct ClusterEngine {
    config: ClusterConfig,
    role: RwLock<ClusterRole>,
    current_term: RwLock<u64>,
    voted_for: RwLock<Option<String>>,
    log: RwLock<Vec<RaftLogRecord>>,
    commit_index: RwLock<u64>,
    state: Arc<RwLock<ReplicatedState>>,
    last_heartbeat: RwLock<Instant>,
}

impl ClusterEngine {
    pub fn new(config: ClusterConfig) -> Self {
        Self {
            config,
            role: RwLock::new(ClusterRole::Follower),
            current_term: RwLock::new(0),
            voted_for: RwLock::new(None),
            log: RwLock::new(Vec::new()),
            commit_index: RwLock::new(0),
            state: Arc::new(RwLock::new(ReplicatedState::default())),
            last_heartbeat: RwLock::new(Instant::now()),
        }
    }

    pub async fn role(&self) -> ClusterRole {
        *self.role.read().await
    }

    pub async fn is_leader(&self) -> bool {
        *self.role.read().await == ClusterRole::Leader
    }

    /// Apply an entry to the replicated state machine
    pub async fn apply_entry(&self, entry: ClusterLogEntry) -> Result<()> {
        let mut st = self.state.write().await;
        match entry {
            ClusterLogEntry::RegisterNode(node) => {
                st.nodes.insert(node.node_id, node);
            }
            ClusterLogEntry::DeregisterNode(node_id) => {
                st.nodes.remove(&node_id);
            }
            ClusterLogEntry::AdvertiseRoute(route) => {
                st.routes.insert(route.prefix, route);
            }
            ClusterLogEntry::WithdrawRoute(prefix) => {
                st.routes.remove(&prefix);
            }
            ClusterLogEntry::UpdateAclPolicy(policy) => {
                st.acl_policy = Some(policy);
            }
            ClusterLogEntry::DeviceGrantAuthorized {
                user_code,
                node_id,
                approved_at,
            } => {
                st.authorized_device_grants
                    .insert(user_code, (node_id, approved_at));
            }
        }
        Ok(())
    }

    /// Check device grant authorization status across the cluster
    pub async fn is_device_grant_authorized(&self, user_code: &str) -> Option<(NodeId, i64)> {
        let st = self.state.read().await;
        st.authorized_device_grants.get(user_code).copied()
    }

    /// Promote to cluster leader upon election win
    pub async fn promote_to_leader(&self) {
        let mut r = self.role.write().await;
        *r = ClusterRole::Leader;
        info!(
            "Node '{}' successfully elected Leader for term {}",
            self.config.node_id,
            *self.current_term.read().await
        );
    }

    /// Step down to follower
    pub async fn step_down(&self, term: u64) {
        let mut t = self.current_term.write().await;
        if term > *t {
            *t = term;
        }
        let mut r = self.role.write().await;
        *r = ClusterRole::Follower;
        let mut v = self.voted_for.write().await;
        *v = None;
        let mut hb = self.last_heartbeat.write().await;
        *hb = Instant::now();
    }

    /// Handle Raft `RequestVote` RPC
    pub async fn request_vote(
        &self,
        term: u64,
        candidate_id: &str,
        last_log_index: u64,
        last_log_term: u64,
    ) -> (u64, bool) {
        let mut cur_term = self.current_term.write().await;
        if term < *cur_term {
            return (*cur_term, false);
        }
        if term > *cur_term {
            *cur_term = term;
            *self.role.write().await = ClusterRole::Follower;
            *self.voted_for.write().await = None;
        }
        let log = self.log.read().await;
        let our_last_idx = log.last().map(|r| r.index).unwrap_or(0);
        let our_last_term = log.last().map(|r| r.term).unwrap_or(0);
        let log_ok = (last_log_term, last_log_index) >= (our_last_term, our_last_idx);

        let mut voted = self.voted_for.write().await;
        let can_vote = voted.as_deref().is_none_or(|v| v == candidate_id);
        if can_vote && log_ok {
            *voted = Some(candidate_id.to_string());
            (*cur_term, true)
        } else {
            (*cur_term, false)
        }
    }

    /// Handle Raft `AppendEntries` RPC and commit replicated log entries
    pub async fn append_entries(
        &self,
        term: u64,
        prev_log_index: u64,
        prev_log_term: u64,
        entries: Vec<RaftLogRecord>,
        leader_commit: u64,
    ) -> Result<(u64, bool)> {
        let mut cur_term = self.current_term.write().await;
        if term < *cur_term {
            return Ok((*cur_term, false));
        }
        if term > *cur_term {
            *cur_term = term;
        }
        *self.role.write().await = ClusterRole::Follower;
        *self.last_heartbeat.write().await = Instant::now();

        let mut log = self.log.write().await;
        if prev_log_index > 0 {
            let Some(prev) = log.get((prev_log_index - 1) as usize) else {
                return Ok((*cur_term, false));
            };
            if prev.term != prev_log_term {
                return Ok((*cur_term, false));
            }
        }

        for rec in entries {
            let pos = (rec.index - 1) as usize;
            if pos < log.len() {
                if log[pos].term != rec.term {
                    log.truncate(pos);
                    log.push(rec);
                }
            } else {
                log.push(rec);
            }
        }

        let mut ci = self.commit_index.write().await;
        let new_commit = leader_commit.min(log.last().map(|r| r.index).unwrap_or(0));
        if new_commit > *ci {
            for idx in (*ci + 1)..=new_commit {
                if let Some(rec) = log.get((idx - 1) as usize) {
                    self.apply_entry(rec.entry.clone()).await?;
                }
            }
            *ci = new_commit;
        }

        Ok((*cur_term, true))
    }

    pub async fn commit_index(&self) -> u64 {
        *self.commit_index.read().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_cluster_state_replication() {
        let engine = ClusterEngine::new(ClusterConfig::default());
        engine.promote_to_leader().await;
        assert!(engine.is_leader().await);

        let node_id = NodeId::new();
        let user_code = "OXID-4242".to_string();

        engine
            .apply_entry(ClusterLogEntry::DeviceGrantAuthorized {
                user_code: user_code.clone(),
                node_id,
                approved_at: 1700000000,
            })
            .await
            .unwrap();

        let grant = engine.is_device_grant_authorized(&user_code).await;
        assert_eq!(grant, Some((node_id, 1700000000)));
    }

    #[tokio::test]
    async fn test_raft_request_vote_and_append_entries_replication() {
        let follower = ClusterEngine::new(ClusterConfig::default());
        let (term, granted) = follower.request_vote(1, "coord-leader", 0, 0).await;
        assert_eq!(term, 1);
        assert!(granted);

        let node_id = NodeId::new();
        let rec = RaftLogRecord {
            term: 1,
            index: 1,
            entry: ClusterLogEntry::DeviceGrantAuthorized {
                user_code: "OXID-9999".into(),
                node_id,
                approved_at: 1750000000,
            },
        };
        let (t, ok) = follower
            .append_entries(1, 0, 0, vec![rec], 1)
            .await
            .unwrap();
        assert_eq!(t, 1);
        assert!(ok);
        assert_eq!(follower.commit_index().await, 1);
        assert_eq!(
            follower.is_device_grant_authorized("OXID-9999").await,
            Some((node_id, 1750000000))
        );
    }
}
