use crate::k8s::contexts::ClusterPool;
use crate::k8s::resources::{CrdSpec, ResourceItem, ResourceSpec, parse_cpu_millicores, parse_memory_bytes};
use kube::api::{Api, DynamicObject, ListParams};
use kube::core::GroupVersionKind;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct NodeMetric {
    pub cpu_m: f64,
    pub mem_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct PodMetric {
    pub cpu_m: f64,
    pub mem_bytes: u64,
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

pub async fn fetch_node_metrics_result(
    pool: &ClusterPool,
    context: &str,
) -> Result<HashMap<String, NodeMetric>, String> {
    let client = pool.client_for(context).await.map_err(|e| e.to_string())?;
    let gvk = GroupVersionKind::gvk("metrics.k8s.io", "v1beta1", "NodeMetrics");
    let mut ar = kube::api::ApiResource::from_gvk(&gvk);
    ar.plural = "nodes".to_string();
    let api: Api<DynamicObject> = Api::all_with(client, &ar);
    let list = api.list(&ListParams::default()).await.map_err(|e| e.to_string())?;
    let mut map = HashMap::new();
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
                    cpu_m,
                    mem_bytes,
                },
            );
        }
    }
    Ok(map)
}

pub async fn fetch_pod_metrics_result(
    pool: &ClusterPool,
    context: &str,
    namespace: Option<&str>,
) -> Result<HashMap<String, PodMetric>, String> {
    let client = pool.client_for(context).await.map_err(|e| e.to_string())?;
    let gvk = GroupVersionKind::gvk("metrics.k8s.io", "v1beta1", "PodMetrics");
    let mut ar = kube::api::ApiResource::from_gvk(&gvk);
    ar.plural = "pods".to_string();
    let api: Api<DynamicObject> = match namespace {
        Some(ns) if !ns.is_empty() => Api::namespaced_with(client, ns, &ar),
        _ => Api::all_with(client, &ar),
    };
    let list = api.list(&ListParams::default()).await.map_err(|e| e.to_string())?;
    let mut map = HashMap::new();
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
                    cpu_m,
                    mem_bytes,
                },
            );
        }
    }
    Ok(map)
}

/// Fetch live per-container CPU (millicores) & Memory (bytes) metrics for a single Pod.
pub async fn fetch_pod_container_metrics_result(
    pool: &ClusterPool,
    context: &str,
    namespace: &str,
    pod_name: &str,
) -> Result<HashMap<String, (f64, u64)>, String> {
    let client = pool.client_for(context).await.map_err(|e| e.to_string())?;
    let gvk = GroupVersionKind::gvk("metrics.k8s.io", "v1beta1", "PodMetrics");
    let mut ar = kube::api::ApiResource::from_gvk(&gvk);
    ar.plural = "pods".to_string();
    let api: Api<DynamicObject> = Api::namespaced_with(client, namespace, &ar);
    let obj = api.get(pod_name).await.map_err(|e| e.to_string())?;
    let mut map = HashMap::new();
    if let Ok(val) = serde_json::to_value(&obj) {
        if let Some(cs) = val.get("containers").and_then(|v| v.as_array()) {
            for c in cs {
                let Some(cname) = c.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                let cpu_m = c
                    .pointer("/usage/cpu")
                    .and_then(|v| v.as_str())
                    .and_then(parse_cpu_millicores)
                    .unwrap_or(0.0);
                let mem_b = c
                    .pointer("/usage/memory")
                    .and_then(|v| v.as_str())
                    .and_then(parse_memory_bytes)
                    .unwrap_or(0);
                map.insert(cname.to_string(), (cpu_m, mem_b));
            }
        }
    }
    Ok(map)
}

pub async fn fetch_pod_container_metrics(
    pool: &ClusterPool,
    context: &str,
    namespace: &str,
    pod_name: &str,
) -> HashMap<String, (f64, u64)> {
    fetch_pod_container_metrics_result(pool, context, namespace, pod_name)
        .await
        .unwrap_or_default()
}
