use crate::k8s::contexts::ClusterPool;
use crate::k8s::resources::{ResourceItem, ResourceSpec};
use crate::k8s::runtime;
use crate::k8s::watcher::{
    NodeMetric, PodMetric, fetch_node_metrics_result, fetch_pod_metrics_result,
};
use futures::StreamExt;
use kube::api::{Api, DynamicObject};
use kube::runtime::watcher::{Config as WatcherConfig, Event as WatchEvent, watcher};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::AbortHandle;

/// How long an active Watch stream stays warm after its last UI subscriber drops.
/// Keeps tab switching (`Deployments -> Pod Detail -> Back`) 0ms with zero re-LIST.
const WATCH_GRACE_TTL: Duration = Duration::from_secs(60);

/// Coalesce rapid Watch Apply/Delete bursts into a single UI notification (Aptakube `de()` pattern).
const EVENT_COALESCE_WINDOW: Duration = Duration::from_millis(45);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StreamKey {
    pub context: String,
    pub spec_path: String,
    pub scope_ns: Option<String>,
}

#[derive(Debug, Clone)]
pub struct StreamStatus {
    pub loading: bool,
    pub error: Option<String>,
}

#[derive(Default)]
struct ResourceBucket {
    items_by_uid: HashMap<String, ResourceItem>,
    name_index: HashMap<(Option<String>, String), String>,
    connected: bool,
    listing: bool,
    error: Option<String>,
}

impl ResourceBucket {
    fn preserve_runtime_fields(prev: &ResourceItem, next: &mut ResourceItem) {
        if prev.cpu_usage_m.is_some() || prev.mem_usage_bytes.is_some() {
            next.apply_metrics(prev.cpu_usage_m, prev.mem_usage_bytes);
        }
        if prev.kind == "Node" {
            if let Some(pods) = prev.node_pods_count {
                next.apply_node_allocation(
                    pods,
                    prev.node_ds_pods_count.unwrap_or(0),
                    prev.cpu_req_m.unwrap_or(0.0),
                    prev.mem_req_bytes.unwrap_or(0),
                );
            }
        }
    }

    fn is_helm_release(item: &ResourceItem) -> bool {
        item.api_version == "helm/v1" && item.kind == "Release"
    }

    fn helm_revision(item: &ResourceItem) -> i64 {
        item.columns
            .get(2)
            .and_then(|s| s.parse::<i64>().ok())
            .or_else(|| item.labels.get("version").and_then(|s| s.parse::<i64>().ok()))
            .unwrap_or(0)
    }

    /// Aptakube `qF.add()` semantics:
    /// - Guard against stale terminating objects with an older creationTimestamp overwriting a recreated object.
    /// - Preserve cached live metrics & node allocations when updating an existing UID.
    /// - For Helm Releases (`helm/v1/Release`), keep all revision Secrets in `items_by_uid` for the History tab
    ///   while keeping `name_index` pointing to the highest revision.
    fn upsert(&mut self, mut item: ResourceItem) {
        let name_key = (item.namespace.clone(), item.name.clone());
        if Self::is_helm_release(&item) {
            let incoming_rev = Self::helm_revision(&item);
            let update_latest = match self
                .name_index
                .get(&name_key)
                .and_then(|uid| self.items_by_uid.get(uid))
            {
                Some(existing) => {
                    existing.uid == item.uid || incoming_rev >= Self::helm_revision(existing)
                }
                None => true,
            };
            if update_latest {
                self.name_index.insert(name_key, item.uid.clone());
            }
            self.items_by_uid.insert(item.uid.clone(), item);
            return;
        }
        if let Some(existing_uid) = self.name_index.get(&name_key).cloned() {
            if existing_uid != item.uid {
                let incoming_terminating = item.raw.pointer("/metadata/deletionTimestamp").is_some();
                if incoming_terminating {
                    if let Some(existing) = self.items_by_uid.get(&existing_uid) {
                        if item.created_at < existing.created_at {
                            return;
                        }
                    }
                }
                self.items_by_uid.remove(&existing_uid);
            } else if let Some(prev) = self.items_by_uid.get(&existing_uid) {
                Self::preserve_runtime_fields(prev, &mut item);
            }
        }
        self.name_index.insert(name_key, item.uid.clone());
        self.items_by_uid.insert(item.uid.clone(), item);
    }

