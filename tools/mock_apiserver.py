#!/usr/bin/env python3
"""A tiny fake Kubernetes API server for trying K9sCraft without a cluster.

Run:  python3 tools/mock_apiserver.py      (listens on 127.0.0.1:18080)
Then: KUBECONFIG=tools/demo-kubeconfig.yaml ./target/release/k9scraft
It only answers reads (lists, tables, single objects, logs); changes are
accepted and ignored.
"""
import json, sys, datetime
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlparse, parse_qs

NOW = datetime.datetime.now(datetime.timezone.utc)
def ts(minutes): return (NOW - datetime.timedelta(minutes=minutes)).strftime("%Y-%m-%dT%H:%M:%SZ")
def age(minutes):
    if minutes >= 2880: return f"{minutes // 1440}d"
    if minutes >= 60: return f"{minutes // 60}h"
    return f"{minutes}m"

CORE = [
    ("pods", "Pod", True, ["po"]), ("services", "Service", True, ["svc"]), ("nodes", "Node", False, ["no"]),
    ("namespaces", "Namespace", False, ["ns"]), ("configmaps", "ConfigMap", True, ["cm"]), ("secrets", "Secret", True, []),
    ("events", "Event", True, ["ev"]), ("serviceaccounts", "ServiceAccount", True, ["sa"]),
    ("persistentvolumeclaims", "PersistentVolumeClaim", True, ["pvc"]), ("endpoints", "Endpoints", True, ["ep"]),
]
APPS = [("deployments", "Deployment", True, ["deploy"]), ("statefulsets", "StatefulSet", True, ["sts"]),
        ("daemonsets", "DaemonSet", True, ["ds"]), ("replicasets", "ReplicaSet", True, ["rs"])]
VERBS = ["get", "list", "watch", "create", "update", "patch", "delete"]

def rlist(gv, items):
    return {"kind": "APIResourceList", "groupVersion": gv, "resources": [
        {"name": n, "singularName": k.lower(), "namespaced": ns, "kind": k, "verbs": VERBS, "shortNames": s} for n, k, ns, s in items]}

PODS = [
    ("demo", "web-7d4b9c6f5-abcde", "2/2", "Running", 0, 300, "10.1.0.12", "node-1", "web-7d4b9c6f5"),
    ("demo", "web-7d4b9c6f5-fghij", "2/2", "Running", 1, 290, "10.1.0.13", "node-2", "web-7d4b9c6f5"),
    ("demo", "api-5c8d7b9f4-klmno", "1/1", "Running", 0, 125, "10.1.0.20", "node-1", "api-5c8d7b9f4"),
    ("demo", "worker-0", "0/1", "CrashLoopBackOff", 14, 75, "10.1.0.31", "node-3", None),
    ("demo", "migrate-28391-x7k2p", "0/1", "Completed", 0, 50, "10.1.0.40", "node-2", None),
    ("demo", "cache-6b7f8d9c5-pqrst", "0/1", "ContainerCreating", 0, 1, "", "node-3", "cache-6b7f8d9c5"),
    ("kube-system", "coredns-5dd5756b68-uvwxy", "1/1", "Running", 0, 4400, "10.1.0.2", "node-1", None),
    ("kube-system", "metrics-server-6d94bc8694-zz1", "1/1", "Running", 2, 4400, "10.1.0.3", "node-2", None),
]
DEPLOYS = [("demo", "web", "2/2", 2, 2, 300), ("demo", "api", "1/1", 1, 1, 125), ("demo", "cache", "0/1", 0, 0, 1),
           ("kube-system", "coredns", "1/1", 1, 1, 4400)]
NODES = [("node-1", "Ready", "control-plane", 4400, "v1.31.2"), ("node-2", "Ready", "<none>", 4400, "v1.31.2"),
         ("node-3", "Ready,SchedulingDisabled", "<none>", 900, "v1.31.2")]
NAMESPACES = [("default", 5000), ("demo", 320), ("kube-system", 5000), ("monitoring", 2000)]

def meta(name, ns=None, minutes=10, labels=None, owner=None):
    m = {"name": name, "uid": f"uid-{ns}-{name}", "creationTimestamp": ts(minutes), "labels": labels or {}}
    if ns: m["namespace"] = ns
    if owner: m["ownerReferences"] = [{"apiVersion": "apps/v1", "kind": "ReplicaSet", "name": owner, "uid": "uid-" + owner, "controller": True}]
    return m

