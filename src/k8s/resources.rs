use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Utc};
use flate2::read::GzDecoder;
use kube::api::ApiResource;
use kube::core::GroupVersionKind;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Read;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StatusSeverity {
    Error,
    Warning,
    Progressing,
    Healthy,
    Neutral,
}

#[derive(Debug, Clone)]
pub struct ContainerDot {
    pub name: String,
    pub ready: bool,
    pub state: StatusSeverity,
    pub restarts: i64,
    pub reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct OwnerRefInfo {
    pub api_version: String,
    pub kind: String,
    pub name: String,
    pub uid: String,
}

#[derive(Debug, Clone)]
pub struct ColumnDef {
    pub title: &'static str,
    pub width: f32,
    pub right_align: bool,
    pub mono: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ResourceSpec {
    pub path: String,
    pub group: String,
    pub version: String,
    pub kind: String,
    pub plural: String,
    pub title: String,
    pub namespaced: bool,
    pub is_helm_virtual: bool,
    pub shortcut: Option<&'static str>,
}

impl ResourceSpec {
    pub fn api_version(&self) -> String {
        if self.group.is_empty() {
            self.version.clone()
        } else {
            format!("{}/{}", self.group, self.version)
        }
    }

    pub fn api_resource(&self) -> ApiResource {
        if self.is_helm_virtual {
            let gvk = GroupVersionKind::gvk("", "v1", "Secret");
            let mut ar = ApiResource::from_gvk(&gvk);
            ar.plural = "secrets".to_string();
            return ar;
        }
        let gvk = GroupVersionKind::gvk(&self.group, &self.version, &self.kind);
        let mut ar = ApiResource::from_gvk(&gvk);
        ar.plural = self.plural.clone();
        ar
    }

    pub fn supports_logs(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "Pod" | "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet" | "Job" | "Service"
        )
    }

    pub fn supports_scale(&self) -> bool {
        matches!(self.kind.as_str(), "Deployment" | "StatefulSet" | "ReplicaSet")
    }

    pub fn supports_restart(&self) -> bool {
        matches!(self.kind.as_str(), "Deployment" | "StatefulSet" | "DaemonSet")
    }