    /// Aptakube `qF.removeByName()` / UID-safe deletion: only removes matching UID.
    fn delete_uid(&mut self, uid: &str) {
        if let Some(removed) = self.items_by_uid.remove(uid) {
            let name_key = (removed.namespace.clone(), removed.name.clone());
            if self.name_index.get(&name_key).map(|u| u.as_str()) == Some(uid) {
                if Self::is_helm_release(&removed) {
                    if let Some(best) = self
                        .items_by_uid
                        .values()
                        .filter(|i| i.namespace == removed.namespace && i.name == removed.name)
                        .max_by_key(|i| Self::helm_revision(i))
                    {
                        self.name_index.insert(name_key, best.uid.clone());
                    } else {
                        self.name_index.remove(&name_key);
                    }
                } else {
                    self.name_index.remove(&name_key);
                }
            }
        }
    }

    /// Atomically replace snapshot on `InitDone`, dropping stale objects that disappeared while
    /// disconnected while preserving live metrics on surviving UIDs.
    fn replace_snapshot(&mut self, incoming: Vec<ResourceItem>) {
        let prev_map = std::mem::take(&mut self.items_by_uid);
        self.name_index.clear();
        for mut item in incoming {
            if let Some(prev) = prev_map.get(&item.uid) {
                Self::preserve_runtime_fields(prev, &mut item);
            }
            let name_key = (item.namespace.clone(), item.name.clone());
            if Self::is_helm_release(&item) {
                let incoming_rev = Self::helm_revision(&item);
                let update_latest = match self
                    .name_index
                    .get(&name_key)
                    .and_then(|uid| self.items_by_uid.get(uid))
                {
                    Some(existing) => incoming_rev >= Self::helm_revision(existing),
                    None => true,
                };
                if update_latest {
                    self.name_index.insert(name_key, item.uid.clone());
                }
            } else {
                self.name_index.insert(name_key, item.uid.clone());
            }
            self.items_by_uid.insert(item.uid.clone(), item);
        }
    }

    fn filtered_items(&self, namespaces: &[String], is_namespaced: bool) -> Vec<ResourceItem> {
        // For Helm Releases, deduplicate to only the latest revision per (namespace, release_name),
        // matching Aptakube's `helm/v1/Release` list view while keeping all revisions for History.
        if self.items_by_uid.values().next().is_some_and(Self::is_helm_release) {
            return self
                .name_index
                .values()
                .filter_map(|uid| self.items_by_uid.get(uid))
                .filter(|item| matches_ns(item, namespaces, is_namespaced))
                .cloned()
                .collect();
        }
        self.items_by_uid
            .values()
            .filter(|item| matches_ns(item, namespaces, is_namespaced))
            .cloned()
            .collect()
    }

    fn all_revisions_for_name(&self, namespace: Option<&str>, name: &str) -> Vec<ResourceItem> {
        let mut revs: Vec<ResourceItem> = self
            .items_by_uid
            .values()
            .filter(|i| i.name == name && i.namespace.as_deref() == namespace)
            .cloned()
            .collect();
        revs.sort_by(|a, b| {
            Self::helm_revision(b)
                .cmp(&Self::helm_revision(a))
                .then_with(|| b.created_at.cmp(&a.created_at))
        });
        revs
    }

    fn get_by_name(&self, namespace: Option<&str>, name: &str) -> Option<ResourceItem> {
        let key = (namespace.map(String::from), name.to_string());
        let uid = self.name_index.get(&key)?;
        self.items_by_uid.get(uid).cloned()
    }
}

struct StreamEntry {
    bucket: Arc<RwLock<ResourceBucket>>,
    notify_tx: watch::Sender<u64>,
    subscribers: usize,
    watch_abort: AbortHandle,
    grace_abort: Option<AbortHandle>,
}

/// Shared, deduplicated Kubernetes Informer + Cache Hub modeled after Aptakube v1.23.2.
///
/// - Multiple views watching the same `(context, kind)` share ONE Kubernetes Watch stream.
/// - Streams stay warm for 60s (`WATCH_GRACE_TTL`) after the last subscriber drops, enabling 0ms tab switches.
/// - Idle snapshots remain in memory for instant stale-while-revalidate hydration on revisit.
/// - Metrics (`NodeMetrics` / `PodMetrics`) are cached with TTL so all views share live metrics without redundant API calls.
#[derive(Default)]
pub struct ResourceStore {
    streams: Mutex<HashMap<StreamKey, StreamEntry>>,
    snapshots: RwLock<HashMap<StreamKey, HashMap<String, ResourceItem>>>,
    node_metrics: RwLock<HashMap<String, (Instant, HashMap<String, NodeMetric>)>>,
    pod_metrics: RwLock<HashMap<String, (Instant, HashMap<String, PodMetric>)>>,
}

