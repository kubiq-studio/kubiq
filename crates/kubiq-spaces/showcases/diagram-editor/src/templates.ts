// Three diagrams to start from. Pure: no `kubiq` import. A template has no places: the
// auto-layout puts it on the board, in the direction the template names.

import { formOf, type Diagram, type Form, type Tone, type Shape, type Link, type Frame, type Direction } from "./model";

export interface Template { id: string; title: string; icon: string; text: string; build(): Diagram }

function builder(name: string, direction: Direction) {
  const shapes: Shape[] = [];
  const links: Link[] = [];
  const frames: Frame[] = [];
  return {
    frame(id: string, title: string, tone: Tone = "default") { frames.push({ id, title, tone }); },
    shape(id: string, form: Form, label: string, more: Partial<Shape> = {}) {
      const f = formOf(form);
      shapes.push({ id, form, label, x: 0, y: 0, w: f.w, h: f.h, note: "", tone: "default", filled: false, frame: null, ...more });
    },
    link(from: string, to: string, label = "", more: Partial<Link> = {}) {
      links.push({
        id: `l_${from}_${to}`, from, to, label, tone: "default", route: "curve", dash: "solid", arrow: "end", fromSide: "auto", toSide: "auto", ...more,
      });
    },
    done(): Diagram { return { name, direction, next: 100, shapes, links, frames }; },
  };
}

function checkout(): Diagram {
  const b = builder("Checkout flow", "TB");
  b.shape("start", "round", "Open cart", { tone: "success", filled: true });
  b.shape("signed", "diamond", "Signed in?", { tone: "accent" });
  b.shape("login", "rect", "Sign in or guest");
  b.shape("address", "rect", "Shipping address");
  b.shape("stock", "diamond", "In stock?", { tone: "accent" });
  b.shape("backorder", "rect", "Offer back order", { tone: "warning" });
  b.shape("pay", "rect", "Take payment");
  b.shape("ok", "diamond", "Payment accepted?", { tone: "accent" });
  b.shape("retry", "rect", "Show the reason", { tone: "danger" });
  b.shape("order", "rect", "Create order");
  b.shape("orders", "cylinder", "Orders", { tone: "chart-3", filled: true, w: 110, h: 80 });
  b.shape("mail", "hexagon", "Email queue", { tone: "chart-2" });
  b.shape("end", "round", "Confirmation", { tone: "success", filled: true });
  b.shape("hint", "note", "Retry limit", { note: "Three failed payments lock the cart for ten minutes.", tone: "warning", w: 190, h: 86 });
  b.link("start", "signed");
  b.link("signed", "login", "no", { dash: "dashed" });
  b.link("signed", "address", "yes", { tone: "success" });
  b.link("login", "address");
  b.link("address", "stock");
  b.link("stock", "backorder", "no", { dash: "dashed" });
  b.link("stock", "pay", "yes", { tone: "success" });
  b.link("backorder", "pay");
  b.link("pay", "ok");
  b.link("ok", "retry", "no", { tone: "danger", dash: "dashed" });
  b.link("retry", "pay", "again", { tone: "danger" });
  b.link("ok", "order", "yes", { tone: "success" });
  b.link("order", "orders", "write", { route: "elbow" });
  b.link("order", "mail", "publish", { dash: "dotted" });
  b.link("order", "end");
  b.link("hint", "retry", "", { dash: "dotted", arrow: "none", tone: "warning" });
  return b.done();
}

function platform(): Diagram {
  const b = builder("Web platform", "LR");
  b.frame("edge", "Edge", "info");
  b.frame("app", "Application", "accent");
  b.frame("data", "Data", "chart-3");
  b.shape("user", "ellipse", "Browser");
  b.shape("mobile", "ellipse", "Mobile app");
  b.shape("cdn", "card", "CDN", { w: 160, note: "static assets", frame: "edge", tone: "info" });
  b.shape("lb", "card", "Load balancer", { w: 160, note: "TLS, rate limit", frame: "edge", tone: "info" });
  b.shape("web", "card", "web", { w: 160, note: "Next.js, 3 pods", frame: "app", tone: "accent" });
  b.shape("api", "card", "api", { w: 160, note: "Rust, 6 pods", frame: "app", tone: "accent" });
  b.shape("auth", "card", "auth", { w: 160, note: "OIDC", frame: "app", tone: "accent" });
  b.shape("worker", "card", "worker", { w: 160, note: "jobs, 2 pods", frame: "app", tone: "accent" });
  b.shape("pg", "cylinder", "postgres", { frame: "data", tone: "chart-3", filled: true });
  b.shape("redis", "cylinder", "redis", { frame: "data", tone: "chart-3" });
  b.shape("queue", "hexagon", "jobs", { frame: "data", tone: "chart-2", filled: true });
  b.shape("blob", "cylinder", "object store", { frame: "data", tone: "chart-3" });
  b.shape("mailer", "ellipse", "Mail provider", { tone: "muted" });
  b.link("user", "cdn", "https");
  b.link("user", "lb", "https");
  b.link("mobile", "lb", "https");
  b.link("cdn", "blob", "origin", { dash: "dashed" });
  b.link("lb", "web");
  b.link("lb", "api", "/api");
  b.link("lb", "auth", "/login");
  b.link("web", "redis", "sessions", { dash: "dashed" });
  b.link("api", "pg", "sql");
  b.link("api", "redis", "cache", { dash: "dashed" });
  b.link("api", "queue", "enqueue");
  b.link("auth", "pg");
  b.link("worker", "queue", "consume", { tone: "chart-2" });
  b.link("worker", "blob", "exports");
  b.link("queue", "mailer", "smtp", { dash: "dotted" });
  return b.done();
}

function lifecycle(): Diagram {
  const b = builder("Order lifecycle", "TB");
  b.shape("new", "round", "Created", { tone: "info", filled: true });
  b.shape("paid", "round", "Paid", { tone: "accent" });
  b.shape("packed", "round", "Packed", { tone: "accent" });
  b.shape("shipped", "round", "Shipped", { tone: "accent" });
  b.shape("done", "round", "Delivered", { tone: "success", filled: true });
  b.shape("cancelled", "round", "Cancelled", { tone: "danger" });
  b.shape("returned", "round", "Returned", { tone: "warning" });
  b.shape("refunded", "round", "Refunded", { tone: "danger", filled: true });
  b.shape("rule", "note", "Rule", { note: "A cancel after packing is a return.", w: 180, h: 76, tone: "warning" });
  b.link("new", "paid", "pay");
  b.link("new", "cancelled", "expire", { dash: "dashed", tone: "danger" });
  b.link("paid", "packed", "pick");
  b.link("paid", "cancelled", "cancel", { dash: "dashed", tone: "danger" });
  b.link("packed", "shipped", "hand over");
  b.link("shipped", "done", "deliver", { tone: "success" });
  b.link("shipped", "returned", "refuse", { dash: "dashed", tone: "warning" });
  b.link("done", "returned", "return", { dash: "dashed", tone: "warning" });
  b.link("returned", "refunded", "inspect");
  b.link("cancelled", "refunded", "refund");
  b.link("rule", "packed", "", { dash: "dotted", arrow: "none", tone: "warning" });
  return b.done();
}

export const TEMPLATES: Template[] = [
  { id: "checkout", title: "Checkout flow", icon: "workflow", text: "A flowchart with three decisions", build: checkout },
  { id: "platform", title: "Web platform", icon: "network", text: "An architecture in three groups", build: platform },
  { id: "lifecycle", title: "Order lifecycle", icon: "git-compare-arrows", text: "A state machine", build: lifecycle },
];
