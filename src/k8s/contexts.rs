use anyhow::{Context, Result, anyhow};
use kube::config::{KubeConfigOptions, Kubeconfig};
use kube::{Client, Config};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClusterProvider {
    Eks,
    Gke,
    Aks,
    OrbStack,
    Minikube,
    DockerDesktop,
    Kind,
    K3s,
    Aliyun,
    Generic,
}

impl ClusterProvider {
    pub fn label(self) -> &'static str {
        match self {
            ClusterProvider::Eks => "AWS EKS",
            ClusterProvider::Gke => "Google GKE",
            ClusterProvider::Aks => "Azure AKS",
            ClusterProvider::OrbStack => "OrbStack",
            ClusterProvider::Minikube => "minikube",
            ClusterProvider::DockerDesktop => "Docker Desktop",
            ClusterProvider::Kind => "kind",
            ClusterProvider::K3s => "k3s",
            ClusterProvider::Aliyun => "Alibaba ACK",
            ClusterProvider::Generic => "Kubernetes",
        }
    }

    pub fn short_badge(self) -> &'static str {
        match self {
            ClusterProvider::Eks => "EKS",
            ClusterProvider::Gke => "GKE",
            ClusterProvider::Aks => "AKS",
            ClusterProvider::OrbStack => "ORB",
            ClusterProvider::Minikube => "MNK",
            ClusterProvider::DockerDesktop => "DKR",
            ClusterProvider::Kind => "KND",
            ClusterProvider::K3s => "K3S",
            ClusterProvider::Aliyun => "ACK",
            ClusterProvider::Generic => "K8S",
        }
    }
}

#[derive(Debug, Clone)]
pub struct KubeContextInfo {
    pub name: String,
    pub cluster: String,
    pub server: String,
    pub server_host: String,
    pub user: String,
    pub default_namespace: String,
    pub source_file: PathBuf,
    pub provider: ClusterProvider,
    pub is_current: bool,
    pub version: Option<String>,
}

pub fn discover_kubeconfig_paths(custom: Option<&[String]>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(custom_paths) = custom {
        for p in custom_paths {
            let pb = PathBuf::from(p);
            if pb.exists() && !paths.contains(&pb) {
                paths.push(pb);
            }
        }
    }
    if paths.is_empty() {
        if let Ok(env_val) = std::env::var("KUBECONFIG") {
            for part in env_val.split(':').filter(|s| !s.trim().is_empty()) {
                let pb = PathBuf::from(part.trim());
                if pb.exists() && !paths.contains(&pb) {
                    paths.push(pb);
                }
            }
        }
    }
    if paths.is_empty() {
        if let Some(home) = dirs::home_dir() {
            let default_path = home.join(".kube").join("config");
            if default_path.exists() {
                paths.push(default_path);
            }
        }
    }
    paths
}

pub fn detect_provider(ctx_name: &str, cluster_name: &str, server: &str, exec_cmd: Option<&str>) -> ClusterProvider {
    let hay = format!(
        "{} {} {} {}",
        ctx_name.to_lowercase(),
        cluster_name.to_lowercase(),
        server.to_lowercase(),
        exec_cmd.unwrap_or("").to_lowercase()
    );
    if hay.contains("eks") || hay.contains("amazonaws.com") {
        ClusterProvider::Eks
    } else if hay.contains("gke") || hay.contains("gke-gcloud-auth") || hay.contains("googleapis.com") {
        ClusterProvider::Gke
    } else if hay.contains("azmk8s.io") || hay.contains("aks") || hay.contains("kubelogin") {
        ClusterProvider::Aks
    } else if hay.contains("orbstack") || hay.contains("orb.local") {
        ClusterProvider::OrbStack
    } else if hay.contains("minikube") {
        ClusterProvider::Minikube
    } else if hay.contains("docker-desktop") || hay.contains("docker-for-desktop") {
        ClusterProvider::DockerDesktop
    } else if hay.contains("kind-") || hay.contains("kind") {
        ClusterProvider::Kind
    } else if hay.contains("k3s") {
        ClusterProvider::K3s
    } else if hay.contains("aliyun") || hay.contains("aliyuncs") {
        ClusterProvider::Aliyun
    } else {
        ClusterProvider::Generic
    }
}

pub fn extract_server_host(server: &str) -> String {
    let s = server
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    s.split('/').next().unwrap_or(s).to_string()
}