pub struct WatchSubscription {
    store: Arc<ResourceStore>,
    key: StreamKey,
    rx: watch::Receiver<u64>,
}

impl WatchSubscription {
    pub fn items(&self, namespaces: &[String], is_namespaced: bool) -> Vec<ResourceItem> {
        self.store.items_for_key(&self.key, namespaces, is_namespaced)
    }

    pub fn get_by_name(&self, namespace: Option<&str>, name: &str) -> Option<ResourceItem> {
        self.store.get_for_key(&self.key, namespace, name)
    }

    pub fn all_revisions_for_name(&self, namespace: Option<&str>, name: &str) -> Vec<ResourceItem> {
        self.store.all_revisions_for_key(&self.key, namespace, name)
    }

    pub fn status(&self) -> StreamStatus {
        self.store.stream_status(&self.key)
    }

    pub fn context(&self) -> &str {
        &self.key.context
    }

    pub async fn changed(&mut self) -> bool {
        self.rx.changed().await.is_ok()
    }
}

impl Drop for WatchSubscription {
    fn drop(&mut self) {
        self.store.release_subscriber(&self.key);
    }
}

/// Await the next change on any subscription in a slice (returns `false` if all channels closed).
pub async fn wait_any_change(subs: &mut [WatchSubscription]) -> bool {
    if subs.is_empty() {
        std::future::pending::<()>().await;
        return false;
    }
    let futs: Vec<_> = subs
        .iter_mut()
        .map(|s| Box::pin(s.changed()))
        .collect();
    let (ok, _, _) = futures::future::select_all(futs).await;
    ok
}

impl ResourceStore {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn resolve_stream_key(
        streams: &HashMap<StreamKey, StreamEntry>,
        context: &str,
        namespaces: &[String],
        spec: &ResourceSpec,
    ) -> StreamKey {
        let cluster_key = StreamKey {
            context: context.to_string(),
            spec_path: spec.path.clone(),
            scope_ns: None,
        };
        if !spec.namespaced || namespaces.len() != 1 {
            return cluster_key;
        }
        // Reuse an already-running cluster-wide watch instead of opening a redundant namespaced watch
        if streams.contains_key(&cluster_key) {
            return cluster_key;
        }
        StreamKey {
            context: context.to_string(),
            spec_path: spec.path.clone(),
            scope_ns: Some(namespaces[0].clone()),
        }
    }

    /// Subscribe to a shared, deduplicated Watch stream for `(context, spec, namespaces)`.
    pub fn subscribe(
        self: &Arc<Self>,
        pool: &ClusterPool,
        context: &str,
        namespaces: &[String],
        spec: &ResourceSpec,
    ) -> WatchSubscription {
        let mut streams = self.streams.lock().unwrap();
        let key = Self::resolve_stream_key(&streams, context, namespaces, spec);

        if let Some(entry) = streams.get_mut(&key) {
            entry.subscribers += 1;
            if let Some(grace) = entry.grace_abort.take() {
                grace.abort();
            }
            let rx = entry.notify_tx.subscribe();
            return WatchSubscription {
                store: Arc::clone(self),
                key,
                rx,
            };
        }

        let entry = self.spawn_stream_locked(pool, &key, spec);
        let rx = entry.notify_tx.subscribe();
        streams.insert(key.clone(), entry);
        WatchSubscription {
            store: Arc::clone(self),
            key,
            rx,
        }
    }

    /// Force an immediate reconnect/relist for `(context, spec, namespaces)` (e.g. user clicked Refresh).
    pub fn force_resync(
        self: &Arc<Self>,
        pool: &ClusterPool,
        context: &str,
        namespaces: &[String],
        spec: &ResourceSpec,
    ) -> WatchSubscription {
        let mut streams = self.streams.lock().unwrap();
        let key = Self::resolve_stream_key(&streams, context, namespaces, spec);
        if let Some(old) = streams.remove(&key) {
            old.watch_abort.abort();
            if let Some(grace) = old.grace_abort {
                grace.abort();
            }
        }
        let entry = self.spawn_stream_locked(pool, &key, spec);
        let rx = entry.notify_tx.subscribe();
        streams.insert(key.clone(), entry);
        WatchSubscription {
            store: Arc::clone(self),
            key,
            rx,
        }
    }

