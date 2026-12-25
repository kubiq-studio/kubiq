import { bind } from "kubiq";
import { Badge, Code, Column, KeyValue, Log, Progress, Row, Slider, Stat, Status, Table, Tree } from "kubiq/a2ui";
import type { MakeGroup } from "../example";

const PODS = [
  { key: "api-7f9c", name: "payments-api-7f9c6d8b54-xk2lp", phase: "Running", cpu: [12, 14, 13, 18, 22, 19, 21], memory: 0.42, restarts: 0, age: { text: "2 h", sort: 7200 } },
  { key: "api-9d1b", name: "payments-api-7f9c6d8b54-9d1bz", phase: "Running", cpu: [11, 12, 16, 15, 17, 18, 16], memory: 0.47, restarts: 1, age: { text: "4 d", sort: 345600 } },
  { key: "worker-1", name: "settlement-worker-0", phase: "Pending", cpu: [0, 0, 0, 0, 0, 0, 0], memory: 0, restarts: 0, age: { text: "40 s", sort: 40 } },
  { key: "worker-2", name: "settlement-worker-1", phase: "Failed", cpu: [40, 62, 88, 97, 99, 12, 0], memory: 0.93, restarts: 7, age: { text: "1 h", sort: 3600 } },
];
const YAML = `apiVersion: apps/v1
kind: Deployment
metadata:
  name: payments-api
spec:
  replicas: 3   # one for each zone`;

export const dataGroup: MakeGroup = ({ log }) => ({
  id: "data",
  title: "Data",
  icon: "table-2",
  about: "Facts, rows, trees and text of programs.",
  model: {
    pod: "api-9d1b", sort: { key: "name", desc: false }, node: "host", open: ["crates", "host"], done: 0.62,
    lines: [
      { time: "09:41:02", level: "info", source: "api", text: "listening on 0.0.0.0:8080" },
      { time: "09:41:07", level: "debug", source: "pool", text: "12 connections ready" },
      { time: "09:42:31", level: "warn", source: "api", text: "slow query: 812 ms, table ledger_entries" },
      { time: "09:42:33", level: "error", source: "worker", text: "settlement batch 4471 failed: timeout after 30 s" },
      { time: "09:42:34", level: "info", source: "worker", text: "retry 1 of 5 in 2 s" },
    ],
  },
  examples: [
    {
      id: "badge", title: "Badge", uses: ["Badge"], span: 6, note: "A label. Not a button.",
      render: () => (
        <Row wrap gap={6}>
          <Badge text="v2.4.0" />
          <Badge text="stable" tone="success" icon="check" />
          <Badge text="canary" tone="warning" />
          <Badge text="yanked" tone="danger" />
          <Badge text="beta" tone="info" />
          <Badge text={42} tone="accent" />
          <Badge text="old" tone="muted" />
        </Row>
      ),
    },
    {
      id: "status", title: "Status", uses: ["Status"], span: 6, note: "A dot and a word. `busy` moves.",
      render: () => (
        <Row wrap gap={16}>
          <Status text="Healthy" tone="success" />
          <Status text="Rolling out" tone="info" busy />
          <Status text="Degraded" tone="warning" />
          <Status text="Down" tone="danger" />
          <Status text="Off" tone="muted" />
        </Row>
      ),
    },
    {
      id: "stat", title: "Stat", uses: ["Stat"], span: 12, note: "One number, its change and its way there.",
      render: () => (
        <Row gap={24} align="start">
          <Stat weight={1} label="Requests" value="2.41" unit="k/s" delta="+4.2 %" deltaTone="success" spark={[20, 22, 21, 24, 23, 26, 25, 28]} />
          <Stat weight={1} label="p95 latency" value={312} unit="ms" delta="+38 ms" deltaTone="danger" tone="warning" spark={[180, 190, 185, 220, 260, 290, 312]} />
          <Stat weight={1} label="Healthy pods" value={11} unit="of 12" caption="1 pod restarts now" />
        </Row>
      ),
    },
    {
      id: "progress", title: "Progress", uses: ["Progress"], span: 6, note: "0 to 1, as a bar or a ring. The slider drives all three.",
      render: () => (
        <Column gap={12}>
          <Slider id="done" label="value" value={bind("/done")} min={0} max={1} step={0.01} />
          <Progress label="Upload" value={bind("/done")} />
          <Row gap={24}>
            <Progress label="Context" value={bind("/done")} variant="ring" tone="info" />
            <Progress label="Budget" value={bind("/done")} variant="ring" tone="warning" />
          </Row>
        </Column>
      ),
    },
    {
      id: "key-value", title: "KeyValue", uses: ["KeyValue"], span: 6, note: "The facts of one thing.",
      render: () => (
        <KeyValue items={[
          { key: "Image", value: "registry.local/payments-api:2.4.0", mono: true },
          { key: "Zone", value: "eu-central-1a" },
          { key: "Health", value: "Degraded", tone: "warning" },
          { key: "Replicas", value: 3 },
          { key: "Autoscale", value: true },
          { key: "Owner", value: null },
        ]} />
      ),
    },
    {
      id: "table", title: "Table", uses: ["Table"], span: 12, note: "Sort by a title, choose a row, double click it, or use its actions.",
      render: () => (
        <Table rowKey="key" height={170} rows={PODS} selected={bind("/pod")} sort={bind("/sort")}
          columns={[
            { key: "name", title: "Name", kind: "mono", cut: "middle", minWidth: 150 },
            { key: "phase", title: "Status", kind: "status", width: 100, tones: { Running: "success", Pending: "warning", Failed: "danger" } },
            { key: "cpu", title: "CPU", kind: "spark", width: 70 },
            { key: "memory", title: "Memory", kind: "progress", width: 90 },
            { key: "restarts", title: "Restarts", kind: "number", width: 76, align: "end" },
            { key: "age", title: "Age", width: 60, align: "end" },
          ]}
          actions={[{ icon: "scroll-text", label: "Logs", name: "logs" }, { icon: "trash-2", label: "Delete", name: "delete", tone: "danger" }]}
          onRow={log("onRow")} onOpen={log("onOpen")} onAction={log("onAction")} />
      ),
    },
    {
      id: "tree", title: "Tree", uses: ["Tree"], span: 5, note: "Things inside things, with a badge and a detail.",
      render: () => (
        <Tree height={190} selected={bind("/node")} expanded={bind("/open")} onSelect={log("onSelect")} onToggle={log("onToggle")}
          nodes={[
            { id: "crates", label: "crates", icon: "folder", badge: 3, children: [
              { id: "host", label: "kubiq-host", icon: "package", detail: "41 files", tone: "warning", children: [
                { id: "coordinator", label: "coordinator.rs", icon: "file-code", tone: "warning", badge: "M" },
                { id: "reaper", label: "reaper.rs", icon: "file-code" },
              ] },
              { id: "proto", label: "kubiq-proto", icon: "package", detail: "9 files" },
              { id: "ui", label: "kubiq", icon: "package", detail: "212 files" },
            ] },
            { id: "docs", label: "_docs", icon: "folder", children: [{ id: "index", label: "INDEX.md", icon: "file-text" }] },
          ]} />
      ),
    },
    {
      id: "code", title: "Code", uses: ["Code"], span: 7, note: "Text of a language, with its colours.",
      render: () => (
        <Code language="yaml" height={190} text={YAML} />
      ),
    },
    {
      id: "log", title: "Log", uses: ["Log"], span: 12, note: "Lines of a program. `follow` stays at the end.",
      render: () => (
        <Log height={130} follow lines={bind("/lines")} />
      ),
    },
  ],
});