def table(cols, rows):
    return {"kind": "Table", "apiVersion": "meta.k8s.io/v1",
            "columnDefinitions": [{"name": c, "type": "string", "format": "", "description": "", "priority": p} for c, p in cols],
            "rows": [{"cells": cells, "object": {"kind": "PartialObjectMetadata", "apiVersion": "meta.k8s.io/v1", "metadata": m}} for cells, m in rows]}

def pod_obj(p):
    ns, name, ready, status, restarts, mins, ip, node, owner = p
    return {"apiVersion": "v1", "kind": "Pod", "metadata": meta(name, ns, mins, {"app": name.split("-")[0]}, owner),
            "spec": {"nodeName": node, "containers": [{"name": name.split("-")[0], "image": f"example/{name.split('-')[0]}:1.4.2",
                     "ports": [{"containerPort": 8080, "name": "http", "protocol": "TCP"}]}]},
            "status": {"phase": "Running" if status == "Running" else ("Succeeded" if status == "Completed" else "Pending"), "podIP": ip,
                       "containerStatuses": [{"name": name.split("-")[0], "ready": status == "Running", "restartCount": restarts,
                                              "image": "", "state": {"running": {}} if status == "Running" else {"waiting": {"reason": status}}}]}}

def tables(path, ns):
    if path.endswith("/pods"):
        rows = [([n, r, s, str(rs), age(m), ip or "<none>", nd, "<none>", "<none>"], meta(n, pns, m, {"app": n.split('-')[0]}, o))
                for pns, n, r, s, rs, m, ip, nd, o in PODS if ns in (None, pns)]
        return table([("Name", 0), ("Ready", 0), ("Status", 0), ("Restarts", 0), ("Age", 0), ("IP", 1), ("Node", 1), ("Nominated Node", 1), ("Readiness Gates", 1)], rows)
    if path.endswith("/deployments"):
        rows = [([n, r, str(u), str(a), age(m), n, f"example/{n}:1.4.2", f"app={n}"], meta(n, dns, m, {"app": n}))
                for dns, n, r, u, a, m in DEPLOYS if ns in (None, dns)]
        return table([("Name", 0), ("Ready", 0), ("Up-to-date", 0), ("Available", 0), ("Age", 0), ("Containers", 1), ("Images", 1), ("Selector", 1)], rows)
    if path.endswith("/nodes"):
        return table([("Name", 0), ("Status", 0), ("Roles", 0), ("Age", 0), ("Version", 0)],
                     [([n, s, r, age(m), v], meta(n, None, m)) for n, s, r, m, v in NODES])
    if path.endswith("/namespaces"):
        return table([("Name", 0), ("Status", 0), ("Age", 0)], [([n, "Active", age(m)], meta(n, None, m)) for n, m in NAMESPACES])
    if path.endswith("/services"):
        svcs = [("demo", "web", "ClusterIP", "10.96.0.10", "80/TCP"), ("demo", "api", "LoadBalancer", "10.96.0.11", "443:30443/TCP")]
        return table([("Name", 0), ("Type", 0), ("Cluster-IP", 0), ("External-IP", 0), ("Port(s)", 0), ("Age", 0)],
                     [([n, t, ip, "<none>", p, "5h"], meta(n, sns, 300)) for sns, n, t, ip, p in svcs if ns in (None, sns)])
    return table([("Name", 0), ("Age", 0)], [])

