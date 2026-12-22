use crate::k8s::contexts::ClusterPool;
use crate::k8s::runtime;
use anyhow::{Result, anyhow};
use k8s_openapi::api::core::v1::Pod;
use kube::api::{Api, DynamicObject, ListParams};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio::task::AbortHandle;

#[derive(Debug, Clone)]
pub struct PortForwardEntry {
    pub id: String,
    pub context: String,
    pub namespace: String,
    pub kind: String,
    pub name: String,
    pub pod_name: String,
    pub local_port: u16,
    pub target_port: u16,
    pub status: String,
    pub error: Option<String>,
}

#[derive(Clone, Default)]
pub struct PortForwardManager {
    inner: Arc<Mutex<HashMap<String, (PortForwardEntry, AbortHandle)>>>,
}

impl PortForwardManager {
    pub fn list(&self) -> Vec<PortForwardEntry> {
        let guard = self.inner.lock().unwrap();
        let mut entries: Vec<_> = guard.values().map(|(e, _)| e.clone()).collect();
        entries.sort_by(|a, b| a.local_port.cmp(&b.local_port));
        entries
    }

    pub fn active_count(&self) -> usize {
        self.inner.lock().unwrap().len()
    }

    pub fn stop(&self, id: &str) {
        if let Some((_, handle)) = self.inner.lock().unwrap().remove(id) {
            handle.abort();
        }
    }

    pub async fn start(
        &self,
        pool: &ClusterPool,
        context: String,
        namespace: String,
        kind: String,
        name: String,
        local_port: u16,
        target_port: u16,
    ) -> Result<PortForwardEntry> {
        let client = pool.client_for(&context).await?;
        let pod_name = if kind == "Service" {
            let gvk = kube::core::GroupVersionKind::gvk("", "v1", "Service");
            let mut ar = kube::api::ApiResource::from_gvk(&gvk);
            ar.plural = "services".to_string();
            let svc_api: Api<DynamicObject> = Api::namespaced_with(client.clone(), &namespace, &ar);
            let svc = serde_json::to_value(svc_api.get(&name).await?)?;
            let selector = svc
                .pointer("/spec/selector")
                .and_then(|v| v.as_object())
                .map(|m| {
                    m.iter()
                        .filter_map(|(k, v)| Some(format!("{k}={}", v.as_str()?)))
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("Service '{name}' has no pod selector"))?;
            let pods_api: Api<Pod> = Api::namespaced(client.clone(), &namespace);
            let list = pods_api.list(&ListParams::default().labels(&selector)).await?;
            list.items
                .into_iter()
                .find(|p| p.status.as_ref().and_then(|s| s.phase.as_deref()) == Some("Running"))
                .and_then(|p| p.metadata.name)
                .ok_or_else(|| anyhow!("No running pods found for Service '{name}'"))?
        } else {
            name.clone()
        };

        let listener = TcpListener::bind(("127.0.0.1", local_port)).await?;
        let actual_local = listener.local_addr()?.port();
        let id = uuid::Uuid::new_v4().to_string();
        let entry = PortForwardEntry {
            id: id.clone(),
            context: context.clone(),
            namespace: namespace.clone(),
            kind: kind.clone(),
            name: name.clone(),
            pod_name: pod_name.clone(),
            local_port: actual_local,
            target_port,
            status: "Active".to_string(),
            error: None,
        };

        let pods_api: Api<Pod> = Api::namespaced(client, &namespace);
        let handle = runtime::spawn(async move {
            loop {
                let Ok((mut tcp, _)) = listener.accept().await else {
                    break;
                };
                let pods = pods_api.clone();
                let pn = pod_name.clone();
                tokio::spawn(async move {
                    if let Ok(mut pf) = pods.portforward(&pn, &[target_port]).await {
                        if let Some(mut upstream) = pf.take_stream(target_port) {
                            let _ = tokio::io::copy_bidirectional(&mut tcp, &mut upstream).await;
                        }
                        let _ = pf.join().await;
                    }
                });
            }
        });

        self.inner
            .lock()
            .unwrap()
            .insert(id, (entry.clone(), handle.abort_handle()));
        Ok(entry)
    }
}
