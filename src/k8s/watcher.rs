use crate::k8s::contexts::ClusterPool;
use crate::k8s::resources::{CrdSpec, ResourceItem, ResourceSpec, parse_cpu_millicores, parse_memory_bytes};
use crate::k8s::runtime;
use async_channel::Sender;
use futures::StreamExt;
use kube::api::{Api, DynamicObject, ListParams};
use kube::core::GroupVersionKind;
use kube::runtime::watcher::{Config as WatcherConfig, Event as WatchEvent, watcher};
use serde_json::Value;
use std::collections::HashMap;
use tokio::task::AbortHandle;

#[derive(Debug, Clone)]
pub struct NodeMetric {
    pub name: String,
    pub cpu_m: f64,
    pub mem_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct PodMetric {
    pub namespace: String,
    pub name: String,
    pub cpu_m: f64,
    pub mem_bytes: u64,
}

#[derive(Debug, Clone)]
pub enum WatchUpdate {
    Loading {
        context: String,
    },
    Snapshot {
        context: String,
        items: Vec<ResourceItem>,
    },
    Upsert {
        context: String,
        item: ResourceItem,
    },
    Delete {
        context: String,
        uid: String,
    },
    Error {
        context: String,
        message: String,
    },
}

pub fn start_resource_watch(
    pool: ClusterPool,
    contexts: Vec<String>,
    namespaces: Vec<String>,
    spec: ResourceSpec,
    tx: Sender<WatchUpdate>,
) -> Vec<AbortHandle> {
    let mut handles = Vec::new();
    for ctx in contexts {
        let pool = pool.clone();
        let namespaces = namespaces.clone();
        let spec = spec.clone();
        let tx = tx.clone();
        let handle = runtime::spawn(async move {
            let _ = tx.send(WatchUpdate::Loading { context: ctx.clone() }).await;
            let client = match pool.client_for(&ctx).await {
                Ok(c) => c,
                Err(e) => {
                    let _ = tx
                        .send(WatchUpdate::Error {
                            context: ctx,
                            message: e.to_string(),
                        })
                        .await;
                    return;
                }
            };

            let ar = spec.api_resource();
            let mut wc = WatcherConfig::default();
            if spec.is_helm_virtual {
                wc = wc.labels("owner=helm");
            }

            // If specific single namespace selected and resource is namespaced, scope watch directly.
            // Otherwise watch cluster-wide and filter client-side when multiple namespaces are selected.
            let api: Api<DynamicObject> = if spec.namespaced && namespaces.len() == 1 {
                Api::namespaced_with(client, &namespaces[0], &ar)
            } else {
                Api::all_with(client, &ar)
            };

            let mut stream = Box::pin(watcher(api, wc));
            let mut init_buf: Vec<ResourceItem> = Vec::new();
            let mut in_init = false;
            while let Some(ev) = stream.next().await {
                match ev {
                    Ok(WatchEvent::Init) => {
                        in_init = true;
                        init_buf.clear();
                    }
                    Ok(WatchEvent::InitApply(obj)) => {
                        if let Ok(val) = serde_json::to_value(&obj) {
                            let item = ResourceItem::from_json(&ctx, &spec, val);
                            if matches_ns(&item, &namespaces, spec.namespaced) {
                                if in_init {
                                    init_buf.push(item);
                                } else {
                                    let _ = tx.send(WatchUpdate::Upsert { context: ctx.clone(), item }).await;
                                }
                            }
                        }
                    }
                    Ok(WatchEvent::InitDone) => {
                        in_init = false;
                        let items = std::mem::take(&mut init_buf);
                        let _ = tx
                            .send(WatchUpdate::Snapshot {
                                context: ctx.clone(),
                                items,
                            })
                            .await;
                    }
                    Ok(WatchEvent::Apply(obj)) => {
                        if let Ok(val) = serde_json::to_value(&obj) {
                            let item = ResourceItem::from_json(&ctx, &spec, val);
                            if matches_ns(&item, &namespaces, spec.namespaced) {
                                let _ = tx.send(WatchUpdate::Upsert { context: ctx.clone(), item }).await;
                            }
                        }
                    }
                    Ok(WatchEvent::Delete(obj)) => {
                        let uid = obj.metadata.uid.unwrap_or_default();
                        if !uid.is_empty() {
                            let _ = tx.send(WatchUpdate::Delete { context: ctx.clone(), uid }).await;
                        }
                    }
                    Err(e) => {
                        let _ = tx
                            .send(WatchUpdate::Error {
                                context: ctx.clone(),
                                message: e.to_string(),
                            })
                            .await;
                        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    }
                }
            }
        });
        handles.push(handle.abort_handle());
    }
    handles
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

pub async fn fetch_resource_list(
    pool: &ClusterPool,
    context: &str,
    namespaces: &[String],
    spec: &ResourceSpec,
) -> anyhow::Result<Vec<ResourceItem>> {
    let client = pool.client_for(context).await?;
    let ar = spec.api_resource();
    let mut lp = ListParams::default();
    if spec.is_helm_virtual {
        lp = lp.labels("owner=helm");
    }
    let api: Api<DynamicObject> = if spec.namespaced && namespaces.len() == 1 {
        Api::namespaced_with(client, &namespaces[0], &ar)
    } else {
        Api::all_with(client, &ar)
    };
    let list = api.list(&lp).await?;
    let mut items = Vec::with_capacity(list.items.len());
    for obj in list.items {
        if let Ok(val) = serde_json::to_value(&obj) {
            let item = ResourceItem::from_json(context, spec, val);
            if matches_ns(&item, namespaces, spec.namespaced) {
                items.push(item);
            }
        }
    }
    Ok(items)
}

pub async fn fetch_namespaces(pool: &ClusterPool, contexts: &[String]) -> Vec<String> {
    let mut set = std::collections::BTreeSet::new();
    let gvk = GroupVersionKind::gvk("", "v1", "Namespace");
    let mut ar = kube::api::ApiResource::from_gvk(&gvk);
    ar.plural = "namespaces".to_string();
    for ctx in contexts {
        if let Ok(client) = pool.client_for(ctx).await {
            let api: Api<DynamicObject> = Api::all_with(client, &ar);
            if let Ok(list) = api.list(&ListParams::default()).await {
                for obj in list.items {
                    if let Some(name) = obj.metadata.name {
                        set.insert(name);
                    }
                }
            }
        }
    }
    set.into_iter().collect()
}

pub async fn fetch_crds(pool: &ClusterPool, contexts: &[String]) -> Vec<CrdSpec> {
    let mut by_path: HashMap<String, CrdSpec> = HashMap::new();
    let gvk = GroupVersionKind::gvk("apiextensions.k8s.io", "v1", "CustomResourceDefinition");
    let mut ar = kube::api::ApiResource::from_gvk(&gvk);
    ar.plural = "customresourcedefinitions".to_string();
    for ctx in contexts {
        if let Ok(client) = pool.client_for(ctx).await {
            let api: Api<DynamicObject> = Api::all_with(client, &ar);
            if let Ok(list) = api.list(&ListParams::default()).await {
                for obj in list.items {
                    if let Ok(val) = serde_json::to_value(&obj) {
                        if let Some(crd) = parse_crd(&val) {
                            by_path.entry(crd.path()).or_insert(crd);
                        }
                    }
                }
            }
        }
    }
    let mut res: Vec<CrdSpec> = by_path.into_values().collect();
    res.sort_by(|a, b| a.group.cmp(&b.group).then(a.kind.cmp(&b.kind)));
    res
}

fn parse_crd(val: &Value) -> Option<CrdSpec> {
    let group = val.pointer("/spec/group")?.as_str()?.to_string();
    let kind = val.pointer("/spec/names/kind")?.as_str()?.to_string();
    let plural = val.pointer("/spec/names/plural")?.as_str()?.to_string();
    let namespaced = val.pointer("/spec/scope").and_then(|v| v.as_str()) == Some("Namespaced");
    let version = val
        .pointer("/spec/versions")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|ver| ver.get("storage").and_then(|b| b.as_bool()) == Some(true))
                .or_else(|| arr.iter().find(|ver| ver.get("served").and_then(|b| b.as_bool()) == Some(true)))
                .or_else(|| arr.first())
        })
        .and_then(|v| v.get("name"))
        .and_then(|v| v.as_str())?
        .to_string();
    Some(CrdSpec {
        group,
        version,
        kind,
        plural,
        namespaced,
    })
}

