//! The resource catalog: built-in resources until the cluster tells us more,
//! plus every alias a resource answers to (plural, singular, kind, short names).

use crate::model::ResDef;
use std::collections::HashMap;

fn rd(group: &str, version: &str, kind: &str, plural: &str, namespaced: bool, short: &[&str]) -> ResDef {
    ResDef {
        group: group.into(),
        version: version.into(),
        kind: kind.into(),
        plural: plural.into(),
        singular: kind.to_lowercase(),
        namespaced,
        short_names: short.iter().map(|s| s.to_string()).collect(),
        verbs: vec![],
    }
}

pub fn builtins() -> Vec<ResDef> {
    vec![
        rd("", "v1", "Pod", "pods", true, &["po"]),
        rd("", "v1", "Service", "services", true, &["svc"]),
        rd("", "v1", "Node", "nodes", false, &["no"]),
        rd("", "v1", "Namespace", "namespaces", false, &["ns"]),
        rd("", "v1", "ConfigMap", "configmaps", true, &["cm"]),
        rd("", "v1", "Secret", "secrets", true, &[]),
        rd("", "v1", "ServiceAccount", "serviceaccounts", true, &["sa"]),
        rd("", "v1", "PersistentVolumeClaim", "persistentvolumeclaims", true, &["pvc"]),
        rd("", "v1", "PersistentVolume", "persistentvolumes", false, &["pv"]),
        rd("", "v1", "Endpoints", "endpoints", true, &["ep"]),
        rd("", "v1", "Event", "events", true, &["ev"]),
        rd("", "v1", "LimitRange", "limitranges", true, &["limits"]),
        rd("", "v1", "ResourceQuota", "resourcequotas", true, &["quota"]),
        rd("apps", "v1", "Deployment", "deployments", true, &["deploy"]),
        rd("apps", "v1", "StatefulSet", "statefulsets", true, &["sts"]),
        rd("apps", "v1", "DaemonSet", "daemonsets", true, &["ds"]),
        rd("apps", "v1", "ReplicaSet", "replicasets", true, &["rs"]),
        rd("batch", "v1", "Job", "jobs", true, &[]),
        rd("batch", "v1", "CronJob", "cronjobs", true, &["cj"]),
        rd("networking.k8s.io", "v1", "Ingress", "ingresses", true, &["ing"]),
        rd("networking.k8s.io", "v1", "NetworkPolicy", "networkpolicies", true, &["netpol"]),
        rd("autoscaling", "v2", "HorizontalPodAutoscaler", "horizontalpodautoscalers", true, &["hpa"]),
        rd("policy", "v1", "PodDisruptionBudget", "poddisruptionbudgets", true, &["pdb"]),
        rd("rbac.authorization.k8s.io", "v1", "Role", "roles", true, &[]),
        rd("rbac.authorization.k8s.io", "v1", "RoleBinding", "rolebindings", true, &[]),
        rd("rbac.authorization.k8s.io", "v1", "ClusterRole", "clusterroles", false, &[]),
        rd("rbac.authorization.k8s.io", "v1", "ClusterRoleBinding", "clusterrolebindings", false, &[]),
        rd("storage.k8s.io", "v1", "StorageClass", "storageclasses", false, &["sc"]),
        rd("apiextensions.k8s.io", "v1", "CustomResourceDefinition", "customresourcedefinitions", false, &["crd", "crds"]),
    ]
}

/// A built-in resource by its plural (used by the worker for typed lookups).
pub fn builtin(plural: &str) -> ResDef {
    builtins()
        .into_iter()
        .find(|r| r.plural == plural)
        .unwrap_or_else(|| rd("", "v1", plural, plural, true, &[]))
}

/// Extra k9s-style aliases.
const EXTRA_ALIASES: &[(&str, &str)] = &[
    ("dp", "deployments.apps"),
    ("deploy", "deployments.apps"),
    ("sec", "secrets"),
    ("jo", "jobs.batch"),
    ("cr", "clusterroles.rbac.authorization.k8s.io"),
    ("crb", "clusterrolebindings.rbac.authorization.k8s.io"),
    ("rb", "rolebindings.rbac.authorization.k8s.io"),
    ("ro", "roles.rbac.authorization.k8s.io"),
    ("np", "networkpolicies.networking.k8s.io"),
    ("ev", "events"),
];