    fn spawn_stream_locked(
        self: &Arc<Self>,
        pool: &ClusterPool,
        key: &StreamKey,
        spec: &ResourceSpec,
    ) -> StreamEntry {
        // Seed new stream with any warm snapshot so subscribers paint instantly (stale-while-revalidate)
        let mut initial_bucket = ResourceBucket {
            listing: true,
            ..Default::default()
        };
        if let Ok(snaps) = self.snapshots.read() {
            if let Some(cached) = snaps.get(key) {
                for item in cached.values() {
                    initial_bucket.upsert(item.clone());
                }
            } else if key.scope_ns.is_some() {
                let cluster_key = StreamKey {
                    context: key.context.clone(),
                    spec_path: key.spec_path.clone(),
                    scope_ns: None,
                };
                if let Some(cached) = snaps.get(&cluster_key) {
                    let ns_filter = key.scope_ns.as_deref().unwrap_or("");
                    for item in cached.values() {
                        if item.namespace.as_deref() == Some(ns_filter) {
                            initial_bucket.upsert(item.clone());
                        }
                    }
                }
            }
        }

        let bucket = Arc::new(RwLock::new(initial_bucket));
        let (notify_tx, _) = watch::channel(0u64);
        let watch_abort = spawn_watcher_task(
            Arc::clone(self),
            pool.clone(),
            key.clone(),
            spec.clone(),
            Arc::clone(&bucket),
            notify_tx.clone(),
        );

        StreamEntry {
            bucket,
            notify_tx,
            subscribers: 1,
            watch_abort,
            grace_abort: None,
        }
    }

    fn release_subscriber(self: &Arc<Self>, key: &StreamKey) {
        let mut streams = self.streams.lock().unwrap();
        let Some(entry) = streams.get_mut(key) else {
            return;
        };
        entry.subscribers = entry.subscribers.saturating_sub(1);
        if entry.subscribers == 0 {
            if let Some(prev) = entry.grace_abort.take() {
                prev.abort();
            }
            let store = Arc::clone(self);
            let k = key.clone();
            let handle = runtime::spawn(async move {
                tokio::time::sleep(WATCH_GRACE_TTL).await;
                let mut streams = store.streams.lock().unwrap();
                if let Some(e) = streams.get(&k) {
                    if e.subscribers == 0 {
                        let removed = streams.remove(&k).unwrap();
                        removed.watch_abort.abort();
                        // Persist latest snapshot in idle cache for instant revisit
                        if let Ok(b) = removed.bucket.read() {
                            if !b.items_by_uid.is_empty() {
                                if let Ok(mut snaps) = store.snapshots.write() {
                                    snaps.insert(k, b.items_by_uid.clone());
                                }
                            }
                        }
                    }
                }
            });
            entry.grace_abort = Some(handle.abort_handle());
        }
    }

    fn items_for_key(
        &self,
        key: &StreamKey,
        namespaces: &[String],
        is_namespaced: bool,
    ) -> Vec<ResourceItem> {
        let bucket = {
            let streams = self.streams.lock().unwrap();
            streams.get(key).map(|e| Arc::clone(&e.bucket))
        };
        if let Some(b) = bucket {
            if let Ok(guard) = b.read() {
                return guard.filtered_items(namespaces, is_namespaced);
            }
        }
        Vec::new()
    }

    fn get_for_key(
        &self,
        key: &StreamKey,
        namespace: Option<&str>,
        name: &str,
    ) -> Option<ResourceItem> {
        let bucket = {
            let streams = self.streams.lock().unwrap();
            streams.get(key).map(|e| Arc::clone(&e.bucket))
        };
        if let Some(b) = bucket {
            if let Ok(guard) = b.read() {
                return guard.get_by_name(namespace, name);
            }
        }
        None
    }

    fn all_revisions_for_key(
        &self,
        key: &StreamKey,
        namespace: Option<&str>,
        name: &str,
    ) -> Vec<ResourceItem> {
        let bucket = {
            let streams = self.streams.lock().unwrap();
            streams.get(key).map(|e| Arc::clone(&e.bucket))
        };
        if let Some(b) = bucket {
            if let Ok(guard) = b.read() {
                return guard.all_revisions_for_name(namespace, name);
            }
        }
        Vec::new()
    }

