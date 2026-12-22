use crate::k8s::contexts::ClusterPool;
use crate::k8s::resources::{ResourceItem, ResourceSpec, find_spec_by_kind};
use crate::k8s::runtime;
use anyhow::{Context, Result, anyhow};
use async_channel::Sender;
use chrono::Utc;
use futures::{AsyncBufReadExt, StreamExt};
use k8s_openapi::api::core::v1::Pod;
use kube::api::{Api, DeleteParams, DynamicObject, ListParams, LogParams, Patch, PatchParams, PostParams};
use serde_json::{Value, json};
use tokio::task::AbortHandle;

#[derive(Debug, Clone)]
pub enum LogEvent {
    Line(String),
    Error(String),
    Ended,
}

#[derive(Debug, Clone)]
pub struct PodFileEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: String,
    pub perms: String,
    pub modified: String,
}

pub fn to_clean_yaml(raw: &Value, show_managed_fields: bool) -> Result<String> {
    let mut cloned = raw.clone();
    if !show_managed_fields {
        if let Some(meta) = cloned.get_mut("metadata").and_then(|v| v.as_object_mut()) {
            meta.remove("managedFields");
        }
    }
    serde_yaml::to_string(&cloned).context("Failed to serialize YAML")
}

pub async fn fetch_single_resource(
    pool: &ClusterPool,
    context: &str,
    spec: &ResourceSpec,
    namespace: Option<&str>,
    name: &str,
) -> Result<Value> {
    let client = pool.client_for(context).await?;
    let ar = spec.api_resource();
    let api: Api<DynamicObject> = if spec.namespaced {
        Api::namespaced_with(client, namespace.unwrap_or("default"), &ar)
    } else {
        Api::all_with(client, &ar)
    };
    let obj = api.get(name).await?;
    Ok(serde_json::to_value(&obj)?)
}

pub async fn delete_resource(
    pool: &ClusterPool,
    context: &str,
    spec: &ResourceSpec,
    namespace: Option<&str>,
    name: &str,
) -> Result<()> {
    let client = pool.client_for(context).await?;
    let ar = spec.api_resource();
    let api: Api<DynamicObject> = if spec.namespaced {
        Api::namespaced_with(client, namespace.unwrap_or("default"), &ar)
    } else {
        Api::all_with(client, &ar)
    };
    api.delete(name, &DeleteParams::default()).await?;
    Ok(())
}

pub async fn scale_resource(
    pool: &ClusterPool,
    context: &str,
    spec: &ResourceSpec,
    namespace: &str,
    name: &str,
    replicas: i32,
) -> Result<()> {
    let client = pool.client_for(context).await?;
    let ar = spec.api_resource();
    let api: Api<DynamicObject> = Api::namespaced_with(client, namespace, &ar);
    let patch = json!({ "spec": { "replicas": replicas } });
    api.patch(name, &PatchParams::default(), &Patch::Merge(&patch))
        .await?;
    Ok(())
}

pub async fn restart_rollout(
    pool: &ClusterPool,
    context: &str,
    spec: &ResourceSpec,
    namespace: &str,
    name: &str,
) -> Result<()> {
    let client = pool.client_for(context).await?;
    let ar = spec.api_resource();
    let api: Api<DynamicObject> = Api::namespaced_with(client, namespace, &ar);
    let now = Utc::now().to_rfc3339();
    let patch = json!({
        "spec": {
            "template": {
                "metadata": {
                    "annotations": {
                        "kubectl.kubernetes.io/restartedAt": now
                    }
                }
            }
        }
    });
    api.patch(name, &PatchParams::default(), &Patch::Merge(&patch))
        .await?;
    Ok(())
}

pub async fn set_node_unschedulable(
    pool: &ClusterPool,
    context: &str,
    name: &str,
    unschedulable: bool,
) -> Result<()> {
    let client = pool.client_for(context).await?;
    let gvk = kube::core::GroupVersionKind::gvk("", "v1", "Node");
    let mut ar = kube::api::ApiResource::from_gvk(&gvk);
    ar.plural = "nodes".to_string();
    let api: Api<DynamicObject> = Api::all_with(client, &ar);
    let patch = json!({ "spec": { "unschedulable": unschedulable } });
    api.patch(name, &PatchParams::default(), &Patch::Merge(&patch))
        .await?;
    Ok(())
}

