//! Five numbers of the engine, on Linux: start until ready, the tick of `showcases/observability`,
//! an event round trip, the memory of one instance and the time of a reload.
//!
//! It uses the public API of the host only, so the same file measures any build of it.
//! `cargo run -p kubiq-spaces --example bench [-- --thread]`. `--thread` runs each runtime on a
//! thread of this process, where the build has such a mode.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kubiq_spaces::host::{self, Client, HostOptions, Policy};
use kubiq_spaces::proto::{Event, Request};

const WAIT: Duration = Duration::from_secs(60);

fn wait(client: &Client, mut want: impl FnMut(&Event) -> bool) -> Event {
    let end = Instant::now() + WAIT;
    loop {
        let event = client.rx.recv_deadline(end).expect("no event in time");
        if let Event::Crashed { reason, .. } = &event {
            panic!("crashed: {reason}");
        }
        if want(&event) {
            return event;
        }
    }
}

/// This process and every process below it.
fn tree() -> Vec<u32> {
    let me = std::process::id();
    let mut parents = Vec::new();
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let stat = std::fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
        let ppid = stat
            .rsplit_once(") ")
            .and_then(|(_, rest)| rest.split(' ').nth(1)?.parse::<u32>().ok());
        parents.push((pid, ppid.unwrap_or(0)));
    }
    let mut all = vec![me];
    let mut at = 0;
    while at < all.len() {
        let parent = all[at];
        all.extend(
            parents
                .iter()
                .filter(|(_, p)| *p == parent)
                .map(|(c, _)| *c),
        );
        at += 1;
    }
    all
}

/// Proportional memory of the tree, in KiB.
fn pss() -> u64 {
    let mut sum = 0;
    for pid in tree() {
        let text = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).unwrap_or_default();
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("Pss:") {
                sum += rest
                    .trim()
                    .trim_end_matches("kB")
                    .trim()
                    .parse::<u64>()
                    .unwrap_or(0);
            }
        }
    }
    sum
}

/// Processor time of the tree, in milliseconds. A process that ended is not in it.
fn cpu() -> f64 {
    let mut ticks = 0u64;
    for pid in tree() {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        if let Some((_, rest)) = stat.rsplit_once(") ") {
            let f: Vec<&str> = rest.split(' ').collect();
            ticks += f.get(11).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            ticks += f.get(12).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        }
    }
    ticks as f64 * 10.
}

fn line(name: &str, unit: &str, mut values: Vec<f64>) {
    values.sort_by(|a, b| a.total_cmp(b));
    let at = |q: f64| values[((values.len() - 1) as f64 * q).round() as usize];
    println!(
        "{name:<34} n={:<5} min {:>9.3}  median {:>9.3}  p95 {:>9.3}  max {:>9.3}  {unit}",
        values.len(),
        at(0.),
        at(0.5),
        at(0.95),
        at(1.)
    );
}

fn open(client: &Client, instance: u64, path: &Path) -> Duration {
    let began = Instant::now();
    let path = path.to_string_lossy().into_owned();
    client
        .tx
        .send(Request::Open {
            instance,
            path,
            project: None,
        })
        .unwrap();
    wait(
        client,
        |e| matches!(e, Event::Ready { instance: i, .. } if *i == instance),
    );
    began.elapsed()
}

fn close(client: &Client, instance: u64) -> Duration {
    let began = Instant::now();
    client.tx.send(Request::Close { instance }).unwrap();
    wait(
        client,
        |e| matches!(e, Event::Closed { instance: i } if *i == instance),
    );
    began.elapsed()
}

const PING: &str = r#"
import { ui, commands } from "kubiq";
import { Column, Text, Table } from "kubiq/a2ui";
let n = 0;
const rows = (k: number) => Array.from({ length: 300 }, (_, i) => ({ id: `r${i}`, label: `Row ${i} of turn ${k} with some words in it` }));
const form = ui.a2ui<{ k: number }>("form", { k: 0 });
form.render(() => (
  <Column>
    <Text text={`turn ${form.model.k}`} />
    <Table rowKey="id" columns={[{ key: "id", title: "Id" }, { key: "label", title: "Label" }]} rows={rows(form.model.k)} />
  </Column>
));
commands.add({ id: "ping", title: "Ping", run: () => ui.status([{ id: "n", text: String(++n) }]) });
commands.add({ id: "big", title: "Big", run: () => { form.set("/k", ++n); ui.status([{ id: "n", text: String(n) }]); } });
"#;

