//! The `graph` source: what the agent writes, checked. No size and no position is here.

use std::collections::{HashMap, HashSet};

use kubiq_archify::tokens::Kind;
use serde_json::{Map, Value};

use crate::json::{clean, only, text, word};
use crate::layout::{Direction, End, Shape};
use crate::model::Mark;
use crate::words::short;

/// Safety limits. Above them the answer is an error.
pub const NODES_MAX: usize = 200;
pub const EDGES_MAX: usize = 400;
pub const GROUPS_MAX: usize = 60;
const GROUP_DEPTH_MAX: usize = 4;
const ID_MAX: usize = 80;
const LABEL_MAX: usize = 100;
const NOTE_MAX: usize = 2000;
const PATH_MAX: usize = 1000;
const STEPS_MAX: usize = 60;
/// The most names in one step.
const STEP_REFS_MAX: usize = 200;

const FIELDS: &[&str] = &["nodes", "groups", "edges", "direction", "shape", "steps"];
const NODE_FIELDS: &[&str] = &["label", "kind", "sublabel", "path", "note", "mark"];
const EDGE_FIELDS: &[&str] = &["from", "to", "label", "mark", "arrow"];
const STEP_FIELDS: &[&str] = &["show", "caption"];
const MARKS: &[&str] = &["new", "changed", "problem"];
const ARROWS: &[&str] = &["end", "both", "none"];

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: String,
    pub label: String,
    pub sublabel: Option<String>,
    pub kind: Option<Kind>,
    pub path: Option<String>,
    pub note: Option<String>,
    pub mark: Option<Mark>,
    pub group: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub name: String,
    pub parent: Option<usize>,
}

/// Which ends of a line have an arrowhead.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Arrow {
    #[default]
    End,
    Both,
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub from: End,
    pub to: End,
    pub label: Option<String>,
    pub mark: Option<Mark>,
    pub arrow: Arrow,
}