class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def send(self, code, body, ctype="application/json"):
        data = body if isinstance(body, bytes) else json.dumps(body).encode()
        self.send_response(code); self.send_header("Content-Type", ctype); self.send_header("Content-Length", str(len(data)))
        self.end_headers(); self.wfile.write(data)
    def do_GET(self):
        u = urlparse(self.path); p = u.path.rstrip("/"); q = parse_qs(u.query)
        parts = p.split("/"); ns = parts[parts.index("namespaces") + 1] if "namespaces" in parts and parts.index("namespaces") + 2 < len(parts) else None
        if p == "/version":
            return self.send(200, {"major": "1", "minor": "31", "gitVersion": "v1.31.2-demo", "gitCommit": "0", "gitTreeState": "clean",
                                   "buildDate": "2026-01-01T00:00:00Z", "goVersion": "go1.23", "compiler": "gc", "platform": "linux/amd64"})
        if p == "/api": return self.send(200, {"kind": "APIVersions", "versions": ["v1"], "serverAddressByClientCIDRs": []})
        if p == "/api/v1": return self.send(200, rlist("v1", CORE))
        if p == "/apis": return self.send(200, {"kind": "APIGroupList", "apiVersion": "v1", "groups": [
            {"name": "apps", "versions": [{"groupVersion": "apps/v1", "version": "v1"}], "preferredVersion": {"groupVersion": "apps/v1", "version": "v1"}}]})
        if p == "/apis/apps/v1": return self.send(200, rlist("apps/v1", APPS))
        if "metrics.k8s.io" in p:
            if p.endswith("/nodes"):
                return self.send(200, {"items": [{"metadata": {"name": n}, "usage": {"cpu": c, "memory": m}} for n, c, m in
                                                 [("node-1", "1200m", "5Gi"), ("node-2", "800m", "3Gi"), ("node-3", "300m", "2Gi")]]})
            return self.send(200, {"items": [{"metadata": {"name": x[1], "namespace": x[0]}, "containers": [{"usage": {"cpu": f"{(i + 1) * 13}m", "memory": f"{(i + 2) * 21}Mi"}}]}
                                             for i, x in enumerate(PODS)]})
        if p.endswith("/log"):
            def line(i):
                lvl = "error" if i % 17 == 0 else "warn" if i % 9 == 0 else "debug" if i % 5 == 0 else "info"
                msg = {"error": "database timeout", "warn": "slow upstream response", "debug": "cache lookup", "info": "request served"}[lvl]
                return json.dumps({"ts": ts(60 - i), "level": lvl, "msg": msg, "http": {"method": "GET", "path": f"/api/items/{i}", "status": 500 if lvl == "error" else 200}, "duration_ms": i % 7 + 3, "trace_id": f"{i:08x}"}) + "\n"
            lines = "".join(line(i) for i in range(120))
            return self.send(200, lines.encode(), "text/plain")
        accept = self.headers.get("Accept", "")
        last = parts[-1]
        kinds = {"pods", "deployments", "nodes", "namespaces", "services", "statefulsets", "daemonsets", "replicasets", "configmaps", "secrets", "events",
                 "serviceaccounts", "persistentvolumeclaims", "endpoints"}
        if last in kinds:
            if "as=Table" in accept: return self.send(200, tables(p, ns))
            items = []
            if last == "pods": items = [pod_obj(x) for x in PODS if ns in (None, x[0])]
            elif last == "namespaces": items = [{"metadata": meta(n, None, m)} for n, m in NAMESPACES]
            elif last == "nodes": items = [{"metadata": meta(n, None, m), "spec": {"unschedulable": "Scheduling" in s},
                                            "status": {"conditions": [{"type": "Ready", "status": "True"}], "allocatable": {"cpu": "4", "memory": "16Gi"}}} for n, s, r, m, v in NODES]
            elif last == "deployments": items = [{"metadata": meta(n, d, m, {"app": n}), "spec": {"replicas": u if u else 1, "selector": {"matchLabels": {"app": n}}}, "status": {"readyReplicas": a}} for d, n, r, u, a, m in DEPLOYS]
            elif last == "events": items = [{"metadata": meta("worker-0.1", "demo", 3), "type": "Warning", "reason": "BackOff", "message": "Back-off restarting failed container worker", "involvedObject": {"kind": "Pod", "name": "worker-0"}, "source": {"component": "kubelet"}, "count": 14, "lastTimestamp": ts(1)}]
            return self.send(200, {"kind": "List", "apiVersion": "v1", "items": items})
        # single object
        if len(parts) >= 2 and parts[-2] in kinds:
            name = parts[-1]
            if parts[-2] == "pods":
                for x in PODS:
                    if x[1] == name: return self.send(200, pod_obj(x))
            if parts[-2] == "deployments":
                for d, n, r, u, a, m in DEPLOYS:
                    if n == name: return self.send(200, {"apiVersion": "apps/v1", "kind": "Deployment", "metadata": meta(n, d, m, {"app": n}),
                                                         "spec": {"replicas": u or 1, "selector": {"matchLabels": {"app": n}}, "template": {"metadata": {"labels": {"app": n}}, "spec": {"containers": [{"name": n, "image": f"example/{n}:1.4.2"}]}}},
                                                         "status": {"readyReplicas": a, "replicas": u}})
            return self.send(200, {"apiVersion": "v1", "kind": parts[-2][:-1].capitalize(), "metadata": meta(name, ns, 30)})
        self.send(404, {"kind": "Status", "apiVersion": "v1", "status": "Failure", "message": f"the server could not find {p}", "reason": "NotFound", "code": 404})
    def do_PATCH(self): self.send(200, {})
    def do_PUT(self): self.send(200, {})
    def do_POST(self): self.send(201, {})
    def do_DELETE(self): self.send(200, {"kind": "Status", "status": "Success"})

if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 18080
    print(f"Fake Kubernetes API on http://127.0.0.1:{port}")
    ThreadingHTTPServer(("127.0.0.1", port), H).serve_forever()
