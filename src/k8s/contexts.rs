use crate::k8s::cache::ResourceStore;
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
    DigitalOcean,
    Oracle,
    OrbStack,
    Minikube,
    DockerDesktop,
    Kind,
    K3s,
    Aliyun,
    Generic,
}

impl ClusterProvider {
    pub fn icon_path(self) -> &'static str {
        match self {
            ClusterProvider::Eks => "icons/provider-aws.svg",
            ClusterProvider::Gke => "icons/provider-gcp.svg",
            ClusterProvider::Aks => "icons/provider-azure.svg",
            ClusterProvider::DigitalOcean => "icons/provider-do.svg",
            ClusterProvider::Oracle => "icons/provider-oracle.svg",
            ClusterProvider::OrbStack => "icons/provider-orbstack.svg",
            ClusterProvider::Minikube => "icons/provider-minikube.svg",
            ClusterProvider::DockerDesktop => "icons/provider-docker.svg",
            ClusterProvider::Kind
            | ClusterProvider::K3s
            | ClusterProvider::Aliyun
            | ClusterProvider::Generic => "icons/kubernetes.svg",
        }
    }
}

#[derive(Debug, Clone)]
pub struct KubeContextInfo {
    pub name: String,
    pub cluster: String,
    pub server_host: String,
    pub source_file: PathBuf,
    pub provider: ClusterProvider,
}

impl KubeContextInfo {
    /// Primary label matching Aptakube's `Fu(e)`: alias if set, else context name.
    pub fn display_title(&self, alias: Option<&str>) -> String {
        if let Some(a) = alias.map(str::trim).filter(|s| !s.is_empty()) {
            a.to_string()
        } else {
            self.name.clone()
        }
    }

    /// Secondary subtitle matching Aptakube's `Iu(e)` / `Pu(e)`:
    /// If alias is set, shows original context name; otherwise formats EKS/GKE/AKS as `<cluster> · <region>`.
    pub fn display_subtitle(&self, alias: Option<&str>) -> String {
        if alias.map(str::trim).filter(|s| !s.is_empty()).is_some() {
            return self.name.clone();
        }
        format_cluster_subtitle(&self.name, &self.cluster, &self.server_host)
    }
}