    pub fn query_revisions(
        &self,
        context: &str,
        spec: &ResourceSpec,
        namespace: Option<&str>,
        name: &str,
    ) -> Vec<ResourceItem> {
        let cluster_key = StreamKey {
            context: context.to_string(),
            spec_path: spec.path.clone(),
            scope_ns: None,
        };
        let ns_key = namespace.filter(|_| spec.namespaced).map(|ns| StreamKey {
            context: context.to_string(),
            spec_path: spec.path.clone(),
            scope_ns: Some(ns.to_string()),
        });
        let active_bucket = {
            let streams = self.streams.lock().unwrap();
            streams
                .get(&cluster_key)
                .or_else(|| ns_key.as_ref().and_then(|k| streams.get(k)))
                .map(|e| Arc::clone(&e.bucket))
        };
        if let Some(b) = active_bucket {
            if let Ok(guard) = b.read() {
                return guard.all_revisions_for_name(namespace, name);
            }
        }
        Vec::new()
    }

    pub fn stream_status(&self, key: &StreamKey) -> StreamStatus {
        let bucket = {
            let streams = self.streams.lock().unwrap();
            streams.get(key).map(|e| Arc::clone(&e.bucket))
        };
        if let Some(b) = bucket {
            if let Ok(guard) = b.read() {
                return StreamStatus {
                    loading: guard.listing && guard.items_by_uid.is_empty() && !guard.connected,
                    error: guard.error.clone(),
                };
            }
        }
        StreamStatus {
            loading: false,
            error: None,
        }
    }

    /// Instant synchronous query from active streams or idle snapshots (0ms, no network).
    pub fn query(
        &self,
        context: &str,
        namespaces: &[String],
        spec: &ResourceSpec,
    ) -> Option<Vec<ResourceItem>> {
        let cluster_key = StreamKey {
            context: context.to_string(),
            spec_path: spec.path.clone(),
            scope_ns: None,
        };
        let ns_key = if spec.namespaced && namespaces.len() == 1 {
            Some(StreamKey {
                context: context.to_string(),
                spec_path: spec.path.clone(),
                scope_ns: Some(namespaces[0].clone()),
            })
        } else {
            None
        };

        // 1. Check active watch streams first
        let active_bucket = {
            let streams = self.streams.lock().unwrap();
            streams
                .get(&cluster_key)
                .or_else(|| ns_key.as_ref().and_then(|k| streams.get(k)))
                .map(|e| Arc::clone(&e.bucket))
        };
        if let Some(b) = active_bucket {
            if let Ok(guard) = b.read() {
                if guard.connected || !guard.items_by_uid.is_empty() {
                    return Some(guard.filtered_items(namespaces, spec.namespaced));
                }
            }
        }

        // 2. Fallback to idle snapshots
        if let Ok(snaps) = self.snapshots.read() {
            let map = snaps
                .get(&cluster_key)
                .or_else(|| ns_key.as_ref().and_then(|k| snaps.get(k)));
            if let Some(m) = map {
                if spec.is_helm_virtual {
                    let mut latest: HashMap<(Option<String>, String), ResourceItem> = HashMap::new();
                    for item in m.values().filter(|item| matches_ns(item, namespaces, spec.namespaced)) {
                        let k = (item.namespace.clone(), item.name.clone());
                        let rev = ResourceBucket::helm_revision(item);
                        let replace = latest
                            .get(&k)
                            .map(|ex| rev >= ResourceBucket::helm_revision(ex))
                            .unwrap_or(true);
                        if replace {
                            latest.insert(k, item.clone());
                        }
                    }
                    return Some(latest.into_values().collect());
                }
                let items: Vec<ResourceItem> = m
                    .values()
                    .filter(|item| matches_ns(item, namespaces, spec.namespaced))
                    .cloned()
                    .collect();
                return Some(items);
            }
        }
        None
    }

