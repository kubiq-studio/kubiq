import type { Pod } from "../sim";
import type { Tone } from "kubiq";

export function phaseTone(p: Pod): Tone {
  switch (p.phase) {
    case "Running": return p.ready ? "success" : "warning";
    case "CrashLoopBackOff": case "Error": case "Evicted": return "danger";
    case "Pending": return "warning";
    case "ContainerCreating": return "info";
    default: return "muted";
  }
}

export const phaseCell = (p: Pod) => ({
  text: p.phase,
  tone: phaseTone(p),
  busy: p.phase === "ContainerCreating" || p.phase === "Pending" || p.phase === "Terminating" || (p.phase === "Running" && !p.ready),
});