pub fn format_cluster_subtitle(name: &str, cluster: &str, server_host: &str) -> String {
    for candidate in [name, cluster] {
        // arn:aws(-...):eks:<region>:<account>:cluster/<cluster-name>
        if let Some(rest) = candidate.strip_prefix("arn:aws") {
            if let Some(after_eks) = rest.split(":eks:").nth(1) {
                let parts: Vec<&str> = after_eks.split(':').collect();
                if parts.len() >= 3 {
                    let region = parts[0];
                    if let Some(cname) = parts[2].strip_prefix("cluster/") {
                        return format!("{cname} · {region}");
                    }
                }
            }
        }
        // <name>.<region>.eksctl.io
        if let Some(prefix) = candidate.strip_suffix(".eksctl.io") {
            let parts: Vec<&str> = prefix.split('.').collect();
            if parts.len() == 2 {
                return format!("{} · {}", parts[0], parts[1]);
            }
        }
        // gke_<project>_<region>_<cluster>
        if let Some(rest) = candidate.strip_prefix("gke_") {
            let parts: Vec<&str> = rest.splitn(3, '_').collect();
            if parts.len() == 3 {
                return format!("{} · {}", parts[2], parts[1]);
            }
        }
    }
    let host_only = server_host.split(':').next().unwrap_or(server_host);
    // .<region>.azmk8s.<tld>
    if let Some(pos) = host_only.find(".azmk8s.") {
        if let Some(region) = host_only[..pos].rsplit('.').next() {
            if !region.is_empty() {
                return format!("{cluster} · {region}");
            }
        }
    }
    // .<region>.eks.amazonaws.com
    if let Some(before) = host_only.strip_suffix(".eks.amazonaws.com") {
        if let Some(region) = before.rsplit('.').next() {
            if !region.is_empty() {
                return format!("{cluster} · {region}");
            }
        }
    }
    if !cluster.is_empty() {
        cluster.to_string()
    } else {
        server_host.to_string()
    }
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
        if let Some(env_val) = std::env::var_os("KUBECONFIG") {
            for pb in std::env::split_paths(&env_val) {
                if !pb.as_os_str().is_empty() && pb.exists() && !paths.contains(&pb) {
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
    if hay.contains("eks.amazonaws.com") || hay.contains(":eks:") || hay.contains("eksctl.io") || hay.contains("eks") {
        ClusterProvider::Eks
    } else if hay.contains("gke") || hay.contains("gke-gcloud-auth") || hay.contains("googleapis.com") {
        ClusterProvider::Gke
    } else if hay.contains("azmk8s.io") || hay.contains("azmk8s.") || hay.contains("aks") || hay.contains("kubelogin") {
        ClusterProvider::Aks
    } else if hay.contains("k8s.ondigitalocean.com") || hay.contains("digitalocean") {
        ClusterProvider::DigitalOcean
    } else if exec_cmd.map(|c| c.eq_ignore_ascii_case("oci")).unwrap_or(false) || hay.contains("oraclecloud.com") {
        ClusterProvider::Oracle
    } else if hay.contains("orbstack") || hay.contains("orb.local") {
        ClusterProvider::OrbStack
    } else if hay.contains("minikube") {
        ClusterProvider::Minikube
    } else if hay.contains("docker-desktop") || hay.contains("docker-for-desktop") || hay.contains("kubernetes.docker.internal") {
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

pub fn load_contexts_with_duplicates(custom_paths: Option<&[String]>) -> (Vec<KubeContextInfo>, Vec<String>) {
    let paths = discover_kubeconfig_paths(custom_paths);
    let mut result = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut duplicates = Vec::new();

    for path in paths {
        let Ok(kubeconfig) = Kubeconfig::read_from(&path) else {
            continue;
        };
        for named_ctx in &kubeconfig.contexts {
            if !seen.insert(named_ctx.name.clone()) {
                if !duplicates.contains(&named_ctx.name) {
                    duplicates.push(named_ctx.name.clone());
                }
                continue;
            }
            let Some(ctx_obj) = &named_ctx.context else {
                continue;
            };
            let cluster_name = ctx_obj.cluster.clone();
            let user_name = ctx_obj.user.clone().unwrap_or_default();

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
                server_host,
                source_file: path.clone(),
                provider,
            });
        }
    }
    (result, duplicates)
}

#[derive(Clone, Default)]
pub struct ClusterPool {
    clients: Arc<RwLock<HashMap<String, Client>>>,
    context_files: Arc<RwLock<HashMap<String, PathBuf>>>,
    store: Arc<ResourceStore>,
}

impl ClusterPool {
    pub fn new(contexts: &[KubeContextInfo]) -> Self {
        let mut map = HashMap::new();
        for c in contexts {
            map.insert(c.name.clone(), c.source_file.clone());
        }
        Self {
            clients: Arc::new(RwLock::new(HashMap::new())),
            context_files: Arc::new(RwLock::new(map)),
            store: ResourceStore::new(),
        }
    }

    pub fn store(&self) -> &Arc<ResourceStore> {
        &self.store
    }

    pub fn update_contexts(&self, contexts: &[KubeContextInfo]) {
        if let Ok(mut map) = self.context_files.write() {
            map.clear();
            for c in contexts {
                map.insert(c.name.clone(), c.source_file.clone());
            }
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

    #[test]
    fn test_format_cluster_subtitle() {
        assert_eq!(
            format_cluster_subtitle("arn:aws:eks:us-east-1:123456:cluster/prod-eks", "prod", "https://abc.eks.amazonaws.com"),
            "prod-eks · us-east-1"
        );
        assert_eq!(
            format_cluster_subtitle("gke_myproj_us-central1_cluster-a", "gke_myproj_us-central1_cluster-a", "1.2.3.4"),
            "cluster-a · us-central1"
        );
        assert_eq!(
            format_cluster_subtitle("my-aks", "my-aks", "my-aks-dns.eastus.azmk8s.io:443"),
            "my-aks · eastus"
        );
    }
}