pub async fn fetch_node_metrics(pool: &ClusterPool, context: &str) -> HashMap<String, NodeMetric> {
    let mut map = HashMap::new();
    let Ok(client) = pool.client_for(context).await else {
        return map;
    };
    let gvk = GroupVersionKind::gvk("metrics.k8s.io", "v1beta1", "NodeMetrics");
    let mut ar = kube::api::ApiResource::from_gvk(&gvk);
    ar.plural = "nodes".to_string();
    let api: Api<DynamicObject> = Api::all_with(client, &ar);
    if let Ok(list) = api.list(&ListParams::default()).await {
        for obj in list.items {
            if let Ok(val) = serde_json::to_value(&obj) {
                let Some(name) = val.pointer("/metadata/name").and_then(|v| v.as_str()) else {
                    continue;
                };
                let cpu_m = val
                    .pointer("/usage/cpu")
                    .and_then(|v| v.as_str())
                    .and_then(parse_cpu_millicores)
                    .unwrap_or(0.0);
                let mem_bytes = val
                    .pointer("/usage/memory")
                    .and_then(|v| v.as_str())
                    .and_then(parse_memory_bytes)
                    .unwrap_or(0);
                map.insert(
                    name.to_string(),
                    NodeMetric {
                        name: name.to_string(),
                        cpu_m,
                        mem_bytes,
                    },
                );
            }
        }
    }
    map
}