    pub fn columns(&self) -> Vec<ColumnDef> {
        match self.kind.as_str() {
            "Pod" => vec![
                ColumnDef { title: "Name", width: 280.0, right_align: false, mono: false },
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Containers", width: 110.0, right_align: false, mono: false },
                ColumnDef { title: "Restarts", width: 70.0, right_align: true, mono: true },
                ColumnDef { title: "Status", width: 135.0, right_align: false, mono: false },
                ColumnDef { title: "CPU", width: 85.0, right_align: true, mono: true },
                ColumnDef { title: "Memory", width: 90.0, right_align: true, mono: true },
                ColumnDef { title: "Node", width: 150.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 65.0, right_align: true, mono: true },
            ],
            "Deployment" | "StatefulSet" | "ReplicaSet" => vec![
                ColumnDef { title: "Name", width: 280.0, right_align: false, mono: false },
                ColumnDef { title: "Namespace", width: 140.0, right_align: false, mono: false },
                ColumnDef { title: "Ready", width: 80.0, right_align: true, mono: true },
                ColumnDef { title: "Up-to-date", width: 90.0, right_align: true, mono: true },
                ColumnDef { title: "Available", width: 85.0, right_align: true, mono: true },
                ColumnDef { title: "Images", width: 240.0, right_align: false, mono: true },
                ColumnDef { title: "Age", width: 70.0, right_align: true, mono: true },
            ],
            "DaemonSet" => vec![
                ColumnDef { title: "Name", width: 260.0, right_align: false, mono: false },
                ColumnDef { title: "Namespace", width: 140.0, right_align: false, mono: false },
                ColumnDef { title: "Desired", width: 75.0, right_align: true, mono: true },
                ColumnDef { title: "Current", width: 75.0, right_align: true, mono: true },
                ColumnDef { title: "Ready", width: 75.0, right_align: true, mono: true },
                ColumnDef { title: "Images", width: 230.0, right_align: false, mono: true },
                ColumnDef { title: "Age", width: 70.0, right_align: true, mono: true },
            ],
            "Job" => vec![
                ColumnDef { title: "Name", width: 280.0, right_align: false, mono: false },
                ColumnDef { title: "Namespace", width: 140.0, right_align: false, mono: false },
                ColumnDef { title: "Completions", width: 100.0, right_align: true, mono: true },
                ColumnDef { title: "Status", width: 120.0, right_align: false, mono: false },
                ColumnDef { title: "Duration", width: 90.0, right_align: true, mono: true },
                ColumnDef { title: "Age", width: 70.0, right_align: true, mono: true },
            ],
            "CronJob" => vec![
                ColumnDef { title: "Name", width: 260.0, right_align: false, mono: false },
                ColumnDef { title: "Namespace", width: 140.0, right_align: false, mono: false },
                ColumnDef { title: "Schedule", width: 140.0, right_align: false, mono: true },
                ColumnDef { title: "Suspend", width: 85.0, right_align: false, mono: false },
                ColumnDef { title: "Active", width: 70.0, right_align: true, mono: true },
                ColumnDef { title: "Last Schedule", width: 120.0, right_align: true, mono: true },
                ColumnDef { title: "Age", width: 70.0, right_align: true, mono: true },
            ],
            "Service" => vec![
                ColumnDef { title: "Name", width: 240.0, right_align: false, mono: false },
                ColumnDef { title: "Namespace", width: 140.0, right_align: false, mono: false },
                ColumnDef { title: "Type", width: 115.0, right_align: false, mono: false },
                ColumnDef { title: "Cluster IP", width: 130.0, right_align: false, mono: true },
                ColumnDef { title: "Ports", width: 200.0, right_align: false, mono: true },
                ColumnDef { title: "External IP", width: 140.0, right_align: false, mono: true },
                ColumnDef { title: "Age", width: 70.0, right_align: true, mono: true },
            ],
            "Ingress" => vec![
                ColumnDef { title: "Name", width: 240.0, right_align: false, mono: false },
                ColumnDef { title: "Namespace", width: 140.0, right_align: false, mono: false },
                ColumnDef { title: "Class", width: 120.0, right_align: false, mono: false },
                ColumnDef { title: "Hosts", width: 280.0, right_align: false, mono: true },
                ColumnDef { title: "Address", width: 140.0, right_align: false, mono: true },
                ColumnDef { title: "Age", width: 70.0, right_align: true, mono: true },
            ],
            "ConfigMap" => vec![
                ColumnDef { title: "Name", width: 320.0, right_align: false, mono: false },
                ColumnDef { title: "Namespace", width: 160.0, right_align: false, mono: false },
                ColumnDef { title: "Keys", width: 90.0, right_align: true, mono: true },
                ColumnDef { title: "Age", width: 80.0, right_align: true, mono: true },
            ],
            "Secret" => vec![
                ColumnDef { title: "Name", width: 300.0, right_align: false, mono: false },
                ColumnDef { title: "Namespace", width: 150.0, right_align: false, mono: false },
                ColumnDef { title: "Type", width: 230.0, right_align: false, mono: true },
                ColumnDef { title: "Keys", width: 70.0, right_align: true, mono: true },
                ColumnDef { title: "Age", width: 70.0, right_align: true, mono: true },
            ],
            "Node" => vec![
                ColumnDef { title: "Name", width: 240.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 100.0, right_align: false, mono: false },
                ColumnDef { title: "Pods", width: 80.0, right_align: false, mono: false },
                ColumnDef { title: "CPU Usage", width: 155.0, right_align: false, mono: false },
                ColumnDef { title: "CPU Allocation", width: 155.0, right_align: false, mono: false },
                ColumnDef { title: "Memory Usage", width: 165.0, right_align: false, mono: false },
                ColumnDef { title: "Memory Allocation", width: 165.0, right_align: false, mono: false },
                ColumnDef { title: "Roles", width: 120.0, right_align: false, mono: false },
                ColumnDef { title: "kubelet", width: 125.0, right_align: false, mono: false },
                ColumnDef { title: "Internal IP", width: 130.0, right_align: false, mono: true },
                ColumnDef { title: "Age", width: 70.0, right_align: true, mono: true },
            ],
            "Namespace" => vec![
                ColumnDef { title: "Name", width: 300.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 120.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: true, mono: true },
            ],
            "Event" => vec![
                ColumnDef { title: "Type", width: 80.0, right_align: false, mono: false },
                ColumnDef { title: "Reason", width: 140.0, right_align: false, mono: false },
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Object", width: 220.0, right_align: false, mono: true },
                ColumnDef { title: "Message", width: 340.0, right_align: false, mono: false },
                ColumnDef { title: "Count", width: 65.0, right_align: true, mono: true },
                ColumnDef { title: "Age", width: 70.0, right_align: true, mono: true },
            ],
            "Release" if self.is_helm_virtual => vec![
                ColumnDef { title: "Name", width: 240.0, right_align: false, mono: false },
                ColumnDef { title: "Namespace", width: 140.0, right_align: false, mono: false },
                ColumnDef { title: "Chart", width: 220.0, right_align: false, mono: true },
                ColumnDef { title: "App Version", width: 110.0, right_align: false, mono: true },
                ColumnDef { title: "Rev", width: 55.0, right_align: true, mono: true },
                ColumnDef { title: "Status", width: 120.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 70.0, right_align: true, mono: true },
            ],
            "PersistentVolumeClaim" => vec![
                ColumnDef { title: "Name", width: 240.0, right_align: false, mono: false },
                ColumnDef { title: "Namespace", width: 140.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 100.0, right_align: false, mono: false },
                ColumnDef { title: "Capacity", width: 90.0, right_align: true, mono: true },
                ColumnDef { title: "StorageClass", width: 150.0, right_align: false, mono: false },
                ColumnDef { title: "Volume", width: 200.0, right_align: false, mono: true },
                ColumnDef { title: "Age", width: 70.0, right_align: true, mono: true },
            ],
            "PersistentVolume" => vec![
                ColumnDef { title: "Name", width: 260.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 100.0, right_align: false, mono: false },
                ColumnDef { title: "Capacity", width: 90.0, right_align: true, mono: true },
                ColumnDef { title: "StorageClass", width: 150.0, right_align: false, mono: false },
                ColumnDef { title: "Claim", width: 220.0, right_align: false, mono: true },
                ColumnDef { title: "Age", width: 70.0, right_align: true, mono: true },
            ],
            "HorizontalPodAutoscaler" => vec![
                ColumnDef { title: "Name", width: 240.0, right_align: false, mono: false },
                ColumnDef { title: "Namespace", width: 140.0, right_align: false, mono: false },
                ColumnDef { title: "Reference", width: 220.0, right_align: false, mono: true },
                ColumnDef { title: "Min/Max", width: 90.0, right_align: true, mono: true },
                ColumnDef { title: "Replicas", width: 80.0, right_align: true, mono: true },
                ColumnDef { title: "Age", width: 70.0, right_align: true, mono: true },
            ],
            "CustomResourceDefinition" => vec![
                ColumnDef { title: "Name", width: 320.0, right_align: false, mono: true },
                ColumnDef { title: "Group", width: 220.0, right_align: false, mono: false },
                ColumnDef { title: "Kind", width: 180.0, right_align: false, mono: false },
                ColumnDef { title: "Scope", width: 100.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 70.0, right_align: true, mono: true },
            ],
            _ => {
                if self.namespaced {
                    vec![
                        ColumnDef { title: "Name", width: 320.0, right_align: false, mono: false },
                        ColumnDef { title: "Namespace", width: 160.0, right_align: false, mono: false },
                        ColumnDef { title: "Status", width: 140.0, right_align: false, mono: false },
                        ColumnDef { title: "Age", width: 80.0, right_align: true, mono: true },
                    ]
                } else {
                    vec![
                        ColumnDef { title: "Name", width: 420.0, right_align: false, mono: false },
                        ColumnDef { title: "Status", width: 140.0, right_align: false, mono: false },
                        ColumnDef { title: "Age", width: 80.0, right_align: true, mono: true },
                    ]
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct NavGroup {
    pub label: &'static str,
    pub icon: &'static str,
    pub default_open: bool,
    pub items: Vec<ResourceSpec>,
}

fn spec(
    path: &str,
    group: &str,
    version: &str,
    kind: &str,
    plural: &str,
    title: &str,
    namespaced: bool,
    shortcut: Option<&'static str>,
) -> ResourceSpec {
    ResourceSpec {
        path: path.to_string(),
        group: group.to_string(),
        version: version.to_string(),
        kind: kind.to_string(),
        plural: plural.to_string(),
        title: title.to_string(),
        namespaced,
        is_helm_virtual: false,
        shortcut,
    }
}

pub fn helm_release_spec() -> ResourceSpec {
    ResourceSpec {
        path: "helm/v1/Release".to_string(),
        group: "helm".to_string(),
        version: "v1".to_string(),
        kind: "Release".to_string(),
        plural: "releases".to_string(),
        title: "Releases".to_string(),
        namespaced: true,
        is_helm_virtual: true,
        shortcut: Some("G H"),
    }
}

pub fn builtin_nav_groups() -> Vec<NavGroup> {
    vec![
        NavGroup {
            label: "Cluster",
            icon: "icons/kubernetes.svg",
            default_open: true,
            items: vec![
                spec("v1/Node", "", "v1", "Node", "nodes", "Nodes", false, Some("G N")),
                spec("v1/Namespace", "", "v1", "Namespace", "namespaces", "Namespaces", false, None),
                spec("events.k8s.io/v1/Event", "events.k8s.io", "v1", "Event", "events", "Events", true, None),
                spec("coordination.k8s.io/v1/Lease", "coordination.k8s.io", "v1", "Lease", "leases", "Lease", true, None),
            ],
        },
        NavGroup {
            label: "Workloads",
            icon: "icons/layers.svg",
            default_open: true,
            items: vec![
                spec("apps/v1/Deployment", "apps", "v1", "Deployment", "deployments", "Deployments", true, Some("G D")),
                spec("v1/Pod", "", "v1", "Pod", "pods", "Pods", true, Some("G P")),
                spec("apps/v1/ReplicaSet", "apps", "v1", "ReplicaSet", "replicasets", "ReplicaSets", true, None),
                spec("apps/v1/DaemonSet", "apps", "v1", "DaemonSet", "daemonsets", "DaemonSets", true, None),
                spec("apps/v1/StatefulSet", "apps", "v1", "StatefulSet", "statefulsets", "StatefulSets", true, None),
                spec("batch/v1/Job", "batch", "v1", "Job", "jobs", "Jobs", true, None),
                spec("batch/v1/CronJob", "batch", "v1", "CronJob", "cronjobs", "CronJobs", true, None),
            ],
        },
        NavGroup {
            label: "Helm",
            icon: "icons/helm.svg",
            default_open: false,
            items: vec![helm_release_spec()],
        },
        NavGroup {
            label: "Networking",
            icon: "icons/network.svg",
            default_open: false,
            items: vec![
                spec("v1/Service", "", "v1", "Service", "services", "Services", true, Some("G S")),
                spec("networking.k8s.io/v1/Ingress", "networking.k8s.io", "v1", "Ingress", "ingresses", "Ingresses", true, None),
                spec("networking.k8s.io/v1/NetworkPolicy", "networking.k8s.io", "v1", "NetworkPolicy", "networkpolicies", "Network Policies", true, None),
                spec("discovery.k8s.io/v1/EndpointSlice", "discovery.k8s.io", "v1", "EndpointSlice", "endpointslices", "Endpoint Slices", true, None),
                spec("networking.k8s.io/v1/IngressClass", "networking.k8s.io", "v1", "IngressClass", "ingressclasses", "Ingress Classes", false, None),
            ],
        },
        NavGroup {
            label: "Configuration",
            icon: "icons/sliders.svg",
            default_open: false,
            items: vec![
                spec("v1/Secret", "", "v1", "Secret", "secrets", "Secrets", true, Some("G T")),
                spec("v1/ConfigMap", "", "v1", "ConfigMap", "configmaps", "ConfigMaps", true, Some("G C")),
                spec("autoscaling/v2/HorizontalPodAutoscaler", "autoscaling", "v2", "HorizontalPodAutoscaler", "horizontalpodautoscalers", "HPA", true, None),
                spec("v1/PodTemplate", "", "v1", "PodTemplate", "podtemplates", "Pod Templates", true, None),
                spec("v1/LimitRange", "", "v1", "LimitRange", "limitranges", "Limit Ranges", true, None),
                spec("v1/ResourceQuota", "", "v1", "ResourceQuota", "resourcequotas", "Resource Quotas", true, None),
                spec("policy/v1/PodDisruptionBudget", "policy", "v1", "PodDisruptionBudget", "poddisruptionbudgets", "Pod Disruption Budgets", true, None),
            ],
        },
        NavGroup {
            label: "Storage",
            icon: "icons/hard-drive.svg",
            default_open: false,
            items: vec![
                spec("v1/PersistentVolume", "", "v1", "PersistentVolume", "persistentvolumes", "Persistent Volumes", false, None),
                spec("v1/PersistentVolumeClaim", "", "v1", "PersistentVolumeClaim", "persistentvolumeclaims", "PV Claims", true, Some("G V")),
                spec("storage.k8s.io/v1/VolumeAttachment", "storage.k8s.io", "v1", "VolumeAttachment", "volumeattachments", "Volume Attachments", false, None),
                spec("storage.k8s.io/v1/CSINode", "storage.k8s.io", "v1", "CSINode", "csinodes", "CSI Nodes", false, None),
                spec("storage.k8s.io/v1/CSIDriver", "storage.k8s.io", "v1", "CSIDriver", "csidrivers", "CSI Drivers", false, None),
                spec("storage.k8s.io/v1/StorageClass", "storage.k8s.io", "v1", "StorageClass", "storageclasses", "Storage Classes", false, None),
            ],
        },
        NavGroup {
            label: "Access Control",
            icon: "icons/shield.svg",
            default_open: false,
            items: vec![
                spec("v1/ServiceAccount", "", "v1", "ServiceAccount", "serviceaccounts", "Service Accounts", true, None),
                spec("rbac.authorization.k8s.io/v1/Role", "rbac.authorization.k8s.io", "v1", "Role", "roles", "Roles", true, None),
                spec("rbac.authorization.k8s.io/v1/RoleBinding", "rbac.authorization.k8s.io", "v1", "RoleBinding", "rolebindings", "Role Bindings", true, None),
                spec("rbac.authorization.k8s.io/v1/ClusterRole", "rbac.authorization.k8s.io", "v1", "ClusterRole", "clusterroles", "Cluster Roles", false, None),
                spec("rbac.authorization.k8s.io/v1/ClusterRoleBinding", "rbac.authorization.k8s.io", "v1", "ClusterRoleBinding", "clusterrolebindings", "Cluster Role Bindings", false, None),
                spec("certificates.k8s.io/v1/CertificateSigningRequest", "certificates.k8s.io", "v1", "CertificateSigningRequest", "certificatesigningrequests", "CSRs", false, None),
            ],
        },
        NavGroup {
            label: "Administration",
            icon: "icons/wrench.svg",
            default_open: false,
            items: vec![
                spec("apiextensions.k8s.io/v1/CustomResourceDefinition", "apiextensions.k8s.io", "v1", "CustomResourceDefinition", "customresourcedefinitions", "CRDs", false, None),
                spec("scheduling.k8s.io/v1/PriorityClass", "scheduling.k8s.io", "v1", "PriorityClass", "priorityclasses", "Priority Classes", false, None),
                spec("node.k8s.io/v1/RuntimeClass", "node.k8s.io", "v1", "RuntimeClass", "runtimeclasses", "Runtime Classes", false, None),
                spec("admissionregistration.k8s.io/v1/MutatingWebhookConfiguration", "admissionregistration.k8s.io", "v1", "MutatingWebhookConfiguration", "mutatingwebhookconfigurations", "Mutating Webhooks", false, None),
                spec("admissionregistration.k8s.io/v1/ValidatingWebhookConfiguration", "admissionregistration.k8s.io", "v1", "ValidatingWebhookConfiguration", "validatingwebhookconfigurations", "Validating Webhooks", false, None),
            ],
        },
    ]
}

pub fn find_spec_by_path(path: &str, crds: &[CrdSpec]) -> Option<ResourceSpec> {
    let clean = path.trim_start_matches('/');
    for g in builtin_nav_groups() {
        for item in g.items {
            if item.path == clean {
                return Some(item);
            }
        }
    }
    for crd in crds {
        let p = format!("{}/{}/{}", crd.group, crd.version, crd.kind);
        if p == clean {
            return Some(crd.to_resource_spec());
        }
    }
    None
}

pub fn find_spec_by_kind(api_version: &str, kind: &str, crds: &[CrdSpec]) -> Option<ResourceSpec> {
    for g in builtin_nav_groups() {
        for item in g.items {
            if item.kind == kind && (api_version.is_empty() || item.api_version() == api_version) {
                return Some(item);
            }
        }
    }
    for crd in crds {
        if crd.kind == kind && (api_version.is_empty() || format!("{}/{}", crd.group, crd.version) == api_version) {
            return Some(crd.to_resource_spec());
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrdSpec {
    pub group: String,
    pub version: String,
    pub kind: String,
    pub plural: String,
    pub namespaced: bool,
}

impl CrdSpec {
    pub fn path(&self) -> String {
        format!("{}/{}/{}", self.group, self.version, self.kind)
    }

    pub fn to_resource_spec(&self) -> ResourceSpec {
        ResourceSpec {
            path: self.path(),
            group: self.group.clone(),
            version: self.version.clone(),
            kind: self.kind.clone(),
            plural: self.plural.clone(),
            title: self.kind.clone(),
            namespaced: self.namespaced,
            is_helm_virtual: false,
            shortcut: None,
        }
    }

    pub fn is_gitops(&self) -> bool {
        matches!(
            self.group.as_str(),
            "argoproj.io"
                | "kustomize.toolkit.fluxcd.io"
                | "helm.toolkit.fluxcd.io"
                | "source.toolkit.fluxcd.io"
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelmReleaseInfo {
    pub name: String,
    pub namespace: String,
    pub version: i64,
    pub status: String,
    pub chart_name: String,
    pub chart_version: String,
    pub app_version: String,
    pub notes: String,
    pub manifest: String,
    pub values: Value,
}

pub fn decode_helm_release_secret(raw: &Value) -> Option<HelmReleaseInfo> {
    let labels = raw.pointer("/metadata/labels")?;
    if labels.get("owner").and_then(|v| v.as_str()) != Some("helm") {
        return None;
    }
    let b64_outer = raw.pointer("/data/release")?.as_str()?;
    let decoded_outer = BASE64.decode(b64_outer.trim()).ok()?;
    // Helm v3 double-base64 encodes gzipped JSON
    let decoded_inner = if decoded_outer.starts_with(&[0x1f, 0x8b]) {
        decoded_outer
    } else {
        let inner_str = std::str::from_utf8(&decoded_outer).ok()?;
        BASE64.decode(inner_str.trim()).ok()?
    };
    let mut decoder = GzDecoder::new(&decoded_inner[..]);
    let mut json_str = String::new();
    decoder.read_to_string(&mut json_str).ok()?;
    let release: Value = serde_json::from_str(&json_str).ok()?;

    let name = release.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let namespace = release.get("namespace").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let version = release.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
    let status = release
        .pointer("/info/status")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();
    let notes = release
        .pointer("/info/notes")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let chart_name = release
        .pointer("/chart/metadata/name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let chart_version = release
        .pointer("/chart/metadata/version")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let app_version = release
        .pointer("/chart/metadata/appVersion")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let manifest = release
        .get("manifest")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let values = release
        .get("config")
        .cloned()
        .unwrap_or(Value::Object(Default::default()));

    Some(HelmReleaseInfo {
        name,
        namespace,
        version,
        status,
        chart_name,
        chart_version,
        app_version,
        notes,
        manifest,
        values,
    })
}

#[derive(Debug, Clone)]
pub struct ResourceItem {
    pub uid: String,
    pub context: String,
    pub namespace: Option<String>,
    pub name: String,
    pub api_version: String,
    pub kind: String,
    pub status_text: String,
    pub severity: StatusSeverity,
    pub created_at: Option<DateTime<Utc>>,
    pub labels: BTreeMap<String, String>,
    pub annotations: BTreeMap<String, String>,
    pub owner_refs: Vec<OwnerRefInfo>,
    pub columns: Vec<String>,
    pub containers: Vec<ContainerDot>,
    pub restarts: i64,
    pub cpu_usage_m: Option<f64>,
    pub mem_usage_bytes: Option<u64>,
    pub cpu_req_m: Option<f64>,
    pub cpu_lim_m: Option<f64>,
    pub mem_req_bytes: Option<u64>,
    pub mem_lim_bytes: Option<u64>,
    pub node_pods_count: Option<usize>,
    pub raw: Value,
    pub helm_release: Option<HelmReleaseInfo>,
}

impl ResourceItem {
    pub fn from_json(context: &str, spec: &ResourceSpec, raw: Value) -> Self {
        if spec.is_helm_virtual {
            if let Some(info) = decode_helm_release_secret(&raw) {
                return Self::from_helm_secret(context, raw, info);
            }
        }
        let meta = raw.get("metadata");
        let name = meta
            .and_then(|m| m.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let namespace = meta
            .and_then(|m| m.get("namespace"))
            .and_then(|v| v.as_str())
            .map(String::from);
        let uid = meta
            .and_then(|m| m.get("uid"))
            .and_then(|v| v.as_str())
            .map(String::from)
            .unwrap_or_else(|| format!("{context}:{}:{}:{name}", spec.kind, namespace.as_deref().unwrap_or("")));
        let created_at = meta
            .and_then(|m| m.get("creationTimestamp"))
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc));

        let labels = parse_string_map(meta.and_then(|m| m.get("labels")));
        let annotations = parse_string_map(meta.and_then(|m| m.get("annotations")));
        let owner_refs = meta
            .and_then(|m| m.get("ownerReferences"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|o| {
                        Some(OwnerRefInfo {
                            api_version: o.get("apiVersion")?.as_str()?.to_string(),
                            kind: o.get("kind")?.as_str()?.to_string(),
                            name: o.get("name")?.as_str()?.to_string(),
                            uid: o.get("uid").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let age = created_at.map(format_age).unwrap_or_else(|| "-".to_string());
        let ns_str = namespace.clone().unwrap_or_default();
        let status_text: String;
        let severity: StatusSeverity;
        let mut containers = Vec::new();
        let mut restarts = 0i64;
        let (mut cpu_req_m, mut cpu_lim_m, mut mem_req_bytes, mut mem_lim_bytes) =
            (None, None, None, None);

        let columns = match spec.kind.as_str() {
            "Pod" => {
                let (st, sev) = pod_status(&raw);
                status_text = st;
                severity = sev;
                containers = parse_pod_containers(&raw);
                restarts = containers.iter().map(|c| c.restarts).sum();
                let (cr, cl, mr, ml) = sum_pod_resources(&raw);
                cpu_req_m = cr;
                cpu_lim_m = cl;
                mem_req_bytes = mr;
                mem_lim_bytes = ml;
                let node = raw
                    .pointer("/spec/nodeName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("-")
                    .to_string();
                let ready_count = containers.iter().filter(|c| c.ready).count();
                vec![
                    name.clone(),
                    ns_str,
                    format!("{ready_count}/{}", containers.len()),
                    restarts.to_string(),
                    status_text.clone(),
                    "-".to_string(),
                    "-".to_string(),
                    node,
                    age,
                ]
            }
            "Deployment" => {
                let desired = raw.pointer("/spec/replicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let ready = raw.pointer("/status/readyReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let updated = raw.pointer("/status/updatedReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let avail = raw.pointer("/status/availableReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                severity = workload_severity(ready, desired);
                status_text = if desired == 0 {
                    "Scaled to 0".to_string()
                } else if ready >= desired {
                    "Healthy".to_string()
                } else if ready > 0 {
                    "Progressing".to_string()
                } else {
                    "Degraded".to_string()
                };
                let images = extract_template_images(&raw);
                vec![
                    name.clone(),
                    ns_str,
                    format!("{ready}/{desired}"),
                    updated.to_string(),
                    avail.to_string(),
                    images,
                    age,
                ]
            }
            "StatefulSet" => {
                let desired = raw.pointer("/spec/replicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let ready = raw.pointer("/status/readyReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let updated = raw.pointer("/status/updatedReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let avail = raw.pointer("/status/availableReplicas").and_then(|v| v.as_i64()).unwrap_or(ready);
                severity = workload_severity(ready, desired);
                status_text = if desired == 0 { "Scaled to 0" } else if ready >= desired { "Healthy" } else { "Progressing" }.to_string();
                let images = extract_template_images(&raw);
                vec![name.clone(), ns_str, format!("{ready}/{desired}"), updated.to_string(), avail.to_string(), images, age]
            }
            "ReplicaSet" => {
                let desired = raw.pointer("/spec/replicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let ready = raw.pointer("/status/readyReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let avail = raw.pointer("/status/availableReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                severity = workload_severity(ready, desired);
                status_text = if desired == 0 { "Inactive" } else if ready >= desired { "Healthy" } else { "Progressing" }.to_string();
                let images = extract_template_images(&raw);
                vec![name.clone(), ns_str, format!("{ready}/{desired}"), desired.to_string(), avail.to_string(), images, age]
            }
            "DaemonSet" => {
                let desired = raw.pointer("/status/desiredNumberScheduled").and_then(|v| v.as_i64()).unwrap_or(0);
                let current = raw.pointer("/status/currentNumberScheduled").and_then(|v| v.as_i64()).unwrap_or(0);
                let ready = raw.pointer("/status/numberReady").and_then(|v| v.as_i64()).unwrap_or(0);
                severity = workload_severity(ready, desired);
                status_text = if ready >= desired { "Healthy" } else { "Progressing" }.to_string();
                let images = extract_template_images(&raw);
                vec![name.clone(), ns_str, desired.to_string(), current.to_string(), ready.to_string(), images, age]
            }
            "Job" => {
                let desired = raw.pointer("/spec/completions").and_then(|v| v.as_i64()).unwrap_or(1);
                let succeeded = raw.pointer("/status/succeeded").and_then(|v| v.as_i64()).unwrap_or(0);
                let failed = raw.pointer("/status/failed").and_then(|v| v.as_i64()).unwrap_or(0);
                let active = raw.pointer("/status/active").and_then(|v| v.as_i64()).unwrap_or(0);
                if succeeded >= desired {
                    status_text = "Complete".to_string();
                    severity = StatusSeverity::Healthy;
                } else if failed > 0 && active == 0 {
                    status_text = "Failed".to_string();
                    severity = StatusSeverity::Error;
                } else if active > 0 {
                    status_text = "Running".to_string();
                    severity = StatusSeverity::Progressing;
                } else {
                    status_text = "Pending".to_string();
                    severity = StatusSeverity::Warning;
                }
                let duration = job_duration(&raw);
                vec![name.clone(), ns_str, format!("{succeeded}/{desired}"), status_text.clone(), duration, age]
            }
            "CronJob" => {
                let sched = raw.pointer("/spec/schedule").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let suspend = raw.pointer("/spec/suspend").and_then(|v| v.as_bool()).unwrap_or(false);
                let active = raw.pointer("/status/active").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
                let last_sched = raw
                    .pointer("/status/lastScheduleTime")
                    .and_then(|v| v.as_str())
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|dt| format_age(dt.with_timezone(&Utc)))
                    .unwrap_or_else(|| "-".to_string());
                severity = if suspend { StatusSeverity::Neutral } else { StatusSeverity::Healthy };
                status_text = if suspend { "Suspended".to_string() } else { "Active".to_string() };
                vec![name.clone(), ns_str, sched, if suspend { "True" } else { "False" }.to_string(), active.to_string(), last_sched, age]
            }
            "Service" => {
                let svc_type = raw.pointer("/spec/type").and_then(|v| v.as_str()).unwrap_or("ClusterIP").to_string();
                let cluster_ip = raw.pointer("/spec/clusterIP").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let ports = raw
                    .pointer("/spec/ports")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|p| {
                                let port = p.get("port")?.as_i64()?;
                                let proto = p.get("protocol").and_then(|v| v.as_str()).unwrap_or("TCP");
                                if let Some(np) = p.get("nodePort").and_then(|v| v.as_i64()) {
                                    Some(format!("{port}:{np}/{proto}"))
                                } else {
                                    Some(format!("{port}/{proto}"))
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                let ext_ip = raw
                    .pointer("/status/loadBalancer/ingress")
                    .and_then(|v| v.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|i| i.get("ip").or_else(|| i.get("hostname")))
                    .and_then(|v| v.as_str())
                    .unwrap_or("-")
                    .to_string();
                status_text = svc_type.clone();
                severity = StatusSeverity::Healthy;
                vec![name.clone(), ns_str, svc_type, cluster_ip, ports, ext_ip, age]
            }
            "Ingress" => {
                let class = raw
                    .pointer("/spec/ingressClassName")
                    .and_then(|v| v.as_str())
                    .or_else(|| annotations.get("kubernetes.io/ingress.class").map(|s| s.as_str()))
                    .unwrap_or("-")
                    .to_string();
                let hosts = raw
                    .pointer("/spec/rules")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|r| r.get("host").and_then(|v| v.as_str()))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "*".to_string());
                let addr = raw
                    .pointer("/status/loadBalancer/ingress")
                    .and_then(|v| v.as_array())
                    .and_then(|a| a.first())
                    .and_then(|i| i.get("ip").or_else(|| i.get("hostname")))
                    .and_then(|v| v.as_str())
                    .unwrap_or("-")
                    .to_string();
                status_text = if addr == "-" { "Pending".to_string() } else { "Active".to_string() };
                severity = if addr == "-" { StatusSeverity::Neutral } else { StatusSeverity::Healthy };
                vec![name.clone(), ns_str, class, hosts, addr, age]
            }
            "ConfigMap" => {
                let keys = raw.get("data").and_then(|v| v.as_object()).map(|m| m.len()).unwrap_or(0)
                    + raw.get("binaryData").and_then(|v| v.as_object()).map(|m| m.len()).unwrap_or(0);
                status_text = format!("{keys} keys");
                severity = StatusSeverity::Neutral;
                vec![name.clone(), ns_str, keys.to_string(), age]
            }
            "Secret" => {
                let stype = raw.get("type").and_then(|v| v.as_str()).unwrap_or("Opaque").to_string();
                let keys = raw.get("data").and_then(|v| v.as_object()).map(|m| m.len()).unwrap_or(0);
                status_text = stype.clone();
                severity = StatusSeverity::Neutral;
                vec![name.clone(), ns_str, stype, keys.to_string(), age]
            }
            "Node" => {
                let unsched = raw.pointer("/spec/unschedulable").and_then(|v| v.as_bool()).unwrap_or(false);
                let ready = raw
                    .pointer("/status/conditions")
                    .and_then(|v| v.as_array())
                    .and_then(|arr| arr.iter().find(|c| c.get("type").and_then(|v| v.as_str()) == Some("Ready")))
                    .and_then(|c| c.get("status").and_then(|v| v.as_str()))
                    == Some("True");
                status_text = match (ready, unsched) {
                    (true, true) => "Ready,SchedulingDisabled".to_string(),
                    (true, false) => "Ready".to_string(),
                    (false, true) => "NotReady,Disabled".to_string(),
                    (false, false) => "NotReady".to_string(),
                };
                severity = if !ready { StatusSeverity::Error } else if unsched { StatusSeverity::Warning } else { StatusSeverity::Healthy };
                let roles: Vec<String> = labels
                    .keys()
                    .filter_map(|k| k.strip_prefix("node-role.kubernetes.io/"))
                    .filter(|r| !r.is_empty())
                    .map(String::from)
                    .collect();
                let roles_str = if roles.is_empty() { "worker".to_string() } else { roles.join(", ") };
                let version = raw
                    .pointer("/status/nodeInfo/kubeletVersion")
                    .and_then(|v| v.as_str())
                    .unwrap_or("-")
                    .to_string();
                let ip = raw
                    .pointer("/status/addresses")
                    .and_then(|v| v.as_array())
                    .and_then(|arr| arr.iter().find(|a| a.get("type").and_then(|v| v.as_str()) == Some("InternalIP")))
                    .and_then(|a| a.get("address").and_then(|v| v.as_str()))
                    .unwrap_or("-")
                    .to_string();
                let cpu_cap = raw
                    .pointer("/status/allocatable/cpu")
                    .or_else(|| raw.pointer("/status/capacity/cpu"))
                    .and_then(|v| v.as_str())
                    .and_then(parse_cpu_millicores);
                let mem_cap = raw
                    .pointer("/status/allocatable/memory")
                    .or_else(|| raw.pointer("/status/capacity/memory"))
                    .and_then(|v| v.as_str())
                    .and_then(parse_memory_bytes);
                cpu_lim_m = cpu_cap;
                mem_lim_bytes = mem_cap;
                vec![
                    name.clone(),
                    status_text.clone(),
                    "-".to_string(),
                    "-".to_string(),
                    "-".to_string(),
                    "-".to_string(),
                    "-".to_string(),
                    roles_str,
                    version,
                    ip,
                    age,
                ]
            }
            "Namespace" => {
                let phase = raw.pointer("/status/phase").and_then(|v| v.as_str()).unwrap_or("Active").to_string();
                status_text = phase.clone();
                severity = if phase == "Active" { StatusSeverity::Healthy } else { StatusSeverity::Warning };
                vec![name.clone(), phase, age]
            }
            "Event" => {
                let etype = raw.get("type").and_then(|v| v.as_str()).unwrap_or("Normal").to_string();
                let reason = raw.get("reason").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let msg = raw
                    .get("note")
                    .or_else(|| raw.get("message"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let obj_kind = raw
                    .pointer("/regarding/kind")
                    .or_else(|| raw.pointer("/involvedObject/kind"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let obj_name = raw
                    .pointer("/regarding/name")
                    .or_else(|| raw.pointer("/involvedObject/name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let count = raw
                    .pointer("/deprecatedCount")
                    .or_else(|| raw.get("count"))
                    .or_else(|| raw.pointer("/series/count"))
                    .and_then(|v| v.as_i64())
                    .unwrap_or(1);
                let ev_time = raw
                    .get("eventTime")
                    .or_else(|| raw.get("lastTimestamp"))
                    .or_else(|| raw.pointer("/deprecatedLastTimestamp"))
                    .and_then(|v| v.as_str())
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|dt| format_age(dt.with_timezone(&Utc)))
                    .unwrap_or_else(|| age.clone());
                status_text = etype.clone();
                severity = if etype == "Warning" { StatusSeverity::Warning } else { StatusSeverity::Neutral };
                vec![etype, reason, ns_str, format!("{obj_kind}/{obj_name}"), msg, count.to_string(), ev_time]
            }
            "PersistentVolumeClaim" => {
                let phase = raw.pointer("/status/phase").and_then(|v| v.as_str()).unwrap_or("Pending").to_string();
                status_text = phase.clone();
                severity = match phase.as_str() {
                    "Bound" => StatusSeverity::Healthy,
                    "Pending" => StatusSeverity::Warning,
                    _ => StatusSeverity::Error,
                };
                let cap = raw.pointer("/status/capacity/storage").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let sc = raw.pointer("/spec/storageClassName").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let vol = raw.pointer("/spec/volumeName").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                vec![name.clone(), ns_str, phase, cap, sc, vol, age]
            }
            "PersistentVolume" => {
                let phase = raw.pointer("/status/phase").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                status_text = phase.clone();
                severity = match phase.as_str() {
                    "Bound" | "Available" => StatusSeverity::Healthy,
                    "Released" => StatusSeverity::Warning,
                    _ => StatusSeverity::Error,
                };
                let cap = raw.pointer("/spec/capacity/storage").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let sc = raw.pointer("/spec/storageClassName").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let claim = raw
                    .pointer("/spec/claimRef")
                    .map(|c| {
                        format!(
                            "{}/{}",
                            c.get("namespace").and_then(|v| v.as_str()).unwrap_or(""),
                            c.get("name").and_then(|v| v.as_str()).unwrap_or("")
                        )
                    })
                    .unwrap_or_else(|| "-".to_string());
                vec![name.clone(), phase, cap, sc, claim, age]
            }
            "HorizontalPodAutoscaler" => {
                let ref_kind = raw.pointer("/spec/scaleTargetRef/kind").and_then(|v| v.as_str()).unwrap_or("");
                let ref_name = raw.pointer("/spec/scaleTargetRef/name").and_then(|v| v.as_str()).unwrap_or("");
                let min_r = raw.pointer("/spec/minReplicas").and_then(|v| v.as_i64()).unwrap_or(1);
                let max_r = raw.pointer("/spec/maxReplicas").and_then(|v| v.as_i64()).unwrap_or(1);
                let cur_r = raw.pointer("/status/currentReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                status_text = format!("{cur_r}/{max_r}");
                severity = StatusSeverity::Healthy;
                vec![name.clone(), ns_str, format!("{ref_kind}/{ref_name}"), format!("{min_r}/{max_r}"), cur_r.to_string(), age]
            }
            "CustomResourceDefinition" => {
                let group = raw.pointer("/spec/group").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let kind = raw.pointer("/spec/names/kind").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let scope = raw.pointer("/spec/scope").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                status_text = scope.clone();
                severity = StatusSeverity::Neutral;
                vec![name.clone(), group, kind, scope, age]
            }
            _ => {
                let (st, sev) = generic_condition_status(&raw);
                status_text = st;
                severity = sev;
                if spec.namespaced {
                    vec![name.clone(), ns_str, status_text.clone(), age]
                } else {
                    vec![name.clone(), status_text.clone(), age]
                }
            }
        };

        Self {
            uid,
            context: context.to_string(),
            namespace,
            name,
            api_version: spec.api_version(),
            kind: spec.kind.clone(),
            status_text,
            severity,
            created_at,
            labels,
            annotations,
            owner_refs,
            columns,
            containers,
            restarts,
            cpu_usage_m: None,
            mem_usage_bytes: None,
            cpu_req_m,
            cpu_lim_m,
            mem_req_bytes,
            mem_lim_bytes,
            node_pods_count: None,
            raw,
            helm_release: None,
        }
    }

    fn from_helm_secret(context: &str, raw: Value, info: HelmReleaseInfo) -> Self {
        let meta = raw.get("metadata");
        let uid = meta
            .and_then(|m| m.get("uid"))
            .and_then(|v| v.as_str())
            .map(String::from)
            .unwrap_or_else(|| format!("{context}:helm:{}:{}", info.namespace, info.name));
        let created_at = meta
            .and_then(|m| m.get("creationTimestamp"))
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc));
        let age = created_at.map(format_age).unwrap_or_else(|| "-".to_string());
        let severity = match info.status.as_str() {
            "deployed" => StatusSeverity::Healthy,
            "failed" => StatusSeverity::Error,
            "pending-install" | "pending-upgrade" | "pending-rollback" => StatusSeverity::Progressing,
            "superseded" | "uninstalling" => StatusSeverity::Warning,
            _ => StatusSeverity::Neutral,
        };
        let chart = if info.chart_version.is_empty() {
            info.chart_name.clone()
        } else {
            format!("{}-{}", info.chart_name, info.chart_version)
        };
        let columns = vec![
            info.name.clone(),
            info.namespace.clone(),
            chart,
            info.app_version.clone(),
            info.version.to_string(),
            info.status.clone(),
            age,
        ];
        Self {
            uid,
            context: context.to_string(),
            namespace: Some(info.namespace.clone()),
            name: info.name.clone(),
            api_version: "helm/v1".to_string(),
            kind: "Release".to_string(),
            status_text: info.status.clone(),
            severity,
            created_at,
            labels: parse_string_map(meta.and_then(|m| m.get("labels"))),
            annotations: parse_string_map(meta.and_then(|m| m.get("annotations"))),
            owner_refs: Vec::new(),
            columns,
            containers: Vec::new(),
            restarts: 0,
            cpu_usage_m: None,
            mem_usage_bytes: None,
            cpu_req_m: None,
            cpu_lim_m: None,
            mem_req_bytes: None,
            mem_lim_bytes: None,
            node_pods_count: None,
            raw,
            helm_release: Some(info),
        }
    }

    pub fn apply_metrics(&mut self, cpu_m: Option<f64>, mem_b: Option<u64>) {
        self.cpu_usage_m = cpu_m;
        self.mem_usage_bytes = mem_b;
        if self.kind == "Pod" && self.columns.len() >= 7 {
            self.columns[5] = cpu_m.map(format_cpu).unwrap_or_else(|| "-".to_string());
            self.columns[6] = mem_b.map(format_bytes).unwrap_or_else(|| "-".to_string());
        } else if self.kind == "Node" && self.columns.len() >= 7 {
            self.columns[3] = cpu_m.map(format_cpu).unwrap_or_else(|| "-".to_string());
            self.columns[5] = mem_b.map(format_bytes).unwrap_or_else(|| "-".to_string());
        }
    }

    pub fn apply_node_allocation(&mut self, pods: usize, cpu_req_m: f64, mem_req_bytes: u64) {
        if self.kind != "Node" || self.columns.len() < 7 {
            return;
        }
        self.node_pods_count = Some(pods);
        self.cpu_req_m = Some(cpu_req_m);
        self.mem_req_bytes = Some(mem_req_bytes);
        self.columns[2] = pods.to_string();
        let cpu_pct = self
            .cpu_lim_m
            .filter(|&c| c > 0.0)
            .map(|c| format!("{:.0}%", (cpu_req_m / c * 100.0).min(999.0)))
            .unwrap_or_else(|| "-".to_string());
        let mem_pct = self
            .mem_lim_bytes
            .filter(|&c| c > 0)
            .map(|c| format!("{:.0}%", (mem_req_bytes as f64 / c as f64 * 100.0).min(999.0)))
            .unwrap_or_else(|| "-".to_string());
        self.columns[4] = cpu_pct;
        self.columns[6] = mem_pct;
    }
}

fn parse_string_map(val: Option<&Value>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if let Some(obj) = val.and_then(|v| v.as_object()) {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                map.insert(k.clone(), s.to_string());
            }
        }
    }
    map
}

fn workload_severity(ready: i64, desired: i64) -> StatusSeverity {
    if desired == 0 {
        StatusSeverity::Neutral
    } else if ready >= desired {
        StatusSeverity::Healthy
    } else if ready > 0 {
        StatusSeverity::Warning
    } else {
        StatusSeverity::Error
    }
}

fn extract_template_images(raw: &Value) -> String {
    raw.pointer("/spec/template/spec/containers")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|c| c.get("image").and_then(|v| v.as_str()))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

fn job_duration(raw: &Value) -> String {
    let start = raw
        .pointer("/status/startTime")
        .and_then(|v| v.as_str())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));
    let end = raw
        .pointer("/status/completionTime")
        .and_then(|v| v.as_str())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(Utc::now);
    match start {
        Some(st) => format_duration_secs((end - st).num_seconds().max(0)),
        None => "-".to_string(),
    }
}

pub fn pod_status(raw: &Value) -> (String, StatusSeverity) {
    if raw.pointer("/metadata/deletionTimestamp").is_some() {
        return ("Terminating".to_string(), StatusSeverity::Warning);
    }
    let phase = raw
        .pointer("/status/phase")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown");
    let mut reason = phase.to_string();
    let mut severity = match phase {
        "Running" => StatusSeverity::Healthy,
        "Succeeded" => StatusSeverity::Neutral,
        "Pending" => StatusSeverity::Warning,
        "Failed" => StatusSeverity::Error,
        _ => StatusSeverity::Warning,
    };

    if let Some(cs) = raw.pointer("/status/containerStatuses").and_then(|v| v.as_array()) {
        for c in cs {
            if let Some(w_reason) = c.pointer("/state/waiting/reason").and_then(|v| v.as_str()) {
                reason = w_reason.to_string();
                severity = match w_reason {
                    "ContainerCreating" | "PodInitializing" => StatusSeverity::Progressing,
                    "CrashLoopBackOff" | "ImagePullBackOff" | "ErrImagePull" | "CreateContainerConfigError" | "InvalidImageName" => StatusSeverity::Error,
                    _ => StatusSeverity::Warning,
                };
                break;
            }
            if let Some(t_reason) = c.pointer("/state/terminated/reason").and_then(|v| v.as_str()) {
                if t_reason != "Completed" {
                    reason = t_reason.to_string();
                    severity = StatusSeverity::Error;
                    break;
                }
            }
            let ready = c.get("ready").and_then(|v| v.as_bool()).unwrap_or(false);
            if phase == "Running" && !ready {
                severity = StatusSeverity::Progressing;
            }
        }
    }
    (reason, severity)
}

fn parse_pod_containers(raw: &Value) -> Vec<ContainerDot> {
    let mut dots = Vec::new();
    let statuses = raw.pointer("/status/containerStatuses").and_then(|v| v.as_array());
    if let Some(specs) = raw.pointer("/spec/containers").and_then(|v| v.as_array()) {
        for sp in specs {
            let name = sp.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let st = statuses.and_then(|arr| {
                arr.iter().find(|s| s.get("name").and_then(|v| v.as_str()) == Some(&name))
            });
            let ready = st.and_then(|s| s.get("ready")).and_then(|v| v.as_bool()).unwrap_or(false);
            let restarts = st.and_then(|s| s.get("restartCount")).and_then(|v| v.as_i64()).unwrap_or(0);
            let (state, reason) = if let Some(s) = st {
                if s.pointer("/state/running").is_some() {
                    if ready { (StatusSeverity::Healthy, None) } else { (StatusSeverity::Progressing, Some("NotReady".into())) }
                } else if let Some(r) = s.pointer("/state/waiting/reason").and_then(|v| v.as_str()) {
                    let sev = if r == "ContainerCreating" { StatusSeverity::Progressing } else { StatusSeverity::Error };
                    (sev, Some(r.to_string()))
                } else if let Some(r) = s.pointer("/state/terminated/reason").and_then(|v| v.as_str()) {
                    let sev = if r == "Completed" { StatusSeverity::Neutral } else { StatusSeverity::Error };
                    (sev, Some(r.to_string()))
                } else {
                    (StatusSeverity::Neutral, None)
                }
            } else {
                (StatusSeverity::Neutral, None)
            };
            dots.push(ContainerDot { name, ready, state, restarts, reason });
        }
    }
    dots
}

fn sum_pod_resources(raw: &Value) -> (Option<f64>, Option<f64>, Option<u64>, Option<u64>) {
    let mut cpu_req = 0.0;
    let mut cpu_lim = 0.0;
    let mut mem_req = 0u64;
    let mut mem_lim = 0u64;
    let mut has_cr = false;
    let mut has_cl = false;
    let mut has_mr = false;
    let mut has_ml = false;

    if let Some(cs) = raw.pointer("/spec/containers").and_then(|v| v.as_array()) {
        for c in cs {
            if let Some(s) = c.pointer("/resources/requests/cpu").and_then(|v| v.as_str()) {
                if let Some(m) = parse_cpu_millicores(s) {
                    cpu_req += m;
                    has_cr = true;
                }
            }
            if let Some(s) = c.pointer("/resources/limits/cpu").and_then(|v| v.as_str()) {
                if let Some(m) = parse_cpu_millicores(s) {
                    cpu_lim += m;
                    has_cl = true;
                }
            }
            if let Some(s) = c.pointer("/resources/requests/memory").and_then(|v| v.as_str()) {
                if let Some(b) = parse_memory_bytes(s) {
                    mem_req += b;
                    has_mr = true;
                }
            }
            if let Some(s) = c.pointer("/resources/limits/memory").and_then(|v| v.as_str()) {
                if let Some(b) = parse_memory_bytes(s) {
                    mem_lim += b;
                    has_ml = true;
                }
            }
        }
    }
    (
        has_cr.then_some(cpu_req),
        has_cl.then_some(cpu_lim),
        has_mr.then_some(mem_req),
        has_ml.then_some(mem_lim),
    )
}

fn generic_condition_status(raw: &Value) -> (String, StatusSeverity) {
    if let Some(conds) = raw.pointer("/status/conditions").and_then(|v| v.as_array()) {
        if let Some(c) = conds.iter().find(|c| {
            matches!(
                c.get("type").and_then(|v| v.as_str()),
                Some("Ready" | "Available" | "Synced" | "Healthy")
            )
        }) {
            let t = c.get("type").and_then(|v| v.as_str()).unwrap_or("Ready");
            let s = c.get("status").and_then(|v| v.as_str()).unwrap_or("");
            if s == "True" {
                return (t.to_string(), StatusSeverity::Healthy);
            } else if s == "False" {
                let reason = c.get("reason").and_then(|v| v.as_str()).unwrap_or("NotReady");
                return (reason.to_string(), StatusSeverity::Error);
            }
        }
    }
    if let Some(phase) = raw.pointer("/status/phase").and_then(|v| v.as_str()) {
        return (phase.to_string(), StatusSeverity::Neutral);
    }
    ("Active".to_string(), StatusSeverity::Neutral)
}

pub fn format_age(dt: DateTime<Utc>) -> String {
    let secs = (Utc::now() - dt).num_seconds().max(0);
    format_duration_secs(secs)
}

pub fn format_duration_secs(secs: i64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86400 {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        if h < 12 && m > 0 {
            format!("{h}h{m}m")
        } else {
            format!("{h}h")
        }
    } else if secs < 86400 * 365 {
        format!("{}d", secs / 86400)
    } else {
        format!("{}y", secs / (86400 * 365))
    }
}

pub fn parse_cpu_millicores(s: &str) -> Option<f64> {
    let s = s.trim();
    if let Some(v) = s.strip_suffix('n') {
        v.parse::<f64>().ok().map(|n| n / 1_000_000.0)
    } else if let Some(v) = s.strip_suffix('u') {
        v.parse::<f64>().ok().map(|n| n / 1_000.0)
    } else if let Some(v) = s.strip_suffix('m') {
        v.parse::<f64>().ok()
    } else {
        s.parse::<f64>().ok().map(|n| n * 1000.0)
    }
}

pub fn parse_memory_bytes(s: &str) -> Option<u64> {
    let s = s.trim();
    let units: &[(&str, f64)] = &[
        ("Ki", 1024.0),
        ("Mi", 1024.0_f64.powi(2)),
        ("Gi", 1024.0_f64.powi(3)),
        ("Ti", 1024.0_f64.powi(4)),
        ("Pi", 1024.0_f64.powi(5)),
        ("K", 1000.0),
        ("M", 1000.0_f64.powi(2)),
        ("G", 1000.0_f64.powi(3)),
        ("T", 1000.0_f64.powi(4)),
    ];
    for (suffix, mult) in units {
        if let Some(v) = s.strip_suffix(suffix) {
            return v.parse::<f64>().ok().map(|n| (n * mult) as u64);
        }
    }
    s.parse::<u64>().ok()
}

pub fn format_cpu(millicores: f64) -> String {
    if millicores >= 1000.0 {
        format!("{:.2}", millicores / 1000.0)
    } else if millicores >= 1.0 {
        format!("{:.0}m", millicores)
    } else {
        format!("{:.1}m", millicores)
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KI: f64 = 1024.0;
    const MI: f64 = KI * 1024.0;
    const GI: f64 = MI * 1024.0;
    let b = bytes as f64;
    if b >= GI {
        format!("{:.1}Gi", b / GI)
    } else if b >= MI {
        format!("{:.0}Mi", b / MI)
    } else if b >= KI {
        format!("{:.0}Ki", b / KI)
    } else {
        format!("{bytes}B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use serde_json::json;
    use std::io::Write;

    #[test]
    fn test_cpu_memory_parsing_and_formatting() {
        assert_eq!(parse_cpu_millicores("250m"), Some(250.0));
        assert_eq!(parse_cpu_millicores("2"), Some(2000.0));
        assert_eq!(parse_cpu_millicores("50000000n"), Some(50.0));
        assert_eq!(format_cpu(250.0), "250m");
        assert_eq!(format_cpu(1500.0), "1.50");

        assert_eq!(parse_memory_bytes("128Mi"), Some(128 * 1024 * 1024));
        assert_eq!(parse_memory_bytes("2Gi"), Some(2 * 1024 * 1024 * 1024));
        assert_eq!(format_bytes(256 * 1024 * 1024), "256Mi");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.0Gi");
    }

    #[test]
    fn test_pod_status_classification() {
        let running = json!({
            "metadata": { "name": "web-1" },
            "status": {
                "phase": "Running",
                "containerStatuses": [{ "name": "app", "ready": true, "state": { "running": {} } }]
            }
        });
        assert_eq!(pod_status(&running), ("Running".to_string(), StatusSeverity::Healthy));

        let crash = json!({
            "metadata": { "name": "web-2" },
            "status": {
                "phase": "Running",
                "containerStatuses": [{ "name": "app", "ready": false, "state": { "waiting": { "reason": "CrashLoopBackOff" } } }]
            }
        });
        assert_eq!(pod_status(&crash), ("CrashLoopBackOff".to_string(), StatusSeverity::Error));
    }

    #[test]
    fn test_helm_release_decode() {
        let release = json!({
            "name": "nginx",
            "namespace": "web",
            "version": 3,
            "info": { "status": "deployed", "notes": "Enjoy nginx" },
            "chart": { "metadata": { "name": "nginx", "version": "1.2.3", "appVersion": "1.27.0" } },
            "manifest": "kind: Service\n",
            "config": { "replicaCount": 2 }
        });
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(serde_json::to_string(&release).unwrap().as_bytes()).unwrap();
        let gz_bytes = gz.finish().unwrap();
        let double_b64 = BASE64.encode(BASE64.encode(&gz_bytes));

        let secret = json!({
            "metadata": { "name": "sh.helm.release.v1.nginx.v3", "namespace": "web", "labels": { "owner": "helm" } },
            "data": { "release": double_b64 }
        });
        let info = decode_helm_release_secret(&secret).expect("should decode helm release");
        assert_eq!(info.name, "nginx");
        assert_eq!(info.version, 3);
        assert_eq!(info.chart_version, "1.2.3");
        assert_eq!(info.status, "deployed");
    }
}
