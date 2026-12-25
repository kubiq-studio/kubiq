// The manifest of an object, as `kubectl get -o yaml` prints it. Pure.

import type { Cluster, ConfigMap, Deployment, Node, Pod, Service } from "../sim";

const lines = (...rows: Array<string | false | undefined>) => rows.filter((r) => typeof r === "string").join("\n");

export function podYaml(p: Pod): string {
  return lines(
    "apiVersion: v1", "kind: Pod", "metadata:",
    `  name: ${p.name}`, `  namespace: ${p.ns}`, "  labels:", `    app: ${p.app}`, `    pod-template-hash: ${p.rs}`,
    "spec:", `  nodeName: ${p.node}`, "  containers:", `    - name: ${p.app}`, `      image: ${p.image}`,
    "      resources:", "        requests:", `          cpu: ${Math.round(p.cpuLimit / 5)}m`, `          memory: ${Math.round(p.memLimit / 2)}Mi`,
    "        limits:", `          cpu: ${p.cpuLimit}m`, `          memory: ${p.memLimit}Mi`,
    "      readinessProbe:", "        httpGet:", "          path: /healthz", "          port: http", "        periodSeconds: 5",
    "status:", `  phase: ${p.phase === "Running" || p.phase === "CrashLoopBackOff" ? "Running" : p.phase}`, `  podIP: ${p.ip}`,
    "  containerStatuses:", `    - name: ${p.app}`, `      ready: ${p.ready}`, `      restartCount: ${p.restarts}`,
  );
}

export function deploymentYaml(d: Deployment): string {
  return lines(
    "apiVersion: apps/v1", "kind: Deployment", "metadata:", `  name: ${d.name}`, `  namespace: ${d.ns}`,
    "  annotations:", `    deployment.kubernetes.io/revision: "${d.revision}"`,
    "spec:", `  replicas: ${d.desired}`, "  strategy:", "    type: RollingUpdate", "    rollingUpdate:", "      maxSurge: 1", "      maxUnavailable: 0",
    "  selector:", "    matchLabels:", `      app: ${d.name}`,
    "  template:", "    metadata:", "      labels:", `        app: ${d.name}`,
    "    spec:", "      containers:", `        - name: ${d.name}`, `          image: ${d.image}`, "          ports:", `            - containerPort: ${d.port}`,
  );
}

export function serviceYaml(s: Service): string {
  return lines(
    "apiVersion: v1", "kind: Service", "metadata:", `  name: ${s.name}`, `  namespace: ${s.ns}`,
    "spec:", `  type: ${s.type}`, `  clusterIP: ${s.clusterIp}`, "  selector:", `    app: ${s.app}`,
    "  ports:", `    - port: ${s.port}`, `      targetPort: ${s.target}`, "      protocol: TCP",
  );
}

export function configYaml(m: ConfigMap): string {
  return lines(
    "apiVersion: v1", "kind: ConfigMap", "metadata:", `  name: ${m.name}`, `  namespace: ${m.ns}`, "data:",
    ...Object.entries(m.data).map(([k, v]) => (v.includes("\n") ? `  ${k}: |\n${v.split("\n").map((l) => "    " + l).join("\n")}` : `  ${k}: "${v}"`)),
  );
}

export function nodeYaml(n: Node, c: Cluster): string {
  return lines(
    "apiVersion: v1", "kind: Node", "metadata:", `  name: ${n.name}`, "  labels:", `    node-role.kubernetes.io/${n.role}: ""`,
    "spec:", `  unschedulable: ${n.cordoned}`, "status:", "  capacity:", `    cpu: "${n.cpuCap / 1000}"`, `    memory: ${n.memCap}Mi`,
    `    pods: "110"`, "  nodeInfo:", `    kubeletVersion: ${n.version}`, `    containerRuntimeVersion: containerd://1.7.24`,
    `  # ${c.pods.filter((p) => p.node === n.name).length} pods scheduled`,
  );
}