pub fn load_contexts(custom_paths: Option<&[String]>) -> Vec<KubeContextInfo> {
    let paths = discover_kubeconfig_paths(custom_paths);
    let mut result = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for path in paths {
        let Ok(kubeconfig) = Kubeconfig::read_from(&path) else {
            continue;
        };
        let current = kubeconfig.current_context.as_deref().unwrap_or("");
        for named_ctx in &kubeconfig.contexts {
            if !seen.insert(named_ctx.name.clone()) {
                continue;
            }
            let Some(ctx_obj) = &named_ctx.context else {
                continue;
            };
            let cluster_name = ctx_obj.cluster.clone();
            let user_name = ctx_obj.user.clone().unwrap_or_default();
            let default_ns = ctx_obj
                .namespace
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "default".to_string());

            let server = kubeconfig
                .clusters
                .iter()
                .find(|c| c.name == cluster_name)
                .and_then(|c| c.cluster.as_ref())
                .and_then(|c| c.server.clone())
                .unwrap_or_default();

            let exec_cmd = kubeconfig
                .auth_infos
                .iter()
                .find(|u| u.name == user_name)
                .and_then(|u| u.auth_info.as_ref())
                .and_then(|a| a.exec.as_ref())
                .and_then(|e| e.command.as_deref());

            let provider = detect_provider(&named_ctx.name, &cluster_name, &server, exec_cmd);
            let server_host = extract_server_host(&server);

            result.push(KubeContextInfo {
                name: named_ctx.name.clone(),
                cluster: cluster_name,
                server,
                server_host,
                user: user_name,
                default_namespace: default_ns,
                source_file: path.clone(),
                provider,
                is_current: named_ctx.name == current,
                version: None,
            });
        }
    }
    result
}

#[derive(Clone, Default)]
pub struct ClusterPool {
    clients: Arc<RwLock<HashMap<String, Client>>>,
    versions: Arc<RwLock<HashMap<String, String>>>,
    context_files: Arc<RwLock<HashMap<String, PathBuf>>>,
}

impl ClusterPool {
    pub fn new(contexts: &[KubeContextInfo]) -> Self {
        let mut map = HashMap::new();
        for c in contexts {
            map.insert(c.name.clone(), c.source_file.clone());
        }
        Self {
            clients: Arc::new(RwLock::new(HashMap::new())),
            versions: Arc::new(RwLock::new(HashMap::new())),
            context_files: Arc::new(RwLock::new(map)),
        }
    }

    pub fn update_contexts(&self, contexts: &[KubeContextInfo]) {
        if let Ok(mut map) = self.context_files.write() {
            map.clear();
            for c in contexts {
                map.insert(c.name.clone(), c.source_file.clone());
            }
        }
    }

    pub fn cached_version(&self, context: &str) -> Option<String> {
        self.versions.read().ok()?.get(context).cloned()
    }

    pub fn invalidate(&self, context: &str) {
        if let Ok(mut clients) = self.clients.write() {
            clients.remove(context);
        }
    }

    pub async fn client_for(&self, context: &str) -> Result<Client> {
        if let Ok(clients) = self.clients.read() {
            if let Some(c) = clients.get(context) {
                return Ok(c.clone());
            }
        }

        let kubeconfig_path = self
            .context_files
            .read()
            .ok()
            .and_then(|m| m.get(context).cloned());

        let config = if let Some(path) = kubeconfig_path {
            let kc = Kubeconfig::read_from(&path)
                .with_context(|| format!("Reading kubeconfig {}", path.display()))?;
            Config::from_custom_kubeconfig(
                kc,
                &KubeConfigOptions {
                    context: Some(context.to_string()),
                    ..Default::default()
                },
            )
            .await
            .with_context(|| format!("Building client config for context '{context}'"))?
        } else {
            Config::from_kubeconfig(&KubeConfigOptions {
                context: Some(context.to_string()),
                ..Default::default()
            })
            .await
            .map_err(|e| anyhow!("Failed to load config for context '{context}': {e}"))?
        };

        let client = Client::try_from(config)
            .with_context(|| format!("Creating Kubernetes client for '{context}'"))?;

        if let Ok(mut clients) = self.clients.write() {
            clients.insert(context.to_string(), client.clone());
        }
        Ok(client)
    }

    pub async fn fetch_version(&self, context: &str) -> Result<String> {
        let client = self.client_for(context).await?;
        let info = client.apiserver_version().await?;
        let ver = info.git_version;
        if let Ok(mut versions) = self.versions.write() {
            versions.insert(context.to_string(), ver.clone());
        }
        Ok(ver)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_provider_detection() {
        assert_eq!(
            detect_provider("arn:aws:eks:us-east-1:123:cluster/prod", "prod", "https://abc.eks.amazonaws.com", None),
            ClusterProvider::Eks
        );
        assert_eq!(
            detect_provider("gke_proj_us_c1", "c1", "https://1.2.3.4", Some("gke-gcloud-auth-plugin")),
            ClusterProvider::Gke
        );
        assert_eq!(
            detect_provider("orbstack", "orbstack", "https://127.0.0.1:26443", None),
            ClusterProvider::OrbStack
        );
        assert_eq!(
            detect_provider("mindlab-aliyun-cn-beijing", "kubernetes", "https://1.2.3.4:6443", None),
            ClusterProvider::Aliyun
        );
        assert_eq!(
            detect_provider("kind-dev", "kind-dev", "https://127.0.0.1:54321", None),
            ClusterProvider::Kind
        );
    }

    #[test]
    fn test_extract_server_host() {
        assert_eq!(
            extract_server_host("https://api.example.com:6443/k8s"),
            "api.example.com:6443"
        );
        assert_eq!(
            extract_server_host("http://localhost:8080"),
            "localhost:8080"
        );
    }
}
