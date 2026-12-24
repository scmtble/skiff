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
    pub restarts: i64,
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

    pub fn supports_reconcile(&self) -> Option<&'static str> {
        match (self.group.as_str(), self.kind.as_str()) {
            ("argoproj.io", "Application") => Some("Refresh"),
            ("kustomize.toolkit.fluxcd.io", "Kustomization")
            | ("helm.toolkit.fluxcd.io", "HelmRelease")
            | ("source.toolkit.fluxcd.io", "GitRepository")
            | ("source.toolkit.fluxcd.io", "HelmRepository") => Some("Reconcile"),
            ("external-secrets.io", "ExternalSecret") => Some("Force Sync"),
            _ => None,
        }
    }

    pub fn columns(&self) -> Vec<ColumnDef> {
        match self.kind.as_str() {
            "Pod" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 260.0, right_align: false, mono: false },
                ColumnDef { title: "Ready", width: 75.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "CPU Usage", width: 160.0, right_align: false, mono: false },
                ColumnDef { title: "Memory Usage", width: 160.0, right_align: false, mono: false },
                ColumnDef { title: "Restarts", width: 75.0, right_align: false, mono: false },
                ColumnDef { title: "Last Restart", width: 105.0, right_align: false, mono: false },
                ColumnDef { title: "Last Restart Reason", width: 155.0, right_align: false, mono: false },
                ColumnDef { title: "Node", width: 160.0, right_align: false, mono: false },
                ColumnDef { title: "Controller", width: 105.0, right_align: false, mono: false },
                ColumnDef { title: "Pod IP", width: 115.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "Deployment" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 250.0, right_align: false, mono: false },
                ColumnDef { title: "Ready", width: 80.0, right_align: false, mono: false },
                ColumnDef { title: "Desired", width: 85.0, right_align: false, mono: false },
                ColumnDef { title: "Updated", width: 85.0, right_align: false, mono: false },
                ColumnDef { title: "Available", width: 85.0, right_align: false, mono: false },
                ColumnDef { title: "CPU Usage", width: 160.0, right_align: false, mono: false },
                ColumnDef { title: "Memory Usage", width: 160.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "StatefulSet" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 250.0, right_align: false, mono: false },
                ColumnDef { title: "Updated", width: 80.0, right_align: false, mono: false },
                ColumnDef { title: "Ready", width: 80.0, right_align: false, mono: false },
                ColumnDef { title: "Desired", width: 85.0, right_align: false, mono: false },
                ColumnDef { title: "Available", width: 85.0, right_align: false, mono: false },
                ColumnDef { title: "CPU Usage", width: 160.0, right_align: false, mono: false },
                ColumnDef { title: "Memory Usage", width: 160.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "ReplicaSet" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 260.0, right_align: false, mono: false },
                ColumnDef { title: "Ready", width: 80.0, right_align: false, mono: false },
                ColumnDef { title: "Available", width: 85.0, right_align: false, mono: false },
                ColumnDef { title: "CPU Usage", width: 160.0, right_align: false, mono: false },
                ColumnDef { title: "Memory Usage", width: 160.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "DaemonSet" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 250.0, right_align: false, mono: false },
                ColumnDef { title: "Current", width: 80.0, right_align: false, mono: false },
                ColumnDef { title: "Ready", width: 80.0, right_align: false, mono: false },
                ColumnDef { title: "Desired", width: 85.0, right_align: false, mono: false },
                ColumnDef { title: "Updated", width: 85.0, right_align: false, mono: false },
                ColumnDef { title: "Available", width: 85.0, right_align: false, mono: false },
                ColumnDef { title: "CPU Usage", width: 160.0, right_align: false, mono: false },
                ColumnDef { title: "Memory Usage", width: 160.0, right_align: false, mono: false },
                ColumnDef { title: "Node Selector", width: 180.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "Job" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 260.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 105.0, right_align: false, mono: false },
                ColumnDef { title: "Succeeded", width: 95.0, right_align: false, mono: false },
                ColumnDef { title: "Failures", width: 95.0, right_align: false, mono: false },
                ColumnDef { title: "Duration", width: 95.0, right_align: false, mono: false },
                ColumnDef { title: "Owner", width: 200.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "CronJob" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 250.0, right_align: false, mono: false },
                ColumnDef { title: "Schedule", width: 125.0, right_align: false, mono: false },
                ColumnDef { title: "Active Jobs", width: 95.0, right_align: false, mono: false },
                ColumnDef { title: "Last Schedule", width: 115.0, right_align: false, mono: false },
                ColumnDef { title: "Suspended", width: 95.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "Service" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 230.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 95.0, right_align: false, mono: false },
                ColumnDef { title: "Type", width: 115.0, right_align: false, mono: false },
                ColumnDef { title: "Cluster IP", width: 120.0, right_align: false, mono: false },
                ColumnDef { title: "External IP", width: 165.0, right_align: false, mono: false },
                ColumnDef { title: "Ports", width: 185.0, right_align: false, mono: false },
                ColumnDef { title: "Selector", width: 185.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "Ingress" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 230.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 95.0, right_align: false, mono: false },
                ColumnDef { title: "Rules", width: 260.0, right_align: false, mono: false },
                ColumnDef { title: "Class", width: 110.0, right_align: false, mono: false },
                ColumnDef { title: "Load Balancers", width: 145.0, right_align: false, mono: false },
                ColumnDef { title: "Ports", width: 95.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "ConfigMap" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 260.0, right_align: false, mono: false },
                ColumnDef { title: "Count", width: 75.0, right_align: false, mono: false },
                ColumnDef { title: "Keys", width: 320.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "Secret" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 250.0, right_align: false, mono: false },
                ColumnDef { title: "Type", width: 230.0, right_align: false, mono: false },
                ColumnDef { title: "Count", width: 75.0, right_align: false, mono: false },
                ColumnDef { title: "Keys", width: 280.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "ServiceAccount" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 280.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "Node" => vec![
                ColumnDef { title: "Name", width: 240.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 115.0, right_align: false, mono: false },
                ColumnDef { title: "Pods", width: 105.0, right_align: false, mono: false },
                ColumnDef { title: "CPU Usage", width: 160.0, right_align: false, mono: false },
                ColumnDef { title: "CPU Allocation", width: 145.0, right_align: false, mono: false },
                ColumnDef { title: "Memory Usage", width: 160.0, right_align: false, mono: false },
                ColumnDef { title: "Memory Allocation", width: 145.0, right_align: false, mono: false },
                ColumnDef { title: "Roles", width: 115.0, right_align: false, mono: false },
                ColumnDef { title: "kubelet", width: 115.0, right_align: false, mono: false },
                ColumnDef { title: "Operating System", width: 150.0, right_align: false, mono: false },
                ColumnDef { title: "Kernel Version", width: 140.0, right_align: false, mono: false },
                ColumnDef { title: "Container Runtime", width: 150.0, right_align: false, mono: false },
                ColumnDef { title: "Internal IP", width: 125.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "Namespace" => vec![
                ColumnDef { title: "Name", width: 280.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 120.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "Event" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Object", width: 230.0, right_align: false, mono: false },
                ColumnDef { title: "Reason", width: 140.0, right_align: false, mono: false },
                ColumnDef { title: "Message", width: 340.0, right_align: false, mono: false },
                ColumnDef { title: "Type", width: 85.0, right_align: false, mono: false },
                ColumnDef { title: "Count", width: 70.0, right_align: false, mono: false },
                ColumnDef { title: "Last Seen", width: 90.0, right_align: false, mono: false },
            ],
            "Release" if self.is_helm_virtual => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 240.0, right_align: false, mono: false },
                ColumnDef { title: "Revision", width: 80.0, right_align: false, mono: false },
                ColumnDef { title: "Chart", width: 185.0, right_align: false, mono: false },
                ColumnDef { title: "App Version", width: 115.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 95.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "PersistentVolumeClaim" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 240.0, right_align: false, mono: false },
                ColumnDef { title: "Capacity", width: 85.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 85.0, right_align: false, mono: false },
                ColumnDef { title: "Volume", width: 210.0, right_align: false, mono: false },
                ColumnDef { title: "Access Modes", width: 125.0, right_align: false, mono: false },
                ColumnDef { title: "Volume Mode", width: 115.0, right_align: false, mono: false },
                ColumnDef { title: "Storage Class", width: 145.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "PersistentVolume" => vec![
                ColumnDef { title: "Name", width: 250.0, right_align: false, mono: false },
                ColumnDef { title: "Capacity", width: 85.0, right_align: false, mono: false },
                ColumnDef { title: "Type", width: 95.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 85.0, right_align: false, mono: false },
                ColumnDef { title: "Access Modes", width: 120.0, right_align: false, mono: false },
                ColumnDef { title: "Claim", width: 220.0, right_align: false, mono: false },
                ColumnDef { title: "Reclaim Policy", width: 115.0, right_align: false, mono: false },
                ColumnDef { title: "Volume Mode", width: 115.0, right_align: false, mono: false },
                ColumnDef { title: "Storage Class", width: 145.0, right_align: false, mono: false },
                ColumnDef { title: "Reason", width: 95.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "VolumeAttachment" => vec![
                ColumnDef { title: "Name", width: 260.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 105.0, right_align: false, mono: false },
                ColumnDef { title: "Attacher", width: 210.0, right_align: false, mono: false },
                ColumnDef { title: "Persistent Volume", width: 200.0, right_align: false, mono: false },
                ColumnDef { title: "Node Name", width: 180.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "HorizontalPodAutoscaler" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 230.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 95.0, right_align: false, mono: false },
                ColumnDef { title: "Replicas", width: 80.0, right_align: false, mono: false },
                ColumnDef { title: "Desired", width: 80.0, right_align: false, mono: false },
                ColumnDef { title: "Min/Max Pods", width: 105.0, right_align: false, mono: false },
                ColumnDef { title: "Target Ref", width: 210.0, right_align: false, mono: false },
                ColumnDef { title: "Last Scale", width: 95.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "PodDisruptionBudget" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 230.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 115.0, right_align: false, mono: false },
                ColumnDef { title: "Policy", width: 145.0, right_align: false, mono: false },
                ColumnDef { title: "Healthy Pods", width: 105.0, right_align: false, mono: false },
                ColumnDef { title: "Allowed Disruptions", width: 140.0, right_align: false, mono: false },
                ColumnDef { title: "Pod Selector", width: 180.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "NetworkPolicy" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 230.0, right_align: false, mono: false },
                ColumnDef { title: "Pod Selector", width: 200.0, right_align: false, mono: false },
                ColumnDef { title: "Types", width: 125.0, right_align: false, mono: false },
                ColumnDef { title: "Ingress Rules", width: 110.0, right_align: false, mono: false },
                ColumnDef { title: "Egress Rules", width: 110.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "EndpointSlice" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 240.0, right_align: false, mono: false },
                ColumnDef { title: "IP Addresses", width: 210.0, right_align: false, mono: false },
                ColumnDef { title: "Ports", width: 150.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "PriorityClass" => vec![
                ColumnDef { title: "Name", width: 250.0, right_align: false, mono: false },
                ColumnDef { title: "Description", width: 280.0, right_align: false, mono: false },
                ColumnDef { title: "Preemption Policy", width: 165.0, right_align: false, mono: false },
                ColumnDef { title: "Global Default", width: 120.0, right_align: false, mono: false },
                ColumnDef { title: "Value", width: 110.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "ResourceQuota" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 230.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 95.0, right_align: false, mono: false },
                ColumnDef { title: "Resource Usage", width: 320.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "StorageClass" => vec![
                ColumnDef { title: "Name", width: 240.0, right_align: false, mono: false },
                ColumnDef { title: "Provisioner", width: 250.0, right_align: false, mono: false },
                ColumnDef { title: "Reclaim Policy", width: 120.0, right_align: false, mono: false },
                ColumnDef { title: "Volume Binding", width: 165.0, right_align: false, mono: false },
                ColumnDef { title: "Expand", width: 75.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "CustomResourceDefinition" => vec![
                ColumnDef { title: "Name", width: 290.0, right_align: false, mono: false },
                ColumnDef { title: "Kind", width: 185.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 105.0, right_align: false, mono: false },
                ColumnDef { title: "Scope", width: 105.0, right_align: false, mono: false },
                ColumnDef { title: "Versions", width: 90.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            // Ecosystem CRDs matching Aptakube v1.23.2
            "Application" if self.group == "argoproj.io" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 220.0, right_align: false, mono: false },
                ColumnDef { title: "Project", width: 110.0, right_align: false, mono: false },
                ColumnDef { title: "Sync", width: 105.0, right_align: false, mono: false },
                ColumnDef { title: "Health", width: 110.0, right_align: false, mono: false },
                ColumnDef { title: "Repository", width: 230.0, right_align: false, mono: false },
                ColumnDef { title: "Revision", width: 110.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "Rollout" if self.group == "argoproj.io" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 240.0, right_align: false, mono: false },
                ColumnDef { title: "Strategy", width: 95.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 115.0, right_align: false, mono: false },
                ColumnDef { title: "Ready", width: 80.0, right_align: false, mono: false },
                ColumnDef { title: "Desired", width: 80.0, right_align: false, mono: false },
                ColumnDef { title: "Updated", width: 80.0, right_align: false, mono: false },
                ColumnDef { title: "Available", width: 80.0, right_align: false, mono: false },
                ColumnDef { title: "CPU Usage", width: 160.0, right_align: false, mono: false },
                ColumnDef { title: "Memory Usage", width: 160.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "AnalysisRun" if self.group == "argoproj.io" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 250.0, right_align: false, mono: false },
                ColumnDef { title: "Phase", width: 115.0, right_align: false, mono: false },
                ColumnDef { title: "Metrics", width: 100.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "Kustomization" if self.group == "kustomize.toolkit.fluxcd.io" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 220.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 120.0, right_align: false, mono: false },
                ColumnDef { title: "Source", width: 170.0, right_align: false, mono: false },
                ColumnDef { title: "Revision", width: 170.0, right_align: false, mono: false },
                ColumnDef { title: "Suspended", width: 90.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "HelmRelease" if self.group == "helm.toolkit.fluxcd.io" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 220.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 120.0, right_align: false, mono: false },
                ColumnDef { title: "Chart", width: 180.0, right_align: false, mono: false },
                ColumnDef { title: "Version", width: 110.0, right_align: false, mono: false },
                ColumnDef { title: "Suspended", width: 90.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "GitRepository" | "HelmRepository" if self.group == "source.toolkit.fluxcd.io" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 220.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 115.0, right_align: false, mono: false },
                ColumnDef { title: "URL", width: 280.0, right_align: false, mono: false },
                ColumnDef { title: "Interval", width: 90.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "Certificate" if self.group == "cert-manager.io" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 220.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 105.0, right_align: false, mono: false },
                ColumnDef { title: "DNS Names", width: 240.0, right_align: false, mono: false },
                ColumnDef { title: "Issuer", width: 150.0, right_align: false, mono: false },
                ColumnDef { title: "Expires", width: 120.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "Issuer" | "ClusterIssuer" if self.group == "cert-manager.io" => {
                if self.namespaced {
                    vec![
                        ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                        ColumnDef { title: "Name", width: 250.0, right_align: false, mono: false },
                        ColumnDef { title: "Status", width: 115.0, right_align: false, mono: false },
                        ColumnDef { title: "Type", width: 130.0, right_align: false, mono: false },
                        ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
                    ]
                } else {
                    vec![
                        ColumnDef { title: "Name", width: 280.0, right_align: false, mono: false },
                        ColumnDef { title: "Status", width: 115.0, right_align: false, mono: false },
                        ColumnDef { title: "Type", width: 130.0, right_align: false, mono: false },
                        ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
                    ]
                }
            }
            "ExternalSecret" if self.group == "external-secrets.io" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 220.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 120.0, right_align: false, mono: false },
                ColumnDef { title: "Secret Store", width: 160.0, right_align: false, mono: false },
                ColumnDef { title: "Target Secret", width: 180.0, right_align: false, mono: false },
                ColumnDef { title: "Refresh Interval", width: 110.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "Gateway" if self.group == "gateway.networking.k8s.io" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 220.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 110.0, right_align: false, mono: false },
                ColumnDef { title: "Gateway Class", width: 135.0, right_align: false, mono: false },
                ColumnDef { title: "Listeners", width: 95.0, right_align: false, mono: false },
                ColumnDef { title: "Addresses", width: 180.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "HTTPRoute" | "GRPCRoute" | "TLSRoute" | "TCPRoute" if self.group == "gateway.networking.k8s.io" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 220.0, right_align: false, mono: false },
                ColumnDef { title: "Hostnames", width: 240.0, right_align: false, mono: false },
                ColumnDef { title: "Gateways", width: 170.0, right_align: false, mono: false },
                ColumnDef { title: "Rules", width: 75.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "NodePool" if self.group == "karpenter.sh" => vec![
                ColumnDef { title: "Name", width: 220.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 105.0, right_align: false, mono: false },
                ColumnDef { title: "Node Class", width: 170.0, right_align: false, mono: false },
                ColumnDef { title: "CPU / Mem", width: 150.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "NodeClaim" if self.group == "karpenter.sh" => vec![
                ColumnDef { title: "Name", width: 230.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 105.0, right_align: false, mono: false },
                ColumnDef { title: "Instance", width: 140.0, right_align: false, mono: false },
                ColumnDef { title: "Capacity", width: 100.0, right_align: false, mono: false },
                ColumnDef { title: "Zone", width: 120.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "ScaledObject" if self.group == "keda.sh" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 220.0, right_align: false, mono: false },
                ColumnDef { title: "Target", width: 180.0, right_align: false, mono: false },
                ColumnDef { title: "Min/Max Pods", width: 105.0, right_align: false, mono: false },
                ColumnDef { title: "Triggers", width: 90.0, right_align: false, mono: false },
                ColumnDef { title: "Status", width: 110.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "VerticalPodAutoscaler" if self.group == "autoscaling.k8s.io" => vec![
                ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Name", width: 220.0, right_align: false, mono: false },
                ColumnDef { title: "Mode", width: 95.0, right_align: false, mono: false },
                ColumnDef { title: "Workload", width: 180.0, right_align: false, mono: false },
                ColumnDef { title: "Recommended CPU", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Recommended Memory", width: 145.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "ValidatingAdmissionPolicy" | "MutatingAdmissionPolicy" => vec![
                ColumnDef { title: "Name", width: 280.0, right_align: false, mono: false },
                ColumnDef { title: "Failure Policy", width: 130.0, right_align: false, mono: false },
                ColumnDef { title: "Rules", width: 80.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            "ValidatingAdmissionPolicyBinding" | "MutatingAdmissionPolicyBinding" => vec![
                ColumnDef { title: "Name", width: 260.0, right_align: false, mono: false },
                ColumnDef { title: "Policy", width: 220.0, right_align: false, mono: false },
                ColumnDef { title: "Actions", width: 150.0, right_align: false, mono: false },
                ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
            ],
            _ => {
                if self.namespaced {
                    vec![
                        ColumnDef { title: "Namespace", width: 130.0, right_align: false, mono: false },
                        ColumnDef { title: "Name", width: 300.0, right_align: false, mono: false },
                        ColumnDef { title: "Status", width: 130.0, right_align: false, mono: false },
                        ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
                    ]
                } else {
                    vec![
                        ColumnDef { title: "Name", width: 380.0, right_align: false, mono: false },
                        ColumnDef { title: "Status", width: 130.0, right_align: false, mono: false },
                        ColumnDef { title: "Age", width: 80.0, right_align: false, mono: false },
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

pub fn resource_aliases(kind: &str) -> &'static [&'static str] {
    match kind {
        "Namespace" => &["ns"],
        "ReplicaSet" => &["rs"],
        "DaemonSet" => &["ds"],
        "StatefulSet" => &["sts"],
        "Release" => &["helm"],
        "Service" => &["svc"],
        "ConfigMap" => &["cm"],
        "HorizontalPodAutoscaler" => &["hpa", "horizontal pod autoscaler"],
        "VerticalPodAutoscaler" => &["vpa", "vertical pod autoscaler"],
        "PersistentVolume" => &["pv"],
        "PersistentVolumeClaim" => &["pvc"],
        "VolumeAttachment" => &["va", "volumeattachment"],
        "CertificateSigningRequest" => &["csr"],
        "CustomResourceDefinition" => &["crd"],
        _ => &[],
    }
}

pub fn builtin_nav_groups() -> Vec<NavGroup> {
    vec![
        NavGroup {
            label: "Cluster",
            icon: "icons/kubernetes.svg",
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
            items: vec![helm_release_spec()],
        },
        NavGroup {
            label: "Networking",
            icon: "icons/network.svg",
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
            items: vec![
                spec("v1/PersistentVolume", "", "v1", "PersistentVolume", "persistentvolumes", "Persistent Volumes", false, None),
                spec("v1/PersistentVolumeClaim", "", "v1", "PersistentVolumeClaim", "persistentvolumeclaims", "Persistent Volume Claims", true, Some("G V")),
                spec("storage.k8s.io/v1/VolumeAttachment", "storage.k8s.io", "v1", "VolumeAttachment", "volumeattachments", "Volume Attachments", false, None),
                spec("storage.k8s.io/v1/CSINode", "storage.k8s.io", "v1", "CSINode", "csinodes", "CSI Nodes", false, None),
                spec("storage.k8s.io/v1/CSIDriver", "storage.k8s.io", "v1", "CSIDriver", "csidrivers", "CSI Drivers", false, None),
                spec("storage.k8s.io/v1/StorageClass", "storage.k8s.io", "v1", "StorageClass", "storageclasses", "Storage Classes", false, None),
                spec("storage.k8s.io/v1/VolumeAttributesClass", "storage.k8s.io", "v1", "VolumeAttributesClass", "volumeattributesclasses", "Volume Attributes Classes", false, None),
            ],
        },
        NavGroup {
            label: "Access Control",
            icon: "icons/shield.svg",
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
            items: vec![
                spec("apiextensions.k8s.io/v1/CustomResourceDefinition", "apiextensions.k8s.io", "v1", "CustomResourceDefinition", "customresourcedefinitions", "CRDs", false, None),
                spec("scheduling.k8s.io/v1/PriorityClass", "scheduling.k8s.io", "v1", "PriorityClass", "priorityclasses", "Priority Classes", false, None),
                spec("node.k8s.io/v1/RuntimeClass", "node.k8s.io", "v1", "RuntimeClass", "runtimeclasses", "Runtime Classes", false, None),
                spec("admissionregistration.k8s.io/v1/MutatingWebhookConfiguration", "admissionregistration.k8s.io", "v1", "MutatingWebhookConfiguration", "mutatingwebhookconfigurations", "Mutating Webhooks", false, None),
                spec("admissionregistration.k8s.io/v1/ValidatingWebhookConfiguration", "admissionregistration.k8s.io", "v1", "ValidatingWebhookConfiguration", "validatingwebhookconfigurations", "Validating Webhooks", false, None),
                spec("admissionregistration.k8s.io/v1alpha1/MutatingAdmissionPolicy", "admissionregistration.k8s.io", "v1alpha1", "MutatingAdmissionPolicy", "mutatingadmissionpolicies", "Mutating Admission Policies", false, None),
                spec("admissionregistration.k8s.io/v1alpha1/MutatingAdmissionPolicyBinding", "admissionregistration.k8s.io", "v1alpha1", "MutatingAdmissionPolicyBinding", "mutatingadmissionpolicybindings", "Mutating Admission Policy Bindings", false, None),
                spec("admissionregistration.k8s.io/v1/ValidatingAdmissionPolicy", "admissionregistration.k8s.io", "v1", "ValidatingAdmissionPolicy", "validatingadmissionpolicies", "Validating Admission Policies", false, None),
                spec("admissionregistration.k8s.io/v1/ValidatingAdmissionPolicyBinding", "admissionregistration.k8s.io", "v1", "ValidatingAdmissionPolicyBinding", "validatingadmissionpolicybindings", "Validating Admission Policy Bindings", false, None),
            ],
        },
    ]
}

/// Build navigation groups matching Aptakube's `eE`, dynamically inserting GitOps, Gateway API, and VPA items
/// when the corresponding CRDs exist in the active cluster(s).
pub fn nav_groups_with_crds(crds: &[CrdSpec]) -> Vec<NavGroup> {
    let find_crd = |group: &str, kind: &str, title: &str| -> Option<ResourceSpec> {
        crds.iter()
            .find(|c| c.group == group && c.kind == kind)
            .map(|c| {
                let mut s = c.to_resource_spec();
                s.title = title.to_string();
                s
            })
    };

    let mut groups = builtin_nav_groups();

    // Insert GitOps group right after Cluster (index 1) if any ArgoCD/Flux CRDs are installed
    let gitops_candidates = [
        ("argoproj.io", "Application", "Applications"),
        ("argoproj.io", "Rollout", "Rollouts"),
        ("kustomize.toolkit.fluxcd.io", "Kustomization", "Kustomizations"),
        ("helm.toolkit.fluxcd.io", "HelmRelease", "Helm Releases"),
        ("source.toolkit.fluxcd.io", "GitRepository", "Git Repositories"),
        ("source.toolkit.fluxcd.io", "HelmRepository", "Helm Repositories"),
    ];
    let gitops_items: Vec<ResourceSpec> = gitops_candidates
        .iter()
        .filter_map(|(g, k, t)| find_crd(g, k, t))
        .collect();
    if !gitops_items.is_empty() {
        groups.insert(
            1,
            NavGroup {
                label: "GitOps",
                icon: "icons/git-branch.svg",
                items: gitops_items,
            },
        );
    }

    // Inject Gateway API routes & Gateways into Networking when present
    if let Some(net) = groups.iter_mut().find(|g| g.label == "Networking") {
        let mut insert_pos = 1; // right after Services
        for (kind, title) in [
            ("HTTPRoute", "HTTP Routes"),
            ("TCPRoute", "TCP Routes"),
            ("TLSRoute", "TLS Routes"),
            ("GRPCRoute", "GRPC Routes"),
        ] {
            if let Some(s) = find_crd("gateway.networking.k8s.io", kind, title) {
                net.items.insert(insert_pos, s);
                insert_pos += 1;
            }
        }
        if let Some(gw) = find_crd("gateway.networking.k8s.io", "Gateway", "Gateways") {
            let pos = net.items.len().saturating_sub(2);
            net.items.insert(pos, gw);
        }
    }

    // Inject VPA into Configuration right after HPA when present
    if let Some(cfg) = groups.iter_mut().find(|g| g.label == "Configuration") {
        if let Some(vpa) = find_crd("autoscaling.k8s.io", "VerticalPodAutoscaler", "VPA") {
            let pos = cfg
                .items
                .iter()
                .position(|i| i.kind == "HorizontalPodAutoscaler")
                .map(|p| p + 1)
                .unwrap_or(2);
            cfg.items.insert(pos, vpa);
        }
    }

    groups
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
    pub default_values: Value,
}

pub fn format_helm_status(raw: &str) -> String {
    let mut chars = raw.chars();
    match chars.next() {
        None => "Unknown".to_string(),
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

/// Deep-merge two JSON objects (overlay wins on key conflicts), matching Aptakube's `L(chart.values, config)`.
pub fn deep_merge_json(base: &Value, overlay: &Value) -> Value {
    match (base, overlay) {
        (Value::Object(b), Value::Object(o)) => {
            let mut merged = b.clone();
            for (k, v) in o {
                if k == "__proto__" {
                    continue;
                }
                if let Some(existing) = merged.get(k) {
                    merged.insert(k.clone(), deep_merge_json(existing, v));
                } else {
                    merged.insert(k.clone(), v.clone());
                }
            }
            Value::Object(merged)
        }
        (_, Value::Null) => base.clone(),
        _ => overlay.clone(),
    }
}

pub fn decode_helm_release_secret(raw: &Value) -> Option<HelmReleaseInfo> {
    let labels = raw.pointer("/metadata/labels")?;
    if labels.get("owner").and_then(|v| v.as_str()) != Some("helm") {
        return None;
    }
    let b64_outer = raw.pointer("/data/release")?.as_str()?;
    let decoded_outer = BASE64.decode(b64_outer.trim()).ok()?;
    // Helm v3 double-base64 encodes gzipped JSON (handle single-b64 or plain JSON too)
    let decoded_inner = if decoded_outer.starts_with(&[0x1f, 0x8b]) || decoded_outer.starts_with(b"{") {
        decoded_outer
    } else {
        let inner_str = std::str::from_utf8(&decoded_outer).ok()?;
        BASE64.decode(inner_str.trim()).ok()?
    };
    let json_str = if decoded_inner.starts_with(&[0x1f, 0x8b]) {
        let mut decoder = GzDecoder::new(&decoded_inner[..]);
        let mut s = String::new();
        decoder.read_to_string(&mut s).ok()?;
        s
    } else {
        String::from_utf8(decoded_inner).ok()?
    };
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
    let default_values = release
        .pointer("/chart/values")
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
        default_values,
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
    pub node_ds_pods_count: Option<usize>,
    pub raw: Value,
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
        let owner_refs: Vec<OwnerRefInfo> = meta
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
                let pod_ip = raw
                    .pointer("/status/podIP")
                    .and_then(|v| v.as_str())
                    .unwrap_or("-")
                    .to_string();
                let controller = owner_refs
                    .first()
                    .map(|o| o.kind.clone())
                    .unwrap_or_else(|| "-".to_string());
                let (last_restart, last_restart_reason) = pod_last_restart_info(&raw);
                let ready_count = containers.iter().filter(|c| c.ready).count();
                vec![
                    ns_str,
                    name.clone(),
                    format!("{ready_count}/{}", containers.len()),
                    status_text.clone(),
                    "-".to_string(),
                    "-".to_string(),
                    restarts.to_string(),
                    last_restart,
                    last_restart_reason,
                    node,
                    controller,
                    pod_ip,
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
                let (cr, cl, mr, ml) = sum_template_resources(&raw, desired.max(0) as u64);
                cpu_req_m = cr;
                cpu_lim_m = cl;
                mem_req_bytes = mr;
                mem_lim_bytes = ml;
                vec![
                    ns_str,
                    name.clone(),
                    format!("{ready}/{desired}"),
                    desired.to_string(),
                    updated.to_string(),
                    avail.to_string(),
                    "-".to_string(),
                    "-".to_string(),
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
                let (cr, cl, mr, ml) = sum_template_resources(&raw, desired.max(0) as u64);
                cpu_req_m = cr;
                cpu_lim_m = cl;
                mem_req_bytes = mr;
                mem_lim_bytes = ml;
                vec![
                    ns_str,
                    name.clone(),
                    updated.to_string(),
                    format!("{ready}/{desired}"),
                    desired.to_string(),
                    avail.to_string(),
                    "-".to_string(),
                    "-".to_string(),
                    age,
                ]
            }
            "ReplicaSet" => {
                let desired = raw.pointer("/spec/replicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let ready = raw.pointer("/status/readyReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let avail = raw.pointer("/status/availableReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                severity = workload_severity(ready, desired);
                status_text = if desired == 0 { "Inactive" } else if ready >= desired { "Healthy" } else { "Progressing" }.to_string();
                let (cr, cl, mr, ml) = sum_template_resources(&raw, desired.max(0) as u64);
                cpu_req_m = cr;
                cpu_lim_m = cl;
                mem_req_bytes = mr;
                mem_lim_bytes = ml;
                vec![
                    ns_str,
                    name.clone(),
                    format!("{ready}/{desired}"),
                    avail.to_string(),
                    "-".to_string(),
                    "-".to_string(),
                    age,
                ]
            }
            "DaemonSet" => {
                let desired = raw.pointer("/status/desiredNumberScheduled").and_then(|v| v.as_i64()).unwrap_or(0);
                let current = raw.pointer("/status/currentNumberScheduled").and_then(|v| v.as_i64()).unwrap_or(0);
                let ready = raw.pointer("/status/numberReady").and_then(|v| v.as_i64()).unwrap_or(0);
                let updated = raw.pointer("/status/updatedNumberScheduled").and_then(|v| v.as_i64()).unwrap_or(0);
                let avail = raw.pointer("/status/numberAvailable").and_then(|v| v.as_i64()).unwrap_or(0);
                let node_sel = raw
                    .pointer("/spec/template/spec/nodeSelector")
                    .and_then(|v| v.as_object())
                    .map(|m| m.iter().map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or(""))).collect::<Vec<_>>().join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".to_string());
                severity = workload_severity(ready, desired);
                status_text = if ready >= desired { "Healthy" } else { "Progressing" }.to_string();
                let (cr, cl, mr, ml) = sum_template_resources(&raw, desired.max(0) as u64);
                cpu_req_m = cr;
                cpu_lim_m = cl;
                mem_req_bytes = mr;
                mem_lim_bytes = ml;
                vec![
                    ns_str,
                    name.clone(),
                    current.to_string(),
                    format!("{ready}/{desired}"),
                    desired.to_string(),
                    updated.to_string(),
                    avail.to_string(),
                    "-".to_string(),
                    "-".to_string(),
                    node_sel,
                    age,
                ]
            }
            "Job" => {
                let desired = raw.pointer("/spec/completions").and_then(|v| v.as_i64()).unwrap_or(1);
                let succeeded = raw.pointer("/status/succeeded").and_then(|v| v.as_i64()).unwrap_or(0);
                let failed = raw.pointer("/status/failed").and_then(|v| v.as_i64()).unwrap_or(0);
                let backoff = raw.pointer("/spec/backoffLimit").and_then(|v| v.as_i64()).unwrap_or(6);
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
                let owner = owner_refs
                    .first()
                    .map(|o| format!("{}: {}", o.kind, o.name))
                    .unwrap_or_else(|| "-".to_string());
                vec![
                    ns_str,
                    name.clone(),
                    status_text.clone(),
                    format!("{succeeded}/{desired}"),
                    format!("{failed}/{backoff}"),
                    duration,
                    owner,
                    age,
                ]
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
                vec![
                    ns_str,
                    name.clone(),
                    sched,
                    active.to_string(),
                    last_sched,
                    if suspend { "Yes" } else { "No" }.to_string(),
                    age,
                ]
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
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".to_string());
                let ext_ip = raw
                    .pointer("/status/loadBalancer/ingress")
                    .and_then(|v| v.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|i| i.get("ip").or_else(|| i.get("hostname")))
                    .and_then(|v| v.as_str())
                    .or_else(|| {
                        raw.pointer("/spec/externalIPs")
                            .and_then(|v| v.as_array())
                            .and_then(|a| a.first())
                            .and_then(|v| v.as_str())
                    })
                    .or_else(|| raw.pointer("/spec/externalName").and_then(|v| v.as_str()))
                    .unwrap_or("-")
                    .to_string();
                let selector = raw
                    .pointer("/spec/selector")
                    .and_then(|v| v.as_object())
                    .map(|m| m.iter().map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or(""))).collect::<Vec<_>>().join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".to_string());
                let is_pending_lb = svc_type == "LoadBalancer" && ext_ip == "-";
                status_text = if is_pending_lb { "Pending".to_string() } else { "Active".to_string() };
                severity = if is_pending_lb { StatusSeverity::Warning } else { StatusSeverity::Healthy };
                vec![ns_str, name.clone(), status_text.clone(), svc_type, cluster_ip, ext_ip, ports, selector, age]
            }
            "Ingress" => {
                let class = raw
                    .pointer("/spec/ingressClassName")
                    .and_then(|v| v.as_str())
                    .or_else(|| annotations.get("kubernetes.io/ingress.class").map(|s| s.as_str()))
                    .unwrap_or("-")
                    .to_string();
                let rules = raw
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
                let lbs = raw
                    .pointer("/status/loadBalancer/ingress")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|i| i.get("ip").or_else(|| i.get("hostname")).and_then(|v| v.as_str()))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".to_string());
                let has_tls = raw.pointer("/spec/tls").and_then(|v| v.as_array()).map(|a| !a.is_empty()).unwrap_or(false);
                let ports = if has_tls { "80, 443".to_string() } else { "80".to_string() };
                status_text = if lbs == "-" { "Pending".to_string() } else { "Active".to_string() };
                severity = if lbs == "-" { StatusSeverity::Warning } else { StatusSeverity::Healthy };
                vec![ns_str, name.clone(), status_text.clone(), rules, class, lbs, ports, age]
            }
            "ConfigMap" => {
                let mut key_list: Vec<String> = Vec::new();
                if let Some(m) = raw.get("data").and_then(|v| v.as_object()) {
                    key_list.extend(m.keys().cloned());
                }
                if let Some(m) = raw.get("binaryData").and_then(|v| v.as_object()) {
                    key_list.extend(m.keys().cloned());
                }
                let count = key_list.len();
                let keys_str = if key_list.is_empty() { "-".to_string() } else { key_list.join(", ") };
                status_text = format!("{count} keys");
                severity = StatusSeverity::Neutral;
                vec![ns_str, name.clone(), count.to_string(), keys_str, age]
            }
            "Secret" => {
                let stype = raw.get("type").and_then(|v| v.as_str()).unwrap_or("Opaque").to_string();
                let key_list: Vec<String> = raw
                    .get("data")
                    .and_then(|v| v.as_object())
                    .map(|m| m.keys().cloned().collect())
                    .unwrap_or_default();
                let count = key_list.len();
                let keys_str = if key_list.is_empty() { "-".to_string() } else { key_list.join(", ") };
                status_text = stype.clone();
                severity = StatusSeverity::Neutral;
                vec![ns_str, name.clone(), stype, count.to_string(), keys_str, age]
            }
            "ServiceAccount" => {
                status_text = "Active".to_string();
                severity = StatusSeverity::Neutral;
                vec![ns_str, name.clone(), age]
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
                let os_img = raw
                    .pointer("/status/nodeInfo/osImage")
                    .and_then(|v| v.as_str())
                    .unwrap_or("-")
                    .to_string();
                let kernel = raw
                    .pointer("/status/nodeInfo/kernelVersion")
                    .and_then(|v| v.as_str())
                    .unwrap_or("-")
                    .to_string();
                let runtime = raw
                    .pointer("/status/nodeInfo/containerRuntimeVersion")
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
                    os_img,
                    kernel,
                    runtime,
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
                vec![ns_str, format!("{obj_kind}/{obj_name}"), reason, msg, etype, count.to_string(), ev_time]
            }
            "PersistentVolumeClaim" => {
                let phase = raw.pointer("/status/phase").and_then(|v| v.as_str()).unwrap_or("Pending").to_string();
                status_text = phase.clone();
                severity = match phase.as_str() {
                    "Bound" => StatusSeverity::Healthy,
                    "Pending" => StatusSeverity::Warning,
                    _ => StatusSeverity::Error,
                };
                let cap = raw
                    .pointer("/status/capacity/storage")
                    .or_else(|| raw.pointer("/spec/resources/requests/storage"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("-")
                    .to_string();
                let vol = raw.pointer("/spec/volumeName").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let modes = raw
                    .pointer("/spec/accessModes")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".to_string());
                let vmode = raw.pointer("/spec/volumeMode").and_then(|v| v.as_str()).unwrap_or("Filesystem").to_string();
                let sc = raw.pointer("/spec/storageClassName").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                vec![ns_str, name.clone(), cap, phase, vol, modes, vmode, sc, age]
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
                let pv_type = raw
                    .pointer("/spec")
                    .and_then(|v| v.as_object())
                    .and_then(|m| {
                        ["csi", "nfs", "hostPath", "local", "awsElasticBlockStore", "gcePersistentDisk", "azureDisk"]
                            .into_iter()
                            .find(|k| m.contains_key(*k))
                    })
                    .unwrap_or("-")
                    .to_string();
                let modes = raw
                    .pointer("/spec/accessModes")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".to_string());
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
                let reclaim = raw.pointer("/spec/persistentVolumeReclaimPolicy").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let vmode = raw.pointer("/spec/volumeMode").and_then(|v| v.as_str()).unwrap_or("Filesystem").to_string();
                let sc = raw.pointer("/spec/storageClassName").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let reason = raw.pointer("/status/reason").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                vec![name.clone(), cap, pv_type, phase, modes, claim, reclaim, vmode, sc, reason, age]
            }
            "VolumeAttachment" => {
                let attached = raw.pointer("/status/attached").and_then(|v| v.as_bool()).unwrap_or(false);
                status_text = if attached { "Attached".to_string() } else { "Detached".to_string() };
                severity = if attached { StatusSeverity::Healthy } else { StatusSeverity::Warning };
                let attacher = raw.pointer("/spec/attacher").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let pv_name = raw.pointer("/spec/source/persistentVolumeName").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let node_name = raw.pointer("/spec/nodeName").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                vec![name.clone(), status_text.clone(), attacher, pv_name, node_name, age]
            }
            "HorizontalPodAutoscaler" => {
                let ref_kind = raw.pointer("/spec/scaleTargetRef/kind").and_then(|v| v.as_str()).unwrap_or("");
                let ref_name = raw.pointer("/spec/scaleTargetRef/name").and_then(|v| v.as_str()).unwrap_or("");
                let min_r = raw.pointer("/spec/minReplicas").and_then(|v| v.as_i64()).unwrap_or(1);
                let max_r = raw.pointer("/spec/maxReplicas").and_then(|v| v.as_i64()).unwrap_or(1);
                let cur_r = raw.pointer("/status/currentReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let des_r = raw.pointer("/status/desiredReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let last_scale = raw
                    .pointer("/status/lastScaleTime")
                    .and_then(|v| v.as_str())
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|dt| format_age(dt.with_timezone(&Utc)))
                    .unwrap_or_else(|| "-".to_string());
                status_text = "Active".to_string();
                severity = StatusSeverity::Healthy;
                vec![
                    ns_str,
                    name.clone(),
                    status_text.clone(),
                    cur_r.to_string(),
                    des_r.to_string(),
                    format!("{min_r}/{max_r}"),
                    format!("{ref_kind}/{ref_name}"),
                    last_scale,
                    age,
                ]
            }
            "PodDisruptionBudget" => {
                let policy = if let Some(v) = raw.pointer("/spec/minAvailable") {
                    let s = v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
                    format!("min: {s}")
                } else if let Some(v) = raw.pointer("/spec/maxUnavailable") {
                    let s = v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
                    format!("max: {s}")
                } else {
                    "-".to_string()
                };
                let allowed = raw.pointer("/status/disruptionsAllowed").and_then(|v| v.as_i64()).unwrap_or(0);
                let cur_h = raw.pointer("/status/currentHealthy").and_then(|v| v.as_i64()).unwrap_or(0);
                let des_h = raw.pointer("/status/desiredHealthy").and_then(|v| v.as_i64()).unwrap_or(0);
                let sel = raw
                    .pointer("/spec/selector/matchLabels")
                    .and_then(|v| v.as_object())
                    .map(|m| m.iter().map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or(""))).collect::<Vec<_>>().join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".to_string());
                status_text = if cur_h >= des_h { "Healthy".into() } else { "Disrupted".into() };
                severity = if cur_h >= des_h { StatusSeverity::Healthy } else { StatusSeverity::Warning };
                vec![
                    ns_str,
                    name.clone(),
                    status_text.clone(),
                    policy,
                    format!("{cur_h}/{des_h}"),
                    allowed.to_string(),
                    sel,
                    age,
                ]
            }
            "NetworkPolicy" => {
                let sel = raw
                    .pointer("/spec/podSelector/matchLabels")
                    .and_then(|v| v.as_object())
                    .map(|m| m.iter().map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or(""))).collect::<Vec<_>>().join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "<all>".to_string());
                let types = raw
                    .pointer("/spec/policyTypes")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".to_string());
                let ing = raw.pointer("/spec/ingress").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
                let eg = raw.pointer("/spec/egress").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
                status_text = types.clone();
                severity = StatusSeverity::Neutral;
                vec![ns_str, name.clone(), sel, types, ing.to_string(), eg.to_string(), age]
            }
            "EndpointSlice" => {
                let ips: Vec<String> = raw
                    .get("endpoints")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|e| e.get("addresses").and_then(|a| a.as_array()))
                            .flatten()
                            .filter_map(|x| x.as_str().map(String::from))
                            .take(4)
                            .collect()
                    })
                    .unwrap_or_default();
                let ports: Vec<String> = raw
                    .get("ports")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|p| {
                                let port = p.get("port")?.as_i64()?;
                                let proto = p.get("protocol").and_then(|v| v.as_str()).unwrap_or("TCP");
                                Some(format!("{port}/{proto}"))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                status_text = format!("{} endpoints", ips.len());
                severity = StatusSeverity::Neutral;
                vec![
                    ns_str,
                    name.clone(),
                    if ips.is_empty() { "-".into() } else { ips.join(", ") },
                    if ports.is_empty() { "-".into() } else { ports.join(", ") },
                    age,
                ]
            }
            "PriorityClass" => {
                let val = raw.get("value").and_then(|v| v.as_i64()).map(|n| n.to_string()).unwrap_or_else(|| "-".into());
                let gdef = if raw.get("globalDefault").and_then(|v| v.as_bool()).unwrap_or(false) { "Yes" } else { "No" };
                let preempt = raw.get("preemptionPolicy").and_then(|v| v.as_str()).unwrap_or("PreemptLowerPriority").to_string();
                let desc = raw.get("description").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).unwrap_or("-").to_string();
                status_text = val.clone();
                severity = StatusSeverity::Neutral;
                vec![name.clone(), desc, preempt, gdef.to_string(), val, age]
            }
            "ResourceQuota" => {
                let hard = raw.pointer("/status/hard").or_else(|| raw.pointer("/spec/hard")).and_then(|v| v.as_object());
                let used = raw.pointer("/status/used").and_then(|v| v.as_object());
                let summary = hard
                    .map(|m| {
                        m.iter()
                            .take(3)
                            .map(|(k, hv)| {
                                let hs = hv.as_str().map(String::from).unwrap_or_else(|| hv.to_string());
                                let us = used
                                    .and_then(|u| u.get(k))
                                    .map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))
                                    .unwrap_or_else(|| "0".into());
                                format!("{k}: {us}/{hs}")
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".into());
                status_text = "Active".into();
                severity = StatusSeverity::Healthy;
                vec![ns_str, name.clone(), status_text.clone(), summary, age]
            }
            "StorageClass" => {
                let prov = raw.get("provisioner").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let reclaim = raw.get("reclaimPolicy").and_then(|v| v.as_str()).unwrap_or("Delete").to_string();
                let binding = raw.get("volumeBindingMode").and_then(|v| v.as_str()).unwrap_or("Immediate").to_string();
                let expand = if raw.get("allowVolumeExpansion").and_then(|v| v.as_bool()).unwrap_or(false) { "Yes" } else { "No" };
                status_text = prov.clone();
                severity = StatusSeverity::Neutral;
                vec![name.clone(), prov, reclaim, binding, expand.to_string(), age]
            }
            "CustomResourceDefinition" => {
                let kind = raw.pointer("/spec/names/kind").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let scope = raw.pointer("/spec/scope").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let versions = raw
                    .pointer("/spec/versions")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.get("name").and_then(|s| s.as_str())).collect::<Vec<_>>().join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".to_string());
                let (st, sev) = generic_condition_status(&raw);
                status_text = st;
                severity = sev;
                vec![name.clone(), kind, status_text.clone(), scope, versions, age]
            }
            "Application" if spec.group == "argoproj.io" => {
                let project = raw.pointer("/spec/project").and_then(|v| v.as_str()).unwrap_or("default").to_string();
                let sync_st = raw.pointer("/status/sync/status").and_then(|v| v.as_str()).unwrap_or("Unknown").to_string();
                let health_st = raw.pointer("/status/health/status").and_then(|v| v.as_str()).unwrap_or("Unknown").to_string();
                let repo = raw
                    .pointer("/spec/source/repoURL")
                    .or_else(|| raw.pointer("/spec/sources/0/repoURL"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("-")
                    .to_string();
                let rev = raw
                    .pointer("/spec/source/targetRevision")
                    .or_else(|| raw.pointer("/spec/sources/0/targetRevision"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("HEAD")
                    .to_string();
                status_text = format!("{sync_st} · {health_st}");
                severity = match (sync_st.as_str(), health_st.as_str()) {
                    (_, "Degraded" | "Missing") => StatusSeverity::Error,
                    (_, "Progressing") => StatusSeverity::Progressing,
                    ("Synced", "Healthy") => StatusSeverity::Healthy,
                    ("OutOfSync", _) => StatusSeverity::Warning,
                    _ => StatusSeverity::Neutral,
                };
                vec![ns_str, name.clone(), project, sync_st, health_st, repo, rev, age]
            }
            "Rollout" if spec.group == "argoproj.io" => {
                let strat = if raw.pointer("/spec/strategy/canary").is_some() {
                    "Canary"
                } else if raw.pointer("/spec/strategy/blueGreen").is_some() {
                    "BlueGreen"
                } else {
                    "-"
                }
                .to_string();
                let desired = raw.pointer("/spec/replicas").and_then(|v| v.as_i64()).unwrap_or(1);
                let ready = raw.pointer("/status/readyReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let updated = raw.pointer("/status/updatedReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let avail = raw.pointer("/status/availableReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let phase = raw.pointer("/status/phase").and_then(|v| v.as_str()).unwrap_or("Unknown").to_string();
                status_text = phase.clone();
                severity = match phase.as_str() {
                    "Healthy" => StatusSeverity::Healthy,
                    "Progressing" => StatusSeverity::Progressing,
                    "Paused" => StatusSeverity::Warning,
                    "Degraded" => StatusSeverity::Error,
                    _ => StatusSeverity::Neutral,
                };
                let (cr, cl, mr, ml) = sum_template_resources(&raw, desired.max(0) as u64);
                cpu_req_m = cr;
                cpu_lim_m = cl;
                mem_req_bytes = mr;
                mem_lim_bytes = ml;
                vec![
                    ns_str,
                    name.clone(),
                    strat,
                    phase,
                    format!("{ready}/{desired}"),
                    desired.to_string(),
                    updated.to_string(),
                    avail.to_string(),
                    "-".to_string(),
                    "-".to_string(),
                    age,
                ]
            }
            "AnalysisRun" if spec.group == "argoproj.io" => {
                let phase = raw.pointer("/status/phase").and_then(|v| v.as_str()).unwrap_or("Pending").to_string();
                let metric_cnt = raw.pointer("/status/metricResults").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
                status_text = phase.clone();
                severity = match phase.as_str() {
                    "Successful" => StatusSeverity::Healthy,
                    "Running" | "Pending" => StatusSeverity::Progressing,
                    "Failed" | "Error" => StatusSeverity::Error,
                    _ => StatusSeverity::Warning,
                };
                vec![ns_str, name.clone(), phase, metric_cnt.to_string(), age]
            }
            "Kustomization" if spec.group == "kustomize.toolkit.fluxcd.io" => {
                let (st, sev) = generic_condition_status(&raw);
                let suspended = raw.pointer("/spec/suspend").and_then(|v| v.as_bool()).unwrap_or(false);
                let src_name = raw.pointer("/spec/sourceRef/name").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let rev = raw.pointer("/status/lastAppliedRevision").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                status_text = if suspended { "Suspended".to_string() } else { st.clone() };
                severity = if suspended { StatusSeverity::Warning } else { sev };
                vec![ns_str, name.clone(), status_text.clone(), src_name, rev, if suspended { "Yes".into() } else { "No".into() }, age]
            }
            "HelmRelease" if spec.group == "helm.toolkit.fluxcd.io" => {
                let (st, sev) = generic_condition_status(&raw);
                let suspended = raw.pointer("/spec/suspend").and_then(|v| v.as_bool()).unwrap_or(false);
                let chart = raw.pointer("/spec/chart/spec/chart").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let ver = raw
                    .pointer("/status/lastAppliedRevision")
                    .or_else(|| raw.pointer("/spec/chart/spec/version"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("-")
                    .to_string();
                status_text = if suspended { "Suspended".to_string() } else { st.clone() };
                severity = if suspended { StatusSeverity::Warning } else { sev };
                vec![ns_str, name.clone(), status_text.clone(), chart, ver, if suspended { "Yes".into() } else { "No".into() }, age]
            }
            "GitRepository" | "HelmRepository" if spec.group == "source.toolkit.fluxcd.io" => {
                let (st, sev) = generic_condition_status(&raw);
                let url = raw.pointer("/spec/url").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let interval = raw.pointer("/spec/interval").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                status_text = st;
                severity = sev;
                vec![ns_str, name.clone(), status_text.clone(), url, interval, age]
            }
            "Certificate" if spec.group == "cert-manager.io" => {
                let (st, sev) = generic_condition_status(&raw);
                let dns = raw
                    .pointer("/spec/dnsNames")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".to_string());
                let issuer = raw.pointer("/spec/issuerRef/name").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let expires = raw
                    .pointer("/status/notAfter")
                    .and_then(|v| v.as_str())
                    .map(|s| s.split('T').next().unwrap_or(s).to_string())
                    .unwrap_or_else(|| "-".to_string());
                status_text = st;
                severity = sev;
                vec![ns_str, name.clone(), status_text.clone(), dns, issuer, expires, age]
            }
            "Issuer" | "ClusterIssuer" if spec.group == "cert-manager.io" => {
                let (st, sev) = generic_condition_status(&raw);
                let itype = raw
                    .pointer("/spec")
                    .and_then(|v| v.as_object())
                    .and_then(|m| m.keys().next())
                    .cloned()
                    .unwrap_or_else(|| "-".to_string());
                status_text = st;
                severity = sev;
                if spec.namespaced {
                    vec![ns_str, name.clone(), status_text.clone(), itype, age]
                } else {
                    vec![name.clone(), status_text.clone(), itype, age]
                }
            }
            "ExternalSecret" if spec.group == "external-secrets.io" => {
                let (st, sev) = generic_condition_status(&raw);
                let store = raw.pointer("/spec/secretStoreRef/name").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let target = raw
                    .pointer("/spec/target/name")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&name)
                    .to_string();
                let refresh = raw.pointer("/spec/refreshInterval").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                status_text = st;
                severity = sev;
                vec![ns_str, name.clone(), status_text.clone(), store, target, refresh, age]
            }
            "Gateway" if spec.group == "gateway.networking.k8s.io" => {
                let (st, sev) = generic_condition_status(&raw);
                let class_name = raw.pointer("/spec/gatewayClassName").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let addrs = raw
                    .pointer("/status/addresses")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|a| a.get("value").and_then(|v| v.as_str())).collect::<Vec<_>>().join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".to_string());
                let listeners = raw.pointer("/spec/listeners").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
                status_text = st;
                severity = sev;
                vec![ns_str, name.clone(), status_text.clone(), class_name, listeners.to_string(), addrs, age]
            }
            "HTTPRoute" | "GRPCRoute" | "TLSRoute" | "TCPRoute" if spec.group == "gateway.networking.k8s.io" => {
                let hosts = raw
                    .pointer("/spec/hostnames")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "*".to_string());
                let parents = raw
                    .pointer("/spec/parentRefs")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|p| p.get("name").and_then(|v| v.as_str())).collect::<Vec<_>>().join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".to_string());
                let rules = raw.pointer("/spec/rules").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
                status_text = "Active".to_string();
                severity = StatusSeverity::Healthy;
                vec![ns_str, name.clone(), hosts, parents, rules.to_string(), age]
            }
            "NodePool" if spec.group == "karpenter.sh" => {
                let (st, sev) = generic_condition_status(&raw);
                let nc = raw.pointer("/spec/template/spec/nodeClassRef/name").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let cpu = raw.pointer("/status/resources/cpu").and_then(|v| v.as_str()).unwrap_or("-");
                let mem = raw.pointer("/status/resources/memory").and_then(|v| v.as_str()).unwrap_or("-");
                status_text = st;
                severity = sev;
                vec![name.clone(), status_text.clone(), nc, format!("{cpu} / {mem}"), age]
            }
            "NodeClaim" if spec.group == "karpenter.sh" => {
                let (st, sev) = generic_condition_status(&raw);
                let itype = labels.get("node.kubernetes.io/instance-type").cloned().unwrap_or_else(|| "-".to_string());
                let zone = labels.get("topology.kubernetes.io/zone").cloned().unwrap_or_else(|| "-".to_string());
                let cap = labels.get("karpenter.sh/capacity-type").cloned().unwrap_or_else(|| "-".to_string());
                status_text = st;
                severity = sev;
                vec![name.clone(), status_text.clone(), itype, cap, zone, age]
            }
            "ScaledObject" if spec.group == "keda.sh" => {
                let (st, sev) = generic_condition_status(&raw);
                let target = raw.pointer("/spec/scaleTargetRef/name").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let min_r = raw.pointer("/spec/minReplicaCount").and_then(|v| v.as_i64()).unwrap_or(0);
                let max_r = raw.pointer("/spec/maxReplicaCount").and_then(|v| v.as_i64()).unwrap_or(100);
                let triggers = raw.pointer("/spec/triggers").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
                status_text = st;
                severity = sev;
                vec![ns_str, name.clone(), target, format!("{min_r}/{max_r}"), triggers.to_string(), status_text.clone(), age]
            }
            "VerticalPodAutoscaler" if spec.group == "autoscaling.k8s.io" => {
                let tkind = raw.pointer("/spec/targetRef/kind").and_then(|v| v.as_str()).unwrap_or("");
                let tname = raw.pointer("/spec/targetRef/name").and_then(|v| v.as_str()).unwrap_or("-");
                let mode = raw.pointer("/spec/updatePolicy/updateMode").and_then(|v| v.as_str()).unwrap_or("Auto").to_string();
                let cpu_rec = raw.pointer("/status/recommendation/containerRecommendations/0/target/cpu").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let mem_rec = raw.pointer("/status/recommendation/containerRecommendations/0/target/memory").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                status_text = mode.clone();
                severity = StatusSeverity::Healthy;
                vec![ns_str, name.clone(), mode, format!("{tkind}/{tname}"), cpu_rec, mem_rec, age]
            }
            "ValidatingAdmissionPolicy" | "MutatingAdmissionPolicy" => {
                let fp = raw.pointer("/spec/failurePolicy").and_then(|v| v.as_str()).unwrap_or("Fail").to_string();
                let rules = raw.pointer("/spec/validations").or_else(|| raw.pointer("/spec/mutations")).and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
                status_text = fp.clone();
                severity = StatusSeverity::Neutral;
                vec![name.clone(), fp, rules.to_string(), age]
            }
            "ValidatingAdmissionPolicyBinding" | "MutatingAdmissionPolicyBinding" => {
                let pol = raw.pointer("/spec/policyName").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let actions = raw
                    .pointer("/spec/validationActions")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".to_string());
                status_text = "Bound".to_string();
                severity = StatusSeverity::Healthy;
                vec![name.clone(), pol, actions, age]
            }
            _ => {
                let (st, sev) = generic_condition_status(&raw);
                status_text = st;
                severity = sev;
                if spec.namespaced {
                    vec![ns_str, name.clone(), status_text.clone(), age]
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
            node_ds_pods_count: None,
            raw,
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
        let status_display = format_helm_status(&info.status);
        let columns = vec![
            info.namespace.clone(),
            info.name.clone(),
            info.version.to_string(),
            chart,
            info.app_version.clone(),
            status_display.clone(),
            age,
        ];
        Self {
            uid,
            context: context.to_string(),
            namespace: Some(info.namespace.clone()),
            name: info.name.clone(),
            api_version: "helm/v1".to_string(),
            kind: "Release".to_string(),
            status_text: status_display,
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
            node_ds_pods_count: None,
            raw,
        }
    }

    pub fn apply_metrics(&mut self, cpu_m: Option<f64>, mem_b: Option<u64>) {
        self.cpu_usage_m = cpu_m;
        self.mem_usage_bytes = mem_b;
        let cpu_s = cpu_m.map(format_cpu).unwrap_or_else(|| "-".to_string());
        let mem_s = mem_b.map(format_bytes).unwrap_or_else(|| "-".to_string());
        match self.kind.as_str() {
            "Pod" | "ReplicaSet" if self.columns.len() >= 6 => {
                self.columns[4] = cpu_s;
                self.columns[5] = mem_s;
            }
            "Deployment" | "StatefulSet" if self.columns.len() >= 8 => {
                self.columns[6] = cpu_s;
                self.columns[7] = mem_s;
            }
            "DaemonSet" if self.columns.len() >= 9 => {
                self.columns[7] = cpu_s;
                self.columns[8] = mem_s;
            }
            "Rollout" if self.columns.len() >= 10 => {
                self.columns[8] = cpu_s;
                self.columns[9] = mem_s;
            }
            "Node" if self.columns.len() >= 7 => {
                self.columns[3] = cpu_s;
                self.columns[5] = mem_s;
            }
            _ => {}
        }
    }

    pub fn apply_node_allocation(
        &mut self,
        pods: usize,
        ds_pods: usize,
        cpu_req_m: f64,
        mem_req_bytes: u64,
    ) {
        if self.kind != "Node" || self.columns.len() < 7 {
            return;
        }
        self.node_pods_count = Some(pods);
        self.node_ds_pods_count = Some(ds_pods);
        self.cpu_req_m = Some(cpu_req_m);
        self.mem_req_bytes = Some(mem_req_bytes);
        self.columns[2] = pods.to_string();
        let cpu_pct = self
            .cpu_lim_m
            .filter(|&c| c > 0.0)
            .map(|c| format!("{}%", ((cpu_req_m / c) * 100.0).round().min(999.0) as i64))
            .unwrap_or_else(|| "-".to_string());
        let mem_pct = self
            .mem_lim_bytes
            .filter(|&c| c > 0)
            .map(|c| format!("{}%", ((mem_req_bytes as f64 / c as f64) * 100.0).round().min(999.0) as i64))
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
            dots.push(ContainerDot { name, ready, restarts });
        }
    }
    dots
}

fn pod_last_restart_info(raw: &Value) -> (String, String) {
    let mut latest: Option<(DateTime<Utc>, String)> = None;
    if let Some(arr) = raw.pointer("/status/containerStatuses").and_then(|v| v.as_array()) {
        for c in arr {
            if let Some(term) = c.pointer("/lastState/terminated") {
                if let Some(ts) = term.get("finishedAt").and_then(|v| v.as_str()) {
                    if let Ok(dt) = DateTime::parse_from_rfc3339(ts) {
                        let utc = dt.with_timezone(&Utc);
                        let reason = term
                            .get("reason")
                            .and_then(|v| v.as_str())
                            .unwrap_or("-")
                            .to_string();
                        if latest.as_ref().map(|(prev, _)| utc > *prev).unwrap_or(true) {
                            latest = Some((utc, reason));
                        }
                    }
                }
            }
        }
    }
    match latest {
        Some((dt, reason)) => (format_age(dt), reason),
        None => ("-".to_string(), "-".to_string()),
    }
}

fn sum_template_resources(raw: &Value, replicas: u64) -> (Option<f64>, Option<f64>, Option<u64>, Option<u64>) {
    if replicas == 0 {
        return (None, None, None, None);
    }
    let containers = raw.pointer("/spec/template/spec/containers").and_then(|v| v.as_array());
    let (cr, cl, mr, ml) = sum_containers_resources(containers);
    let mult_f = replicas as f64;
    (
        cr.filter(|&v| v > 0.0).map(|v| v * mult_f),
        cl.filter(|&v| v > 0.0).map(|v| v * mult_f),
        mr.filter(|&v| v > 0).map(|v| v.saturating_mul(replicas)),
        ml.filter(|&v| v > 0).map(|v| v.saturating_mul(replicas)),
    )
}

pub fn workload_selector_matches(workload: &ResourceItem, pod: &ResourceItem) -> bool {
    if workload.context != pod.context || workload.namespace != pod.namespace {
        return false;
    }
    let Some(sel) = workload
        .raw
        .pointer("/spec/selector/matchLabels")
        .and_then(|v| v.as_object())
    else {
        return false;
    };
    if sel.is_empty() {
        return false;
    }
    sel.iter()
        .all(|(k, v)| v.as_str().map(|sv| pod.labels.get(k).map(|pv| pv == sv).unwrap_or(false)).unwrap_or(false))
}

fn sum_pod_resources(raw: &Value) -> (Option<f64>, Option<f64>, Option<u64>, Option<u64>) {
    sum_containers_resources(raw.pointer("/spec/containers").and_then(|v| v.as_array()))
}

fn sum_containers_resources(cs: Option<&Vec<Value>>) -> (Option<f64>, Option<f64>, Option<u64>, Option<u64>) {
    let mut cpu_req = 0.0;
    let mut cpu_lim = 0.0;
    let mut mem_req = 0u64;
    let mut mem_lim = 0u64;
    let mut has_cr = false;
    let mut has_cl = false;
    let mut has_mr = false;
    let mut has_ml = false;

    if let Some(cs) = cs {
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
    let s = secs.max(0);
    let mins = s / 60;
    let hours = mins / 60;
    let days = hours / 24;
    if days >= 1 {
        if days >= 100 || hours % 24 == 0 {
            format!("{days}d")
        } else {
            format!("{days}d {}h", hours % 24)
        }
    } else if hours >= 1 {
        if mins % 60 == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h {}m", mins % 60)
        }
    } else if mins >= 1 {
        format!("{mins}m")
    } else {
        format!("{s}s")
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

fn format_rounded_trim(val: f64, decimals: usize) -> String {
    let factor = 10f64.powi(decimals as i32);
    let rounded = (val * factor).round() / factor;
    let s = format!("{:.*}", decimals, rounded);
    if decimals > 0 {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

/// Format CPU millicores matching Aptakube's `vg(e)`:
/// - `< 10,000m` (< 10 cores) -> integer millicores with `"m"` (e.g. `250m`, `1500m`)
/// - `10,000m .. 999,999m` -> cores with up to 1 decimal, no suffix (e.g. `16`, `12.5`)
/// - `>= 1,000,000m` -> k-cores with up to 2 decimals and `"k"`
pub fn format_cpu_parts(millicores: f64) -> (String, &'static str) {
    let m = millicores.max(0.0).round();
    if m >= 1_000_000.0 {
        (format_rounded_trim(m / 1_000_000.0, 2), "k")
    } else if m >= 10_000.0 {
        (format_rounded_trim(m / 1_000.0, 1), "")
    } else {
        (format!("{:.0}", m), "m")
    }
}

pub fn format_cpu(millicores: f64) -> String {
    let (num, unit) = format_cpu_parts(millicores);
    format!("{num}{unit}")
}

/// Format memory bytes matching Aptakube's `bg(kib)`:
/// - `<= 1000 MiB` -> integer `"Mi"` (e.g. `0Mi`, `256Mi`, `980Mi`)
/// - `> 1000 MiB && < 1024 GiB` -> `"Gi"` with 2 decimals (< 100 GiB) or 1 decimal (>= 100 GiB), trimmed
/// - `>= 1024 GiB` -> `"Ti"` with 2 decimals (< 100 TiB) or 1 decimal (>= 100 TiB), trimmed
pub fn format_bytes_parts(bytes: u64) -> (String, &'static str) {
    let mib = (bytes as f64) / (1024.0 * 1024.0);
    if mib <= 1000.0 {
        return (format!("{:.0}", mib.round()), "Mi");
    }
    let gib = mib / 1024.0;
    if gib >= 1024.0 {
        let tib = gib / 1024.0;
        let dec = if tib < 100.0 { 2 } else { 1 };
        return (format_rounded_trim(tib, dec), "Ti");
    }
    let dec = if gib < 100.0 { 2 } else { 1 };
    (format_rounded_trim(gib, dec), "Gi")
}

pub fn format_bytes(bytes: u64) -> String {
    let (num, unit) = format_bytes_parts(bytes);
    format!("{num}{unit}")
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
        assert_eq!(format_cpu(1500.0), "1500m");
        assert_eq!(format_cpu(12500.0), "12.5");
        assert_eq!(format_cpu(16000.0), "16");

        assert_eq!(parse_memory_bytes("128Mi"), Some(128 * 1024 * 1024));
        assert_eq!(parse_memory_bytes("2Gi"), Some(2 * 1024 * 1024 * 1024));
        assert_eq!(format_bytes(256 * 1024 * 1024), "256Mi");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2Gi");
        assert_eq!(format_bytes(1556 * 1024 * 1024), "1.52Gi");
        assert_eq!(format_duration_secs(86400 + 7 * 3600), "1d 7h");
        assert_eq!(format_duration_secs(105 * 86400 + 3 * 3600), "105d");
        assert_eq!(format_duration_secs(3 * 3600 + 15 * 60), "3h 15m");
    }

    #[test]
    fn test_deployment_columns_and_workload_selector() {
        let dep_spec = find_spec_by_path("apps/v1/Deployment", &[]).unwrap();
        let titles: Vec<&str> = dep_spec.columns().iter().map(|c| c.title).collect();
        assert_eq!(
            titles,
            vec!["Namespace", "Name", "Ready", "Desired", "Updated", "Available", "CPU Usage", "Memory Usage", "Age"]
        );
        let mut dep = ResourceItem::from_json(
            "c1",
            &dep_spec,
            json!({
                "metadata": { "name": "coredns", "namespace": "kube-system" },
                "spec": {
                    "replicas": 1,
                    "selector": { "matchLabels": { "k8s-app": "kube-dns" } },
                    "template": {
                        "spec": {
                            "containers": [{
                                "name": "coredns",
                                "resources": {
                                    "requests": { "cpu": "100m", "memory": "70Mi" },
                                    "limits": { "memory": "170Mi" }
                                }
                            }]
                        }
                    }
                },
                "status": { "readyReplicas": 1, "updatedReplicas": 1, "availableReplicas": 1 }
            }),
        );
        assert_eq!(dep.cpu_req_m, Some(100.0));
        assert_eq!(dep.cpu_lim_m, None);
        assert_eq!(dep.mem_req_bytes, Some(70 * 1024 * 1024));
        assert_eq!(dep.mem_lim_bytes, Some(170 * 1024 * 1024));
        dep.apply_metrics(Some(2.0), Some(88 * 1024 * 1024));
        assert_eq!(dep.columns[0], "kube-system");
        assert_eq!(dep.columns[1], "coredns");
        assert_eq!(dep.columns[2], "1/1");
        assert_eq!(dep.columns[6], "2m");
        assert_eq!(dep.columns[7], "88Mi");

        let pod_spec = find_spec_by_path("v1/Pod", &[]).unwrap();
        let pod = ResourceItem::from_json(
            "c1",
            &pod_spec,
            json!({
                "metadata": { "name": "coredns-1", "namespace": "kube-system", "labels": { "k8s-app": "kube-dns" } },
                "spec": { "containers": [{ "name": "coredns" }] },
                "status": { "phase": "Running" }
            }),
        );
        assert!(workload_selector_matches(&dep, &pod));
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