pub async fn fetch_pod_metrics(
    pool: &ClusterPool,
    context: &str,
    namespace: Option<&str>,
) -> HashMap<String, PodMetric> {
    let mut map = HashMap::new();
    let Ok(client) = pool.client_for(context).await else {
        return map;
    };
    let gvk = GroupVersionKind::gvk("metrics.k8s.io", "v1beta1", "PodMetrics");
    let mut ar = kube::api::ApiResource::from_gvk(&gvk);
    ar.plural = "pods".to_string();
    let api: Api<DynamicObject> = match namespace {
        Some(ns) if !ns.is_empty() => Api::namespaced_with(client, ns, &ar),
        _ => Api::all_with(client, &ar),
    };
    if let Ok(list) = api.list(&ListParams::default()).await {
        for obj in list.items {
            if let Ok(val) = serde_json::to_value(&obj) {
                let Some(name) = val.pointer("/metadata/name").and_then(|v| v.as_str()) else {
                    continue;
                };
                let ns = val
                    .pointer("/metadata/namespace")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let mut cpu_m = 0.0;
                let mut mem_bytes = 0u64;
                if let Some(cs) = val.get("containers").and_then(|v| v.as_array()) {
                    for c in cs {
                        cpu_m += c
                            .pointer("/usage/cpu")
                            .and_then(|v| v.as_str())
                            .and_then(parse_cpu_millicores)
                            .unwrap_or(0.0);
                        mem_bytes += c
                            .pointer("/usage/memory")
                            .and_then(|v| v.as_str())
                            .and_then(parse_memory_bytes)
                            .unwrap_or(0);
                    }
                }
                let key = format!("{ns}/{name}");
                map.insert(
                    key,
                    PodMetric {
                        namespace: ns,
                        name: name.to_string(),
                        cpu_m,
                        mem_bytes,
                    },
                );
            }
        }
    }
    map
}