    /// Instant synchronous O(1) lookup for a single resource by `(context, spec, namespace, name)`.
    pub fn get(
        &self,
        context: &str,
        spec: &ResourceSpec,
        namespace: Option<&str>,
        name: &str,
    ) -> Option<ResourceItem> {
        let cluster_key = StreamKey {
            context: context.to_string(),
            spec_path: spec.path.clone(),
            scope_ns: None,
        };
        let ns_key = namespace.map(|ns| StreamKey {
            context: context.to_string(),
            spec_path: spec.path.clone(),
            scope_ns: Some(ns.to_string()),
        });

        let active_buckets: Vec<Arc<RwLock<ResourceBucket>>> = {
            let streams = self.streams.lock().unwrap();
            [Some(&cluster_key), ns_key.as_ref()]
                .into_iter()
                .flatten()
                .filter_map(|k| streams.get(k).map(|e| Arc::clone(&e.bucket)))
                .collect()
        };
        for b in active_buckets {
            if let Ok(guard) = b.read() {
                if let Some(item) = guard.get_by_name(namespace, name) {
                    return Some(item);
                }
            }
        }

        if let Ok(snaps) = self.snapshots.read() {
            for k in [Some(&cluster_key), ns_key.as_ref()].into_iter().flatten() {
                if let Some(m) = snaps.get(k) {
                    if let Some(item) = m.values().find(|i| {
                        i.name == name && i.namespace.as_deref() == namespace
                    }) {
                        return Some(item.clone());
                    }
                }
            }
        }
        None
    }

    /// Populate idle snapshot from an explicit fetch (e.g. Command Palette fallback).
    pub fn put_snapshot(
        &self,
        context: &str,
        namespaces: &[String],
        spec: &ResourceSpec,
        items: Vec<ResourceItem>,
    ) {
        let key = StreamKey {
            context: context.to_string(),
            spec_path: spec.path.clone(),
            scope_ns: if spec.namespaced && namespaces.len() == 1 {
                Some(namespaces[0].clone())
            } else {
                None
            },
        };
        let mut map = HashMap::with_capacity(items.len());
        for item in items {
            map.insert(item.uid.clone(), item);
        }
        if let Ok(mut snaps) = self.snapshots.write() {
            snaps.insert(key, map);
        }
    }

    /// Instant cached NodeMetrics lookup (0ms, no network).
    pub fn peek_node_metrics(&self, context: &str) -> Option<HashMap<String, NodeMetric>> {
        self.node_metrics
            .read()
            .ok()?
            .get(context)
            .map(|(_, m)| m.clone())
    }

    /// Instant cached PodMetrics lookup (0ms, no network).
    pub fn peek_pod_metrics(&self, context: &str) -> Option<HashMap<String, PodMetric>> {
        self.pod_metrics
            .read()
            .ok()?
            .get(context)
            .map(|(_, m)| m.clone())
    }

    /// Deduplicated TTL-cached NodeMetrics fetch with explicit Result for manual refresh toasts.
    pub async fn fetch_node_metrics_cached_result(
        &self,
        pool: &ClusterPool,
        context: &str,
        max_age: Duration,
    ) -> Result<HashMap<String, NodeMetric>, String> {
        if !max_age.is_zero() {
            if let Ok(guard) = self.node_metrics.read() {
                if let Some((ts, cached)) = guard.get(context) {
                    if ts.elapsed() < max_age {
                        return Ok(cached.clone());
                    }
                }
            }
        }
        let fresh = fetch_node_metrics_result(pool, context).await?;
        if let Ok(mut guard) = self.node_metrics.write() {
            guard.insert(context.to_string(), (Instant::now(), fresh.clone()));
        }
        Ok(fresh)
    }

    /// Deduplicated TTL-cached NodeMetrics fetch shared across all views.
    pub async fn fetch_node_metrics_cached(
        &self,
        pool: &ClusterPool,
        context: &str,
        max_age: Duration,
    ) -> HashMap<String, NodeMetric> {
        self.fetch_node_metrics_cached_result(pool, context, max_age)
            .await
            .unwrap_or_default()
    }

    /// Deduplicated TTL-cached PodMetrics fetch with explicit Result for manual refresh toasts.
    pub async fn fetch_pod_metrics_cached_result(
        &self,
        pool: &ClusterPool,
        context: &str,
        max_age: Duration,
    ) -> Result<HashMap<String, PodMetric>, String> {
        if !max_age.is_zero() {
            if let Ok(guard) = self.pod_metrics.read() {
                if let Some((ts, cached)) = guard.get(context) {
                    if ts.elapsed() < max_age {
                        return Ok(cached.clone());
                    }
                }
            }
        }
        let fresh = fetch_pod_metrics_result(pool, context, None).await?;
        if let Ok(mut guard) = self.pod_metrics.write() {
            guard.insert(context.to_string(), (Instant::now(), fresh.clone()));
        }
        Ok(fresh)
    }