/// What one step lights.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lit {
    Node(usize),
    Group(usize),
    Edge(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub show: Vec<Lit>,
    pub caption: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graph {
    pub direction: Option<Direction>,
    pub shape: Shape,
    pub nodes: Vec<Node>,
    pub groups: Vec<Group>,
    pub edges: Vec<Edge>,
    pub steps: Vec<Step>,
}

impl Graph {
    /// The id of a node, or the name of a group.
    pub fn name(&self, end: End) -> &str {
        match end {
            End::Node(node) => &self.nodes[node].id,
            End::Group(group) => &self.groups[group].name,
        }
    }

    /// A group and its parents, from the inside to the outside.
    pub fn parents(&self, group: Option<usize>) -> impl Iterator<Item = usize> {
        std::iter::successors(group, |at| self.groups[*at].parent)
    }

    /// `shapes` is what the layout engines of this build can place.
    pub fn parse(source: &Map<String, Value>, shapes: &[Shape]) -> Result<Self, String> {
        let layouts: Vec<&str> = shapes.iter().map(|shape| shape.id()).collect();
        if layouts.is_empty() {
            return Err("this build has no layout engine for a graph".into());
        }
        only(source, "", FIELDS)?;
        let direction = word(
            source,
            "",
            "direction",
            &Direction::ALL.map(Direction::id),
            Direction::parse,
        )?;
        let shape = word(source, "", "shape", &layouts, Shape::parse)?.unwrap_or_default();
        if !shapes.contains(&shape) {
            return Err(format!(
                "shape: this build has no layout engine for {}. The available layouts are: {}",
                shape.id(),
                layouts.join(", ")
            ));
        }
        let mut graph = Graph {
            direction,
            shape,
            nodes: nodes(source.get("nodes"))?,
            ..Graph::default()
        };
        let mut names: HashMap<String, End> = HashMap::new();
        for (index, node) in graph.nodes.iter().enumerate() {
            if names.insert(node.id.clone(), End::Node(index)).is_some() {
                return Err(format!("nodes.{}: this id is there twice", short(&node.id)));
            }
        }
        graph.read_groups(source.get("groups"), &mut names)?;
        graph.read_edges(source.get("edges"), &names)?;
        graph.read_steps(source.get("steps"), &names)?;
        Ok(graph)
    }

    fn read_groups(
        &mut self,
        value: Option<&Value>,
        names: &mut HashMap<String, End>,
    ) -> Result<(), String> {
        let groups = match value {
            None | Some(Value::Null) => return Ok(()),
            Some(Value::Object(groups)) => groups,
            Some(_) => {
                return Err(
                    "groups: write an object, such as {\"Backend\": [\"api\", \"db\"]}".into(),
                );
            }
        };
        if groups.len() > GROUPS_MAX {
            return Err(format!(
                "groups: there are {}, and the limit is {GROUPS_MAX}",
                groups.len()
            ));
        }
        for name in groups.keys() {
            let shown = clean(name);
            if shown.is_empty() || shown.chars().count() > ID_MAX {
                return Err(format!(
                    "groups: \"{}\" is not a name. Use 1 to {ID_MAX} characters",
                    short(name)
                ));
            }
            let end = End::Group(self.groups.len());
            if names.insert(shown.clone(), end).is_some() {
                return Err(format!(
                    "groups.{}: a node or another group has this name",
                    short(name)
                ));
            }
            self.groups.push(Group {
                name: shown,
                parent: None,
            });
        }
        for (index, (name, members)) in groups.iter().enumerate() {
            let name = short(name);
            let members = members
                .as_array()
                .filter(|members| !members.is_empty())
                .ok_or_else(|| format!("groups.{name}: write a list with at least one node id"))?;
            for member in members {
                let id = member.as_str().map(str::trim).unwrap_or_default();
                let held = match names.get(id) {
                    Some(End::Node(node)) => &mut self.nodes[*node].group,
                    Some(End::Group(group)) => &mut self.groups[*group].parent,
                    None => {
                        return Err(format!(
                            "groups.{name}: {} is not a node or a group. {}",
                            short(&member.to_string()),
                            self.known(false)
                        ));
                    }
                };
                match *held {
                    Some(other) if other != index => {
                        return Err(format!(
                            "groups.{name}: \"{}\" is also in \"{}\". Put it in one group",
                            short(id),
                            self.groups[other].name
                        ));
                    }
                    _ => *held = Some(index),
                }
            }
        }
        for (index, group) in self.groups.iter().enumerate() {
            let depth = self
                .parents(Some(index))
                .take(self.groups.len() + 1)
                .count();
            if depth > self.groups.len() {
                return Err(format!(
                    "groups.{}: this group is inside itself",
                    group.name
                ));
            }
            if depth > GROUP_DEPTH_MAX {
                return Err(format!(
                    "groups.{}: it is {depth} levels deep, and the limit is {GROUP_DEPTH_MAX}",
                    group.name
                ));
            }
        }
        Ok(())
    }

    fn read_edges(
        &mut self,
        value: Option<&Value>,
        names: &HashMap<String, End>,
    ) -> Result<(), String> {
        let edges = match value {
            None | Some(Value::Null) => return Ok(()),
            Some(Value::Array(edges)) => edges,
            Some(_) => return Err("edges: write a list, such as [\"ui -> api: call\"]".into()),
        };
        if edges.len() > EDGES_MAX {
            return Err(format!(
                "edges: there are {}, and the limit is {EDGES_MAX}. Draw a smaller part",
                edges.len()
            ));
        }
        for (index, value) in edges.iter().enumerate() {
            let at = format!("edges[{index}]");
            let edge = match value {
                Value::String(line) => self.edge_line(&at, line, names)?,
                Value::Object(map) => self.edge_object(&at, map, names)?,
                _ => {
                    return Err(format!(
                        "{at}: write \"from -> to: label\", or an object with {}",
                        EDGE_FIELDS.join(", ")
                    ));
                }
            };
            self.check_ends(&at, &edge)?;
            self.edges.push(edge);
        }
        Ok(())
    }

    /// `a -> b: label`, `a <-> b` or `a -- b`.
    fn edge_line(
        &self,
        at: &str,
        line: &str,
        names: &HashMap<String, End>,
    ) -> Result<Edge, String> {
        let Some((from, arrow, rest)) = split(line) else {
            return Err(format!(
                "{at}: \"{}\" has no arrow. Write \"from -> to: label\", \"a <-> b\" or \"a -- b\"",
                short(line)
            ));
        };
        let from = self.end(at, from, names)?;
        // An id can hold a colon, so the longest id that is known wins.
        // The part after the limit cannot be in an id.
        let head = match rest.char_indices().nth(ID_MAX + 1) {
            Some((end, _)) => &rest[..end],
            None => rest,
        };
        let cuts = std::iter::once(rest.len()).chain(head.rmatch_indices(':').map(|(at, _)| at));
        for cut in cuts {
            if let Some(to) = names.get(rest[..cut].trim()) {
                let label = clean(rest[cut..].trim_start_matches(':'));
                return Ok(Edge {
                    from,
                    to: *to,
                    label: self.edge_label(at, label)?,
                    mark: None,
                    arrow,
                });
            }
        }
        let to = rest.split(':').next().unwrap_or_default();
        if split(to).is_some() {
            return Err(format!(
                "{at}: \"{}\" has two arrows. Write one edge in each text",
                short(line)
            ));
        }
        self.end(at, to, names).map(|to| Edge {
            from,
            to,
            label: None,
            mark: None,
            arrow,
        })
    }

    fn edge_label(&self, at: &str, label: String) -> Result<Option<String>, String> {
        let count = label.chars().count();
        if count > LABEL_MAX {
            return Err(format!(
                "{at}: the label has {count} characters, and the limit is {LABEL_MAX}"
            ));
        }
        Ok(Some(label).filter(|label| !label.is_empty()))
    }

    fn edge_object(
        &self,
        at: &str,
        map: &Map<String, Value>,
        names: &HashMap<String, End>,
    ) -> Result<Edge, String> {
        only(map, at, EDGE_FIELDS)?;
        let end = |key: &str| {
            let at = format!("{at}.{key}");
            match map.get(key) {
                Some(Value::String(id)) => self.end(&at, id, names),
                _ => Err(format!(
                    "{at}: write the id of a node. {}",
                    self.known(true)
                )),
            }
        };
        Ok(Edge {
            from: end("from")?,
            to: end("to")?,
            label: text(map, at, "label", LABEL_MAX)?,
            mark: word(map, at, "mark", MARKS, mark)?,
            arrow: word(map, at, "arrow", ARROWS, |it| match it {
                "end" => Some(Arrow::End),
                "both" => Some(Arrow::Both),
                "none" => Some(Arrow::None),
                _ => None,
            })?
            .unwrap_or_default(),
        })
    }

    fn end(&self, at: &str, id: &str, names: &HashMap<String, End>) -> Result<End, String> {
        names.get(id.trim()).copied().ok_or_else(|| {
            format!(
                "{at}: \"{}\" is not a node. {}",
                short(id.trim()),
                self.known(true)
            )
        })
    }

    /// A group cannot have an edge to itself or to its own content.
    fn check_ends(&self, at: &str, edge: &Edge) -> Result<(), String> {
        let around = |outer: End, inner: End| match (outer, inner) {
            (End::Group(group), End::Node(node)) => self
                .parents(self.nodes[node].group)
                .any(|parent| parent == group),
            (End::Group(group), End::Group(inner)) => {
                self.parents(Some(inner)).any(|parent| parent == group)
            }
            _ => false,
        };
        if around(edge.from, edge.to) || around(edge.to, edge.from) {
            return Err(format!(
                "{at}: \"{}\" and \"{}\" are one inside the other. Join two nodes",
                self.name(edge.from),
                self.name(edge.to)
            ));
        }
        Ok(())
    }

    fn read_steps(
        &mut self,
        value: Option<&Value>,
        names: &HashMap<String, End>,
    ) -> Result<(), String> {
        let steps = match value {
            None | Some(Value::Null) => return Ok(()),
            Some(Value::Array(steps)) => steps,
            Some(_) => return Err("steps: write a list, such as [\"ui\", \"ui -> api\"]".into()),
        };
        if steps.len() > STEPS_MAX {
            return Err(format!(
                "steps: there are {}, and the limit is {STEPS_MAX}",
                steps.len()
            ));
        }
        for (index, value) in steps.iter().enumerate() {
            let at = format!("steps[{index}]");
            let mut caption = None;
            let show = match value {
                Value::Object(map) => {
                    only(map, &at, STEP_FIELDS)?;
                    caption = text(map, &at, "caption", NOTE_MAX)?;
                    map.get("show").unwrap_or(&Value::Null)
                }
                other => other,
            };
            let count = show.as_array().map_or(0, Vec::len);
            if count > STEP_REFS_MAX {
                return Err(format!(
                    "{at}: it has {count} names, and the limit is {STEP_REFS_MAX}. Name a group"
                ));
            }
            let refs: Vec<&str> = match show {
                Value::String(one) => vec![one],
                Value::Array(many) => many.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            let whole = show.as_array().is_none_or(|many| many.len() == refs.len());
            if refs.is_empty() || !whole {
                return Err(format!(
                    "{at}: name nodes and edges, such as \"ui\" or [\"ui\", \"ui -> api\"]"
                ));
            }
            let (mut lit, mut seen) = (Vec::new(), HashSet::new());
            for name in refs {
                let found = self.lit(&at, name, names)?;
                lit.extend(found.into_iter().filter(|it| seen.insert(*it)));
            }
            self.steps.push(Step { show: lit, caption });
        }
        Ok(())
    }

    fn lit(&self, at: &str, name: &str, names: &HashMap<String, End>) -> Result<Vec<Lit>, String> {
        match names.get(name.trim()) {
            Some(End::Node(node)) => return Ok(vec![Lit::Node(*node)]),
            Some(End::Group(group)) => return Ok(vec![Lit::Group(*group)]),
            None => {}
        }
        if split(name).is_none() {
            return Err(format!(
                "{at}: \"{}\" is not a node or an edge. {}",
                short(name),
                self.known(true)
            ));
        }
        let wanted = self.edge_line(at, name, names)?;
        let found: Vec<Lit> = (0..self.edges.len())
            .filter(|index| {
                let edge = &self.edges[*index];
                let same = (edge.from, edge.to) == (wanted.from, wanted.to)
                    || edge.arrow != Arrow::End && (edge.to, edge.from) == (wanted.from, wanted.to);
                same && (wanted.label.is_none() || wanted.label == edge.label)
            })
            .map(Lit::Edge)
            .collect();
        if found.is_empty() {
            return Err(format!("{at}: \"{}\" is not in edges", short(name)));
        }
        Ok(found)
    }

    /// The names that an edge can use, for an error.
    fn known(&self, ends: bool) -> String {
        let names = self.nodes.iter().map(|node| node.id.as_str());
        let groups = self.groups.iter().map(|group| group.name.as_str());
        let all: Vec<&str> = names.chain(groups).collect();
        let word = if ends { "Use one of" } else { "The names are" };
        let shown = all.iter().take(20).copied().collect::<Vec<_>>().join(", ");
        match all.len().saturating_sub(20) {
            0 => format!("{word} {shown}"),
            more => format!("{word} {shown} and {more} more"),
        }
    }
}

/// The left side, the arrow and the right side of an edge text.
fn split(line: &str) -> Option<(&str, Arrow, &str)> {
    let arrows = [
        ("<->", Arrow::Both),
        ("<-->", Arrow::Both),
        ("-->", Arrow::End),
        ("->", Arrow::End),
        ("--", Arrow::None),
    ];
    arrows
        .iter()
        .filter_map(|(sign, arrow)| Some((line.find(sign)?, *sign, *arrow)))
        .min_by_key(|(at, sign, _)| (*at, std::cmp::Reverse(sign.len())))
        .map(|(at, sign, arrow)| (&line[..at], arrow, line[at + sign.len()..].trim()))
}

fn mark(id: &str) -> Option<Mark> {
    match id {
        "new" => Some(Mark::New),
        "changed" => Some(Mark::Changed),
        "problem" => Some(Mark::Problem),
        _ => None,
    }
}

fn nodes(value: Option<&Value>) -> Result<Vec<Node>, String> {
    let shape =
        "nodes: write an object, such as {\"api\": {\"label\": \"API\", \"kind\": \"backend\"}}";
    let Some(Value::Object(nodes)) = value else {
        return Err(shape.into());
    };
    if nodes.is_empty() {
        return Err(shape.into());
    }
    if nodes.len() > NODES_MAX {
        return Err(format!(
            "nodes: there are {}, and the limit is {NODES_MAX}. Draw a smaller part, or join nodes",
            nodes.len()
        ));
    }
    nodes.iter().map(|(id, value)| node(id, value)).collect()
}

fn node(key: &str, value: &Value) -> Result<Node, String> {
    let at = format!("nodes.{}", short(key));
    let id = clean(key);
    if id.is_empty() || id.chars().count() > ID_MAX || id.contains('\n') || split(&id).is_some() {
        return Err(format!(
            "{at}: \"{}\" is not an id. Use 1 to {ID_MAX} characters, without \"->\" and \"--\"",
            short(key)
        ));
    }
    let mut node = Node {
        label: id.clone(),
        id,
        sublabel: None,
        kind: None,
        path: None,
        note: None,
        mark: None,
        group: None,
    };
    match value {
        Value::String(_) => {
            let map = Map::from_iter([("label".to_string(), value.clone())]);
            if let Some(label) = text(&map, &at, "label", LABEL_MAX)? {
                node.label = label;
            }
        }
        Value::Object(map) => {
            only(map, &at, NODE_FIELDS)?;
            if let Some(label) = text(map, &at, "label", LABEL_MAX)? {
                node.label = label;
            }
            node.sublabel = text(map, &at, "sublabel", LABEL_MAX)?;
            node.kind = word(map, &at, "kind", &Kind::ALL.map(Kind::as_str), Kind::parse)?;
            node.path = text(map, &at, "path", PATH_MAX)?;
            node.note = text(map, &at, "note", NOTE_MAX)?;
            node.mark = word(map, &at, "mark", MARKS, mark)?;
        }
        _ => {
            return Err(format!(
                "{at}: write a label, or an object with {}",
                NODE_FIELDS.join(", ")
            ));
        }
    }
    Ok(node)
}