pub async fn trigger_cronjob(
    pool: &ClusterPool,
    context: &str,
    namespace: &str,
    name: &str,
) -> Result<String> {
    let client = pool.client_for(context).await?;
    let cj_gvk = kube::core::GroupVersionKind::gvk("batch", "v1", "CronJob");
    let mut cj_ar = kube::api::ApiResource::from_gvk(&cj_gvk);
    cj_ar.plural = "cronjobs".to_string();
    let cj_api: Api<DynamicObject> = Api::namespaced_with(client.clone(), namespace, &cj_ar);
    let cj = serde_json::to_value(cj_api.get(name).await?)?;
    let job_spec = cj
        .pointer("/spec/jobTemplate/spec")
        .cloned()
        .ok_or_else(|| anyhow!("CronJob has no spec.jobTemplate.spec"))?;

    let job_name = format!("{name}-manual-{}", Utc::now().timestamp() % 100000);
    let job_json = json!({
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {
            "name": job_name,
            "namespace": namespace,
        },
        "spec": job_spec
    });
    let job_obj: DynamicObject = serde_json::from_value(job_json)?;
    let job_gvk = kube::core::GroupVersionKind::gvk("batch", "v1", "Job");
    let mut job_ar = kube::api::ApiResource::from_gvk(&job_gvk);
    job_ar.plural = "jobs".to_string();
    let job_api: Api<DynamicObject> = Api::namespaced_with(client, namespace, &job_ar);
    job_api.create(&PostParams::default(), &job_obj).await?;
    Ok(job_name)
}

pub async fn apply_yaml(pool: &ClusterPool, context: &str, yaml_text: &str) -> Result<Vec<String>> {
    let client = pool.client_for(context).await?;
    let mut applied = Vec::new();

    let mut docs = Vec::new();
    for doc in serde_yaml::Deserializer::from_str(yaml_text) {
        let val: Value = serde::Deserialize::deserialize(doc)
            .context("Invalid YAML syntax")?;
        if !val.is_null() {
            docs.push(val);
        }
    }

    for val in docs {
        let api_version = val
            .get("apiVersion")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("Missing apiVersion in YAML document"))?;
        let kind = val
            .get("kind")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("Missing kind in YAML document"))?;
        let name = val
            .pointer("/metadata/name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("Missing metadata.name in YAML document"))?;
        let namespace = val
            .pointer("/metadata/namespace")
            .and_then(|v| v.as_str());

        let spec = find_spec_by_kind(api_version, kind, &[]).unwrap_or_else(|| {
            let (group, version) = match api_version.split_once('/') {
                Some((g, v)) => (g.to_string(), v.to_string()),
                None => (String::new(), api_version.to_string()),
            };
            let plural = format!("{}s", kind.to_lowercase());
            ResourceSpec {
                path: format!("{api_version}/{kind}"),
                group,
                version,
                kind: kind.to_string(),
                plural,
                title: kind.to_string(),
                namespaced: namespace.is_some(),
                is_helm_virtual: false,
                shortcut: None,
            }
        });

        let ar = spec.api_resource();
        let api: Api<DynamicObject> = if spec.namespaced {
            Api::namespaced_with(client.clone(), namespace.unwrap_or("default"), &ar)
        } else {
            Api::all_with(client.clone(), &ar)
        };

        let mut clean = val.clone();
        if let Some(meta) = clean.get_mut("metadata").and_then(|v| v.as_object_mut()) {
            meta.remove("managedFields");
            meta.remove("resourceVersion");
        }

        let pp = PatchParams::apply("skiff").force();
        api.patch(name, &pp, &Patch::Apply(&clean)).await?;
        applied.push(format!("{kind}/{name}"));
    }

    Ok(applied)
}

pub async fn fetch_events_for_object(
    pool: &ClusterPool,
    context: &str,
    namespace: Option<&str>,
    name: &str,
) -> Result<Vec<ResourceItem>> {
    let client = pool.client_for(context).await?;
    let gvk = kube::core::GroupVersionKind::gvk("events.k8s.io", "v1", "Event");
    let mut ar = kube::api::ApiResource::from_gvk(&gvk);
    ar.plural = "events".to_string();
    let api: Api<DynamicObject> = match namespace {
        Some(ns) if !ns.is_empty() => Api::namespaced_with(client, ns, &ar),
        _ => Api::all_with(client, &ar),
    };
    let lp = ListParams::default().fields(&format!("regarding.name={name}"));
    let ev_spec = ResourceSpec {
        path: "events.k8s.io/v1/Event".to_string(),
        group: "events.k8s.io".to_string(),
        version: "v1".to_string(),
        kind: "Event".to_string(),
        plural: "events".to_string(),
        title: "Events".to_string(),
        namespaced: true,
        is_helm_virtual: false,
        shortcut: None,
    };
    let list = api.list(&lp).await?;
    let mut items = Vec::new();
    for obj in list.items {
        if let Ok(val) = serde_json::to_value(&obj) {
            items.push(ResourceItem::from_json(context, &ev_spec, val));
        }
    }
    items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(items)
}