/// Commands that aren't resources.
pub const SPECIAL_COMMANDS: &[(&str, &str)] = &[
    ("ctx", "Switch cluster context"),
    ("contexts", "Switch cluster context"),
    ("pulses", "Cluster pulse dashboard"),
    ("pu", "Cluster pulse dashboard"),
    ("xray deploy", "Tree view of deployments"),
    ("xray sts", "Tree view of statefulsets"),
    ("xray ds", "Tree view of daemonsets"),
    ("xray svc", "Tree view of services"),
    ("pf", "Active port-forwards"),
    ("aliases", "All resources and aliases"),
    ("help", "Keyboard shortcuts"),
    ("quit", "Quit K9sCraft"),
];

fn group_rank(g: &str) -> u8 {
    match g {
        "" => 0,
        "apps" => 1,
        "batch" => 2,
        "networking.k8s.io" => 3,
        "autoscaling" => 4,
        "policy" => 5,
        "rbac.authorization.k8s.io" => 6,
        "storage.k8s.io" => 7,
        "apiextensions.k8s.io" => 8,
        _ => 9,
    }
}

pub struct Catalog {
    pub resources: Vec<ResDef>,
    map: HashMap<String, usize>,
    pub discovered: bool,
}

impl Catalog {
    pub fn new() -> Self {
        let mut c = Self { resources: vec![], map: HashMap::new(), discovered: false };
        c.set(builtins());
        c
    }

    pub fn set(&mut self, mut list: Vec<ResDef>) {
        list.sort_by(|a, b| {
            (group_rank(&a.group), &a.group, &a.plural).cmp(&(group_rank(&b.group), &b.group, &b.plural))
        });
        list.dedup_by(|a, b| a.plural == b.plural && a.group == b.group);
        self.resources = list;
        self.map.clear();
        for (i, r) in self.resources.iter().enumerate() {
            let mut keys = vec![r.plural.clone(), r.singular.clone(), r.kind.to_lowercase(), r.full_name()];
            keys.extend(r.short_names.iter().cloned());
            for k in keys {
                if !k.is_empty() {
                    self.map.entry(k.to_lowercase()).or_insert(i);
                }
            }
        }
        for (alias, target) in EXTRA_ALIASES {
            if let Some(&i) = self.map.get(*target) {
                self.map.entry(alias.to_string()).or_insert(i);
            }
        }
    }

    pub fn resolve(&self, name: &str) -> Option<ResDef> {
        self.map.get(&name.to_lowercase()).map(|&i| self.resources[i].clone())
    }

    pub fn by_kind(&self, kind: &str, api_version: &str) -> Option<ResDef> {
        let group = api_version.split_once('/').map(|(g, _)| g).unwrap_or("");
        self.resources
            .iter()
            .find(|r| r.kind == kind && r.group == group)
            .or_else(|| self.resources.iter().find(|r| r.kind == kind))
            .cloned()
    }

    /// Every alias that starts with `prefix`, shortest first.
    pub fn complete(&self, prefix: &str) -> Vec<(String, String)> {
        let p = prefix.to_lowercase();
        let mut out: Vec<(String, String)> = SPECIAL_COMMANDS
            .iter()
            .filter(|(c, _)| c.starts_with(&p))
            .map(|(c, d)| (c.to_string(), d.to_string()))
            .collect();
        let mut res: Vec<(String, String)> = self
            .map
            .iter()
            .filter(|(k, _)| k.starts_with(&p))
            .map(|(k, &i)| (k.clone(), format!("{} ({})", self.resources[i].kind, self.resources[i].api_version())))
            .collect();
        res.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then(a.0.cmp(&b.0)));
        out.extend(res);
        out.truncate(10);
        out
    }

    pub fn aliases_of(&self, r: &ResDef) -> Vec<String> {
        let mut v: Vec<String> = self
            .map
            .iter()
            .filter(|(_, &i)| self.resources[i].plural == r.plural && self.resources[i].group == r.group)
            .map(|(k, _)| k.clone())
            .collect();
        v.sort_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b)));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_resolve() {
        let c = Catalog::new();
        for (alias, plural) in [("po", "pods"), ("dp", "deployments"), ("deploy", "deployments"), ("svc", "services"), ("pod", "pods"), ("Deployment", "deployments"), ("crd", "customresourcedefinitions"), ("deployments.apps", "deployments"), ("sec", "secrets")] {
            assert_eq!(c.resolve(alias).map(|r| r.plural), Some(plural.to_string()), "{alias}");
        }
        assert!(c.resolve("nope").is_none());
        assert!(c.complete("dep").iter().any(|(k, _)| k == "deploy"));
    }
}
