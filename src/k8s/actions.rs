use crate::k8s::contexts::ClusterPool;
use crate::k8s::resources::{ResourceSpec, find_spec_by_kind};
use crate::k8s::runtime;
use anyhow::{Context, Result, anyhow};
use async_channel::Sender;
use chrono::Utc;
use futures::{AsyncBufReadExt, StreamExt};
use k8s_openapi::api::core::v1::Pod;
use kube::api::{Api, DeleteParams, DynamicObject, LogParams, Patch, PatchParams, PostParams};
use serde_json::{Value, json};
use tokio::task::AbortHandle;

#[derive(Debug, Clone)]
pub enum LogEvent {
    Line {
        pod: String,
        container: String,
        line: String,
    },
    Error {
        pod: String,
        container: String,
        message: String,
    },
    Ended,
}

#[derive(Debug, Clone)]
pub struct PodFileEntry {
    pub name: String,
    pub is_dir: bool,
    pub perms: String,
    pub size: String,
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

pub async fn trigger_reconcile(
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
    let now = Utc::now().to_rfc3339();
    let ts = Utc::now().timestamp().to_string();
    let patch = match (spec.group.as_str(), spec.kind.as_str()) {
        ("argoproj.io", "Application") => json!({
            "metadata": { "annotations": { "argocd.argoproj.io/refresh": "normal" } }
        }),
        ("external-secrets.io", "ExternalSecret") => json!({
            "metadata": { "annotations": { "force-sync": ts } }
        }),
        _ => json!({
            "metadata": { "annotations": { "reconcile.fluxcd.io/requestedAt": now } }
        }),
    };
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

pub async fn set_cronjob_suspend(
    pool: &ClusterPool,
    context: &str,
    namespace: &str,
    name: &str,
    suspend: bool,
) -> Result<()> {
    let client = pool.client_for(context).await?;
    let cj_gvk = kube::core::GroupVersionKind::gvk("batch", "v1", "CronJob");
    let mut cj_ar = kube::api::ApiResource::from_gvk(&cj_gvk);
    cj_ar.plural = "cronjobs".to_string();
    let api: Api<DynamicObject> = Api::namespaced_with(client, namespace, &cj_ar);
    let patch = json!({ "spec": { "suspend": suspend } });
    api.patch(name, &PatchParams::default(), &Patch::Merge(&patch))
        .await?;
    Ok(())
}

/// Cordons a Node and evicts/deletes non-DaemonSet, non-mirror pods scheduled on it (matching Aptakube's Drain).
pub async fn drain_node(pool: &ClusterPool, context: &str, node_name: &str) -> Result<usize> {
    set_node_unschedulable(pool, context, node_name, true).await?;
    let client = pool.client_for(context).await?;
    let pods_all: Api<Pod> = Api::all(client.clone());
    let lp = kube::api::ListParams::default()
        .fields(&format!("spec.nodeName={node_name}"));
    let list = pods_all.list(&lp).await?;
    let mut evicted = 0usize;
    for p in list.items {
        let Some(name) = p.metadata.name.as_deref() else {
            continue;
        };
        let ns = p.metadata.namespace.as_deref().unwrap_or("default");
        // Skip mirror pods
        if p.metadata
            .annotations
            .as_ref()
            .is_some_and(|a| a.contains_key("kubernetes.io/config.mirror"))
        {
            continue;
        }
        // Skip DaemonSet-owned pods
        let is_ds = p
            .metadata
            .owner_references
            .as_ref()
            .is_some_and(|owners| owners.iter().any(|o| o.kind == "DaemonSet"));
        if is_ds {
            continue;
        }
        // Skip already completed pods
        let phase = p
            .status
            .as_ref()
            .and_then(|s| s.phase.as_deref())
            .unwrap_or("");
        if matches!(phase, "Succeeded" | "Failed") {
            continue;
        }
        let ns_pods: Api<Pod> = Api::namespaced(client.clone(), ns);
        if ns_pods.delete(name, &DeleteParams::default()).await.is_ok() {
            evicted += 1;
        }
    }
    Ok(evicted)
}

pub async fn helm_rollback(
    context: &str,
    namespace: &str,
    release_name: &str,
    revision: Option<u64>,
) -> Result<String> {
    let mut cmd = tokio::process::Command::new("helm");
    cmd.arg("rollback").arg(release_name);
    if let Some(rev) = revision {
        cmd.arg(rev.to_string());
    }
    cmd.args(["-n", namespace, "--kube-context", context]);
    let output = cmd
        .output()
        .await
        .context("Failed to execute helm CLI (ensure `helm` is installed on PATH)")?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("helm rollback failed: {}", err.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub async fn helm_uninstall(
    context: &str,
    namespace: &str,
    release_name: &str,
) -> Result<String> {
    let mut cmd = tokio::process::Command::new("helm");
    cmd.args([
        "uninstall",
        release_name,
        "-n",
        namespace,
        "--kube-context",
        context,
    ]);
    let output = cmd
        .output()
        .await
        .context("Failed to execute helm CLI (ensure `helm` is installed on PATH)")?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("helm uninstall failed: {}", err.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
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

#[allow(clippy::too_many_arguments)]
pub fn stream_pod_logs(
    pool: ClusterPool,
    context: String,
    namespace: String,
    pod_name: String,
    container: Option<String>,
    tail_lines: Option<i64>,
    since_seconds: Option<i64>,
    previous: bool,
    follow: bool,
    tx: Sender<LogEvent>,
) -> AbortHandle {
    runtime::spawn(async move {
        let ctr_label = container.clone().unwrap_or_default();
        let client = match pool.client_for(&context).await {
            Ok(c) => c,
            Err(e) => {
                let _ = tx
                    .send(LogEvent::Error {
                        pod: pod_name,
                        container: ctr_label,
                        message: e.to_string(),
                    })
                    .await;
                return;
            }
        };
        let pods: Api<Pod> = Api::namespaced(client, &namespace);
        let lp = LogParams {
            container,
            follow: follow && !previous,
            previous,
            tail_lines,
            since_seconds,
            timestamps: true,
            ..Default::default()
        };
        let stream = match pods.log_stream(&pod_name, &lp).await {
            Ok(s) => s,
            Err(e) => {
                let _ = tx
                    .send(LogEvent::Error {
                        pod: pod_name,
                        container: ctr_label,
                        message: e.to_string(),
                    })
                    .await;
                return;
            }
        };
        let mut lines = stream.lines();
        while let Some(res) = lines.next().await {
            match res {
                Ok(line) => {
                    if tx
                        .send(LogEvent::Line {
                            pod: pod_name.clone(),
                            container: ctr_label.clone(),
                            line,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx
                        .send(LogEvent::Error {
                            pod: pod_name.clone(),
                            container: ctr_label.clone(),
                            message: e.to_string(),
                        })
                        .await;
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
            perms,
            name,
            size,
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
    // Detect binary payload (NUL byte in first 8KB) matching Aptakube's non-text check
    let check_len = output.stdout.len().min(8192);
    if output.stdout[..check_len].contains(&0) {
        return Err(anyhow!("__BINARY_FILE__"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

pub async fn download_pod_file(
    context: &str,
    namespace: &str,
    pod_name: &str,
    container: Option<&str>,
    remote_path: &str,
) -> Result<std::path::PathBuf> {
    let file_name = std::path::Path::new(remote_path)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("download.bin");
    let downloads_dir = dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
        .unwrap_or_else(std::env::temp_dir);
    let dest = downloads_dir.join(file_name);

    let mut cmd = tokio::process::Command::new("kubectl");
    cmd.args(["--context", context, "-n", namespace, "exec", pod_name]);
    if let Some(c) = container {
        cmd.args(["-c", c]);
    }
    cmd.args(["--", "cat", remote_path]);
    let output = cmd.output().await.context("Failed to execute kubectl exec")?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("Download failed: {}", err.trim()));
    }
    tokio::fs::write(&dest, &output.stdout)
        .await
        .with_context(|| format!("Failed to write {}", dest.display()))?;
    Ok(dest)
}

pub fn stream_pod_file_tail(
    context: String,
    namespace: String,
    pod_name: String,
    container: Option<String>,
    remote_path: String,
    tx: Sender<Result<String, String>>,
) -> AbortHandle {
    runtime::spawn(async move {
        use tokio::io::AsyncBufReadExt as _;
        let mut cmd = tokio::process::Command::new("kubectl");
        cmd.args(["--context", &context, "-n", &namespace, "exec", &pod_name]);
        if let Some(ref c) = container {
            cmd.args(["-c", c]);
        }
        cmd.args(["--", "tail", "-n", "200", "-f", &remote_path]);
        cmd.stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(Err(format!("Failed to start tail: {e}"))).await;
                return;
            }
        };
        let Some(stdout) = child.stdout.take() else {
            return;
        };
        let mut lines = tokio::io::BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if tx.send(Ok(line)).await.is_err() {
                break;
            }
        }
        let _ = child.kill().await;
    })
    .abort_handle()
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
