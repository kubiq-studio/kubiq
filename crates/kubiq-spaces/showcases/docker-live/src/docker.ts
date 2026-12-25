// The real source: the `docker` program behind the permissions of space.toml.

import { proc, type PowerError } from "kubiq";
import { DockerProblem, type Source, type Verb } from "./model";
import { container, image, logLine, problem, rows, usage } from "./parse";

/** The program did not run, or not to its end. The code says why. */
function refused(e: PowerError): DockerProblem {
  const why = e.code === "denied" ? "denied" : e.code === "not-found" ? "missing" : "failed";
  return new DockerProblem(why, e.message);
}

async function run(name: string, args: string[]): Promise<{ stdout: string; stderr: string }> {
  const out = await proc.exec(`docker-${name}`, args).catch((e) => { throw refused(e); });
  if (out.code !== 0) throw problem(out.stderr || out.stdout);
  return out;
}

export const docker: Source = {
  kind: "docker",
  async open() {
    const { stdout } = await run("version", ["version", "--format", "json"]);
    const server = (rows(stdout)[0] as any)?.Server;
    if (!server) throw new DockerProblem("stopped", "The Docker client answered and the daemon did not.");
    return `Docker ${server.Version}, ${server.Os}/${server.Arch}`;
  },
  containers: async () => rows((await run("ps", ["ps", "--all", "--no-trunc", "--format", "json"])).stdout).map(container),
  images: async () => rows((await run("images", ["images", "--format", "json"])).stdout).map(image),
  usage: async () => rows((await run("stats", ["stats", "--no-stream", "--no-trunc", "--format", "json"])).stdout).map(usage),
  follow(id, lines, more) {
    const program = proc.spawn("docker-logs", ["logs", "--timestamps", "--follow", "--tail", String(lines), id]);
    let last = "";
    program.onLines((got) => {
      last = got[got.length - 1]!.text;
      more(got.filter((l) => l.text).map((l) => logLine(l.text)));
    });
    return {
      stop: program.kill,
      done: program.done.then(({ code, killed }) => { if (code !== 0 && !killed) throw problem(last); }, (e) => { throw refused(e); }),
    };
  },
  async act(verb: Verb, id) { await run(verb, [verb, id]); },
};
