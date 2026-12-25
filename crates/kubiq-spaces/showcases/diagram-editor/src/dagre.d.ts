// The part of dagre that this space uses. The vendored module has no types of its own.
declare module "dagre" {
  interface NodeLabel { width?: number; height?: number; x: number; y: number }
  class Graph {
    constructor(options?: { compound?: boolean; multigraph?: boolean; directed?: boolean });
    setGraph(label: Record<string, unknown>): this;
    setDefaultEdgeLabel(fn: () => object): this;
    setNode(id: string, label: object): this;
    setParent(id: string, parent: string): this;
    setEdge(from: string, to: string, label?: object, name?: string): this;
    node(id: string): NodeLabel;
    nodes(): string[];
  }
  const dagre: { graphlib: { Graph: typeof Graph }; layout(graph: Graph): void; version: string };
  export default dagre;
}