    /// Deduplicated TTL-cached PodMetrics fetch shared across all views.
    pub async fn fetch_pod_metrics_cached(
        &self,
        pool: &ClusterPool,
        context: &str,
        max_age: Duration,
    ) -> HashMap<String, PodMetric> {
        self.fetch_pod_metrics_cached_result(pool, context, max_age)
            .await
            .unwrap_or_default()
    }
}

fn matches_ns(item: &ResourceItem, namespaces: &[String], is_namespaced: bool) -> bool {
    if !is_namespaced || namespaces.is_empty() {
        return true;
    }
    if let Some(ns) = &item.namespace {
        namespaces.iter().any(|n| n == ns)
    } else {
        true
    }
}

fn bump_generation(tx: &watch::Sender<u64>) {
    tx.send_modify(|v| *v = v.wrapping_add(1));
}

fn spawn_watcher_task(
    store: Arc<ResourceStore>,
    pool: ClusterPool,
    key: StreamKey,
    spec: ResourceSpec,
    bucket: Arc<RwLock<ResourceBucket>>,
    notify_tx: watch::Sender<u64>,
) -> AbortHandle {
    let handle = runtime::spawn(async move {
        let client = match pool.client_for(&key.context).await {
            Ok(c) => c,
            Err(e) => {
                if let Ok(mut b) = bucket.write() {
                    b.listing = false;
                    b.connected = false;
                    b.error = Some(e.to_string());
                }
                bump_generation(&notify_tx);
                return;
            }
        };

        let ar = spec.api_resource();
        let mut wc = WatcherConfig::default();
        if spec.is_helm_virtual {
            wc = wc.labels("owner=helm");
        }

        let api: Api<DynamicObject> = match key.scope_ns.as_deref() {
            Some(ns) if spec.namespaced => Api::namespaced_with(client, ns, &ar),
            _ => Api::all_with(client, &ar),
        };

        let mut stream = Box::pin(watcher(api, wc));
        let mut init_buf: Vec<ResourceItem> = Vec::new();
        let mut in_init = false;
        let mut dirty = false;
        let mut flush_timer = Box::pin(tokio::time::sleep(Duration::from_secs(3600)));

        loop {
            tokio::select! {
                _ = &mut flush_timer, if dirty => {
                    dirty = false;
                    bump_generation(&notify_tx);
                }
                maybe_ev = stream.next() => {
                    let Some(ev) = maybe_ev else {
                        break;
                    };
                    match ev {
                        Ok(WatchEvent::Init) => {
                            in_init = true;
                            init_buf.clear();
                            if let Ok(mut b) = bucket.write() {
                                b.listing = true;
                            }
                        }
                        Ok(WatchEvent::InitApply(obj)) => {
                            if let Ok(val) = serde_json::to_value(&obj) {
                                let item = ResourceItem::from_json(&key.context, &spec, val);
                                if in_init {
                                    init_buf.push(item);
                                } else {
                                    if let Ok(mut b) = bucket.write() {
                                        b.upsert(item);
                                        b.connected = true;
                                        b.error = None;
                                    }
                                    if !dirty {
                                        dirty = true;
                                        flush_timer.as_mut().reset(tokio::time::Instant::now() + EVENT_COALESCE_WINDOW);
                                    }
                                }
                            }
                        }
                        Ok(WatchEvent::InitDone) => {
                            in_init = false;
                            dirty = false;
                            let items = std::mem::take(&mut init_buf);
                            let snap_copy = {
                                let mut b = bucket.write().unwrap();
                                b.replace_snapshot(items);
                                b.listing = false;
                                b.connected = true;
                                b.error = None;
                                b.items_by_uid.clone()
                            };
                            if let Ok(mut snaps) = store.snapshots.write() {
                                snaps.insert(key.clone(), snap_copy);
                            }
                            bump_generation(&notify_tx);
                        }
                        Ok(WatchEvent::Apply(obj)) => {
                            if let Ok(val) = serde_json::to_value(&obj) {
                                let item = ResourceItem::from_json(&key.context, &spec, val);
                                if let Ok(mut b) = bucket.write() {
                                    b.upsert(item);
                                    b.connected = true;
                                    b.listing = false;
                                    b.error = None;
                                }
                                if !dirty {
                                    dirty = true;
                                    flush_timer.as_mut().reset(tokio::time::Instant::now() + EVENT_COALESCE_WINDOW);
                                }
                            }
                        }
                        Ok(WatchEvent::Delete(obj)) => {
                            let uid = obj.metadata.uid.unwrap_or_default();
                            if !uid.is_empty() {
                                if let Ok(mut b) = bucket.write() {
                                    b.delete_uid(&uid);
                                    b.connected = true;
                                    b.error = None;
                                }
                                if !dirty {
                                    dirty = true;
                                    flush_timer.as_mut().reset(tokio::time::Instant::now() + EVENT_COALESCE_WINDOW);
                                }
                            }
                        }
                        Err(e) => {
                            if let Ok(mut b) = bucket.write() {
                                b.listing = false;
                                b.connected = false;
                                b.error = Some(e.to_string());
                            }
                            dirty = false;
                            bump_generation(&notify_tx);
                            tokio::time::sleep(Duration::from_secs(3)).await;
                        }
                    }
                }
            }
        }
    });
    handle.abort_handle()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::k8s::resources::find_spec_by_path;
    use serde_json::json;

    #[test]
    fn test_bucket_preserves_metrics_and_guards_stale_delete() {
        let pod_spec = find_spec_by_path("v1/Pod", &[]).unwrap();
        let mut bucket = ResourceBucket::default();

        let mut p1 = ResourceItem::from_json(
            "ctx1",
            &pod_spec,
            json!({
                "metadata": { "name": "api-0", "namespace": "default", "uid": "uid-1", "creationTimestamp": "2026-01-01T00:00:00Z" },
                "spec": { "containers": [{ "name": "app" }] },
                "status": { "phase": "Running" }
            }),
        );
        p1.apply_metrics(Some(120.0), Some(256 * 1024 * 1024));
        bucket.upsert(p1);

        // Same UID update from Watch preserves cached live metrics
        let p1_updated = ResourceItem::from_json(
            "ctx1",
            &pod_spec,
            json!({
                "metadata": { "name": "api-0", "namespace": "default", "uid": "uid-1", "creationTimestamp": "2026-01-01T00:00:00Z" },
                "spec": { "containers": [{ "name": "app" }] },
                "status": { "phase": "Running" }
            }),
        );
        bucket.upsert(p1_updated);
        let cur = bucket.get_by_name(Some("default"), "api-0").unwrap();
        assert_eq!(cur.cpu_usage_m, Some(120.0));
        assert_eq!(cur.mem_usage_bytes, Some(256 * 1024 * 1024));

        // Recreated pod with newer timestamp & new UID replaces old UID
        let p2 = ResourceItem::from_json(
            "ctx1",
            &pod_spec,
            json!({
                "metadata": { "name": "api-0", "namespace": "default", "uid": "uid-2", "creationTimestamp": "2026-01-02T00:00:00Z" },
                "spec": { "containers": [{ "name": "app" }] },
                "status": { "phase": "Running" }
            }),
        );
        bucket.upsert(p2);
        assert_eq!(bucket.get_by_name(Some("default"), "api-0").unwrap().uid, "uid-2");

        // Stale terminating event from old UID must NOT overwrite newer pod
        let p1_stale_term = ResourceItem::from_json(
            "ctx1",
            &pod_spec,
            json!({
                "metadata": { "name": "api-0", "namespace": "default", "uid": "uid-1", "creationTimestamp": "2026-01-01T00:00:00Z", "deletionTimestamp": "2026-01-02T00:00:01Z" },
                "spec": { "containers": [{ "name": "app" }] },
                "status": { "phase": "Running" }
            }),
        );
        bucket.upsert(p1_stale_term);
        assert_eq!(bucket.get_by_name(Some("default"), "api-0").unwrap().uid, "uid-2");

        // Delete with old UID must NOT delete the new pod
        bucket.delete_uid("uid-1");
        assert!(bucket.get_by_name(Some("default"), "api-0").is_some());

        // Delete with matching UID removes it
        bucket.delete_uid("uid-2");
        assert!(bucket.get_by_name(Some("default"), "api-0").is_none());
    }
}