pub async fn fetch_pods_matching_selector(
    pool: &ClusterPool,
    context: &str,
    namespace: &str,
    selector: &str,
) -> Result<Vec<ResourceItem>> {
    let client = pool.client_for(context).await?;
    let pod_spec = ResourceSpec {
        path: "v1/Pod".to_string(),
        group: String::new(),
        version: "v1".to_string(),
        kind: "Pod".to_string(),
        plural: "pods".to_string(),
        title: "Pods".to_string(),
        namespaced: true,
        is_helm_virtual: false,
        shortcut: None,
    };
    let ar = pod_spec.api_resource();
    let api: Api<DynamicObject> = Api::namespaced_with(client, namespace, &ar);
    let lp = ListParams::default().labels(selector);
    let list = api.list(&lp).await?;
    let mut items = Vec::new();
    for obj in list.items {
        if let Ok(val) = serde_json::to_value(&obj) {
            items.push(ResourceItem::from_json(context, &pod_spec, val));
        }
    }
    Ok(items)
}

pub fn stream_pod_logs(
    pool: ClusterPool,
    context: String,
    namespace: String,
    pod_name: String,
    container: Option<String>,
    tail_lines: i64,
    timestamps: bool,
    follow: bool,
    tx: Sender<LogEvent>,
) -> AbortHandle {
    runtime::spawn(async move {
        let client = match pool.client_for(&context).await {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(LogEvent::Error(e.to_string())).await;
                return;
            }
        };
        let pods: Api<Pod> = Api::namespaced(client, &namespace);
        let lp = LogParams {
            container,
            follow,
            tail_lines: Some(tail_lines),
            timestamps,
            ..Default::default()
        };
        let stream = match pods.log_stream(&pod_name, &lp).await {
            Ok(s) => s,
            Err(e) => {
                let _ = tx.send(LogEvent::Error(e.to_string())).await;
                return;
            }
        };
        let mut lines = stream.lines();
        while let Some(res) = lines.next().await {
            match res {
                Ok(line) => {
                    if tx.send(LogEvent::Line(line)).await.is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(LogEvent::Error(e.to_string())).await;
                    break;
                }
            }
        }
        let _ = tx.send(LogEvent::Ended).await;
    })
    .abort_handle()
}

pub async fn list_pod_files(
    context: &str,
    namespace: &str,
    pod_name: &str,
    container: Option<&str>,
    path: &str,
) -> Result<Vec<PodFileEntry>> {
    let mut cmd = tokio::process::Command::new("kubectl");
    cmd.args(["--context", context, "-n", namespace, "exec", pod_name]);
    if let Some(c) = container {
        cmd.args(["-c", c]);
    }
    cmd.args(["--", "ls", "-la", path]);
    let output = cmd.output().await.context("Failed to execute kubectl exec")?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("ls failed: {err}"));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut entries = Vec::new();
    for line in stdout.lines().skip(1) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 9 {
            continue;
        }
        let perms = parts[0].to_string();
        let size = parts[4].to_string();
        let modified = format!("{} {} {}", parts[5], parts[6], parts[7]);
        let name = parts[8..].join(" ");
        if name == "." {
            continue;
        }
        entries.push(PodFileEntry {
            is_dir: perms.starts_with('d'),
            name,
            size,
            perms,
            modified,
        });
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
    Ok(entries)
}

pub async fn read_pod_file(
    context: &str,
    namespace: &str,
    pod_name: &str,
    container: Option<&str>,
    path: &str,
) -> Result<String> {
    let mut cmd = tokio::process::Command::new("kubectl");
    cmd.args(["--context", context, "-n", namespace, "exec", pod_name]);
    if let Some(c) = container {
        cmd.args(["-c", c]);
    }
    cmd.args(["--", "head", "-c", "131072", path]);
    let output = cmd.output().await.context("Failed to execute kubectl exec")?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("Failed to read file: {err}"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_strip_managed_fields() {
        let val = json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": {
                "name": "test",
                "managedFields": [{ "manager": "kubectl" }]
            },
            "data": { "k": "v" }
        });
        let clean = to_clean_yaml(&val, false).unwrap();
        assert!(!clean.contains("managedFields"));
        let full = to_clean_yaml(&val, true).unwrap();
        assert!(full.contains("managedFields"));
    }
}