fn main() {
    kubiq_spaces::worker::main_if_worker();
    let thread = std::env::args().any(|a| a == "--thread");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(".");
    let observability = root.join("showcases/observability");
    let data = std::env::temp_dir().join(format!("spaces-bench-{}", std::process::id()));
    let mut options = HostOptions::new(&data);
    options.grants = Policy::AllowAll;
    options.watch = false;
    configure(&mut options, thread);
    let client = host::spawn(options);

    // Start until ready. The first one also compiles the SDK, so it is apart.
    let first = open(&client, 1, &observability);
    close(&client, 1);
    println!(
        "first start, with the SDK compile     {:>9.3} ms",
        first.as_secs_f64() * 1e3
    );
    let (mut starts, mut closes) = (Vec::new(), Vec::new());
    for i in 0..25 {
        starts.push(open(&client, 10 + i, &observability).as_secs_f64() * 1e3);
        closes.push(close(&client, 10 + i).as_secs_f64() * 1e3);
    }
    line("start until ready", "ms", starts);
    line("close until closed", "ms", closes);

    // Reload.
    open(&client, 2, &observability);
    let mut reloads = Vec::new();
    for _ in 0..20 {
        let began = Instant::now();
        client.tx.send(Request::Reload { instance: 2 }).unwrap();
        wait(&client, |e| matches!(e, Event::Ready { reload: true, .. }));
        reloads.push(began.elapsed().as_secs_f64() * 1e3);
    }
    line("reload until ready", "ms", reloads);

    // The tick: the longest step of each second, and the processor time of the whole tree.
    let (began, cpu0) = (Instant::now(), cpu());
    let (mut longest, mut bytes, mut ticks) = (Vec::new(), 0usize, 0u32);
    while began.elapsed() < Duration::from_secs(15) {
        match client.rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Event::Stats { stats, .. }) => longest.push(stats.longest_us as f64 / 1e3),
            Ok(Event::A2ui { envelope, .. }) => bytes += envelope.to_string().len(),
            Ok(Event::Canvas { .. }) => ticks += 1,
            _ => {}
        }
    }
    let _ = ticks;
    let used = cpu() - cpu0;
    line("tick, longest step each second", "ms", longest);
    println!(
        "tick, processor of the tree          {:>9.3} ms each second, {} KiB of forms each second",
        used / began.elapsed().as_secs_f64(),
        bytes / 1024 / 15
    );
    close(&client, 2);

    // Round trips.
    let ping = data.join("ping-space");
    std::fs::create_dir_all(ping.join("src")).unwrap();
    std::fs::write(ping.join("space.toml"), "manifest = 1\n[space]\nid = \"bench.ping\"\nname = \"Ping\"\nversion = \"1.0.0\"\napi = \"0.1\"\nentry = \"src/main.tsx\"\n").unwrap();
    std::fs::write(ping.join("src/main.tsx"), PING).unwrap();
    open(&client, 3, &ping);
    for (id, n) in [("ping", 3000), ("big", 300)] {
        let mut trips = Vec::new();
        for _ in 0..n {
            let began = Instant::now();
            let request = Request::Command {
                instance: 3,
                id: id.into(),
            };
            client.tx.send(request).unwrap();
            wait(&client, |e| matches!(e, Event::Status { .. }));
            trips.push(began.elapsed().as_secs_f64() * 1e6);
        }
        line(&format!("round trip, `{id}`"), "us", trips);
    }
    close(&client, 3);

    // Memory.
    std::thread::sleep(Duration::from_millis(500));
    let before = pss();
    const N: u64 = 8;
    for i in 0..N {
        open(&client, 100 + i, &observability);
    }
    std::thread::sleep(Duration::from_secs(3));
    let after = pss();
    println!(
        "memory of one instance               {:>9.1} MiB (proportional, {N} instances, {} MiB before)",
        (after - before) as f64 / N as f64 / 1024.,
        before / 1024
    );
    for i in 0..N {
        close(&client, 100 + i);
    }
    drop(client);
    let _ = std::fs::remove_dir_all(PathBuf::from(&data));
}

fn configure(options: &mut HostOptions, thread: bool) {
    options.worker = match thread {
        true => host::WorkerMode::Thread,
        false => host::WorkerMode::Process,
    };
}
