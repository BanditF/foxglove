//! Neutral conversation graph: nodes with an optional parent, no provider or UI types. A fork is
//! just a second child of an earlier node, so every branch shares its ancestors unchanged.

pub type NodeId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
        }
    }

    pub fn parse(s: &str) -> Option<Role> {
        Some(match s {
            "system" => Role::System,
            "user" => Role::User,
            "assistant" => Role::Assistant,
            "tool" => Role::Tool,
            _ => return None,
        })
    }

    fn tag(self) -> u8 {
        match self {
            Role::System => 1,
            Role::User => 2,
            Role::Assistant => 3,
            Role::Tool => 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub role: Role,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphError {
    UnknownNode(NodeId),
}

impl std::fmt::Display for GraphError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GraphError::UnknownNode(n) => write!(f, "graph: no node {n}"),
        }
    }
}

impl std::error::Error for GraphError {}

/// Append-only: nodes are never changed or removed, and a node's id is its position.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Graph {
    nodes: Vec<Node>,
}

impl Graph {
    pub fn new() -> Graph {
        Graph::default()
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn get(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(usize::try_from(id).ok()?)
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// The id the next pushed node will get.
    pub fn next_id(&self) -> NodeId {
        self.nodes.len() as NodeId
    }

    pub fn check_parent(&self, parent: Option<NodeId>) -> Result<(), GraphError> {
        match parent {
            Some(p) if self.get(p).is_none() => Err(GraphError::UnknownNode(p)),
            _ => Ok(()),
        }
    }

    pub fn push(
        &mut self,
        parent: Option<NodeId>,
        role: Role,
        text: impl Into<String>,
    ) -> Result<NodeId, GraphError> {
        self.check_parent(parent)?;
        let id = self.next_id();
        self.nodes.push(Node {
            id,
            parent,
            role,
            text: text.into(),
        });
        Ok(id)
    }

    pub fn children(&self, id: NodeId) -> Vec<NodeId> {
        self.nodes
            .iter()
            .filter(|n| n.parent == Some(id))
            .map(|n| n.id)
            .collect()
    }

    /// Root-to-`leaf` node ids.
    pub fn path(&self, leaf: NodeId) -> Result<Vec<NodeId>, GraphError> {
        let mut out = Vec::new();
        let mut cur = Some(leaf);
        while let Some(id) = cur {
            let n = self.get(id).ok_or(GraphError::UnknownNode(id))?;
            out.push(id);
            cur = n.parent;
        }
        out.reverse();
        Ok(out)
    }

    /// Canonical bytes of the root-to-`leaf` path. A branch's bytes begin with its ancestor's
    /// bytes exactly, which is what a provider prompt cache needs from a fork.
    pub fn prefix_bytes(&self, leaf: NodeId) -> Result<Vec<u8>, GraphError> {
        let mut out = Vec::new();
        for id in self.path(leaf)? {
            let n = &self.nodes[id as usize];
            out.extend_from_slice(&n.id.to_le_bytes());
            out.push(n.role.tag());
            out.extend_from_slice(&(n.text.len() as u64).to_le_bytes());
            out.extend_from_slice(n.text.as_bytes());
        }
        Ok(out)
    }
}
