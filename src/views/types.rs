use crate::k8s::resources::ResourceSpec;
use crate::preferences::Workspace;
use std::time::Instant;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Home,
    Explorer,
}

#[derive(Debug, Clone)]
pub enum TabContent {
    Health,
    ResourcesOverview,
    List {
        spec: ResourceSpec,
    },
    Detail {
        context: String,
        namespace: Option<String>,
        name: String,
        spec: ResourceSpec,
        initial_subtab: DetailSubTab,
    },
}

impl TabContent {
    pub fn title(&self) -> String {
        match self {
            TabContent::Health => "Health".to_string(),
            TabContent::ResourcesOverview => "Resources".to_string(),
            TabContent::List { spec } => spec.title.clone(),
            TabContent::Detail { name, .. } => name.clone(),
        }
    }

    pub fn icon(&self) -> &'static str {
        match self {
            TabContent::Health => "icons/activity.svg",
            TabContent::ResourcesOverview => "icons/cpu.svg",
            TabContent::List { spec } => spec_icon(&spec.kind),
            TabContent::Detail { spec, .. } => spec_icon(&spec.kind),
        }
    }

    pub fn path(&self) -> String {
        match self {
            TabContent::Health => "health".to_string(),
            TabContent::ResourcesOverview => "resources".to_string(),
            TabContent::List { spec } => spec.path.clone(),
            TabContent::Detail { context, namespace, name, spec, .. } => {
                format!("{}/{context}/{}/{name}", spec.path, namespace.as_deref().unwrap_or("-"))
            }
        }
    }

    pub fn matches_list(&self, path: &str) -> bool {
        match self {
            TabContent::Health => path == "health",
            TabContent::ResourcesOverview => path == "resources",
            TabContent::List { spec } => spec.path == path,
            TabContent::Detail { .. } => false,
        }
    }
}

pub fn spec_icon(kind: &str) -> &'static str {
    match kind {
        "Node" => "icons/server.svg",
        "Namespace" | "Event" | "Lease" => "icons/kubernetes.svg",
        "Deployment" | "Pod" | "ReplicaSet" | "DaemonSet" | "StatefulSet" | "Job" | "CronJob" => "icons/layers.svg",
        "Release" => "icons/helm.svg",
        "Service" | "Ingress" | "NetworkPolicy" | "EndpointSlice" | "IngressClass" => "icons/network.svg",
        "Secret" | "ConfigMap" | "HorizontalPodAutoscaler" | "PodTemplate" | "LimitRange" | "ResourceQuota" | "PodDisruptionBudget" => "icons/sliders.svg",
        "PersistentVolume" | "PersistentVolumeClaim" | "VolumeAttachment" | "CSINode" | "CSIDriver" | "StorageClass" => "icons/hard-drive.svg",
        "ServiceAccount" | "Role" | "RoleBinding" | "ClusterRole" | "ClusterRoleBinding" | "CertificateSigningRequest" => "icons/shield.svg",
        "CustomResourceDefinition" | "PriorityClass" | "RuntimeClass" | "MutatingWebhookConfiguration" | "ValidatingWebhookConfiguration" => "icons/wrench.svg",
        _ => "icons/puzzle.svg",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailSubTab {
    Overview,
    Logs,
    Files,
    Yaml,
    Events,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Error,
    Info,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub id: String,
    pub kind: ToastKind,
    pub title: String,
    pub message: Option<String>,
    pub created_at: Instant,
}

#[derive(Debug, Clone)]
pub struct DeleteTarget {
    pub context: String,
    pub namespace: Option<String>,
    pub spec: ResourceSpec,
    pub name: String,
}

#[derive(Debug, Clone)]
pub enum ActiveModal {
    CommandPalette,
    CreateResource {
        target_context: String,
        selected_template: &'static str,
    },
    PortForwards {
        prefill_ctx: String,
        prefill_ns: String,
        prefill_kind: String,
        prefill_name: String,
        prefill_port: String,
    },
    Scale {
        context: String,
        namespace: String,
        spec: ResourceSpec,
        name: String,
        replicas: i32,
    },
    DeleteConfirm {
        targets: Vec<DeleteTarget>,
    },
    WorkspaceEditor {
        existing: Option<Workspace>,
        contexts: Vec<String>,
    },
    Settings,
    Shortcuts,
    Update,
}

pub const YAML_TEMPLATES: &[(&str, &str)] = &[
    (
        "Deployment",
        r#"apiVersion: apps/v1
kind: Deployment
metadata:
  name: nginx-deployment
  namespace: default
  labels:
    app: nginx
spec:
  replicas: 2
  selector:
    matchLabels:
      app: nginx
  template:
    metadata:
      labels:
        app: nginx
    spec:
      containers:
      - name: nginx
        image: nginx:1.27
        ports:
        - containerPort: 80
"#,
    ),
    (
        "Pod",
        r#"apiVersion: v1
kind: Pod
metadata:
  name: debug-pod
  namespace: default
spec:
  containers:
  - name: busybox
    image: busybox:1.36
    command: ["sh", "-c", "sleep 3600"]
"#,
    ),
    (
        "Service",
        r#"apiVersion: v1
kind: Service
metadata:
  name: nginx-svc
  namespace: default
spec:
  selector:
    app: nginx
  ports:
  - name: http
    port: 80
    targetPort: 80
"#,
    ),
    (
        "ConfigMap",
        r#"apiVersion: v1
kind: ConfigMap
metadata:
  name: app-config
  namespace: default
data:
  LOG_LEVEL: "info"
  ENVIRONMENT: "dev"
"#,
    ),
    (
        "Secret",
        r#"apiVersion: v1
kind: Secret
metadata:
  name: app-secret
  namespace: default
type: Opaque
stringData:
  API_KEY: "change-me"
"#,
    ),
    (
        "Namespace",
        r#"apiVersion: v1
kind: Namespace
metadata:
  name: my-namespace
"#,
    ),
];
