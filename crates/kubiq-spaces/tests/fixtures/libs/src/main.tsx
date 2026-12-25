import dagre from "dagre";
import { line, curveBasis, arc } from "d3-shape";

const g = new dagre.graphlib.Graph();
g.setGraph({ rankdir: "LR" });
g.setDefaultEdgeLabel(() => ({}));
for (const id of ["a", "b", "c"]) g.setNode(id, { width: 100, height: 40 });
g.setEdge("a", "b");
g.setEdge("a", "c");
dagre.layout(g);
console.log("dagre", g.nodes().map((n: string) => `${n}:${g.node(n).x},${g.node(n).y}`).join(" "));
console.log("d3", line().curve(curveBasis)([[0, 0], [10, 20], [20, 0]]), typeof arc);
