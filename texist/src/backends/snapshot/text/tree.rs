//! Persistent AVL tree. Only leaves own text and every branch has two children.

use super::{Arc, ChunkCounts, SnapshotSlot, Summary};

type Link = Arc<Node>;

pub(super) struct Node {
    pub(super) data: Data,
    pub(super) counts: ChunkCounts,
    height: u8,
    leaves: usize,
}

pub(super) enum Data {
    Leaf(Arc<SnapshotSlot>),
    Branch(Link, Link),
}

impl Node {
    pub(super) fn leaf(slot: Arc<SnapshotSlot>) -> Link {
        Arc::new(Self {
            counts: slot.counts,
            data: Data::Leaf(slot),
            height: 1,
            leaves: 1,
        })
    }

    fn branch(left: Link, right: Link) -> Link {
        Arc::new(Self {
            counts: left.counts.combine(&right.counts),
            height: left.height.max(right.height) + 1,
            leaves: left.leaves + right.leaves,
            data: Data::Branch(left, right),
        })
    }

    fn children(&self) -> (&Link, &Link) {
        match &self.data {
            Data::Branch(left, right) => (left, right),
            Data::Leaf(_) => unreachable!("only branches have children"),
        }
    }

    pub(super) fn build(slots: &[Arc<SnapshotSlot>]) -> Option<Link> {
        match slots {
            [] => None,
            [slot] => Some(Self::leaf(slot.clone())),
            _ => {
                let (left, right) = slots.split_at(slots.len() / 2);
                Some(Self::branch(
                    Self::build(left).unwrap(),
                    Self::build(right).unwrap(),
                ))
            }
        }
    }

    pub(super) fn replace_slot(&self, index: usize, slot: Arc<SnapshotSlot>) -> Link {
        match &self.data {
            Data::Leaf(_) => {
                debug_assert_eq!(index, 0);
                Self::leaf(slot)
            }
            Data::Branch(left, right) if index < left.leaves => {
                Self::branch(left.replace_slot(index, slot), right.clone())
            }
            Data::Branch(left, right) => {
                Self::branch(left.clone(), right.replace_slot(index - left.leaves, slot))
            }
        }
    }

    pub(super) fn join(left: Option<Link>, right: Option<Link>) -> Option<Link> {
        match (left, right) {
            (Some(left), Some(right)) => Some(Self::join_nodes(left, right)),
            (left, right) => left.or(right),
        }
    }

    fn join_nodes(left: Link, right: Link) -> Link {
        if left.height > right.height + 1 {
            let (outer, inner) = left.children();
            Self::balance(outer.clone(), Self::join_nodes(inner.clone(), right))
        } else if right.height > left.height + 1 {
            let (inner, outer) = right.children();
            Self::balance(Self::join_nodes(left, inner.clone()), outer.clone())
        } else {
            Self::branch(left, right)
        }
    }

    fn balance(left: Link, right: Link) -> Link {
        if left.height > right.height + 1 {
            let (outer, inner) = left.children();
            if outer.height >= inner.height {
                Self::branch(outer.clone(), Self::branch(inner.clone(), right))
            } else {
                let (a, b) = inner.children();
                Self::branch(
                    Self::branch(outer.clone(), a.clone()),
                    Self::branch(b.clone(), right),
                )
            }
        } else if right.height > left.height + 1 {
            let (inner, outer) = right.children();
            if outer.height >= inner.height {
                Self::branch(Self::branch(left, inner.clone()), outer.clone())
            } else {
                let (a, b) = inner.children();
                Self::branch(
                    Self::branch(left, a.clone()),
                    Self::branch(b.clone(), outer.clone()),
                )
            }
        } else {
            Self::branch(left, right)
        }
    }

    /// Split at an existing chunk boundary.
    pub(super) fn split_at(root: Option<Link>, at: u32) -> (Option<Link>, Option<Link>) {
        let Some(root) = root else {
            debug_assert_eq!(at, 0);
            return (None, None);
        };
        if at == 0 {
            return (None, Some(root));
        }
        if at == root.counts.size() {
            return (Some(root), None);
        }
        let (left, right) = root.children();
        let cut = left.counts.size();
        match at.cmp(&cut) {
            std::cmp::Ordering::Less => {
                let (prefix, suffix) = Self::split_at(Some(left.clone()), at);
                (prefix, Self::join(suffix, Some(right.clone())))
            }
            std::cmp::Ordering::Equal => (Some(left.clone()), Some(right.clone())),
            std::cmp::Ordering::Greater => {
                let (prefix, suffix) = Self::split_at(Some(right.clone()), at - cut);
                (Self::join(Some(left.clone()), prefix), suffix)
            }
        }
    }
}

/// Seek once, then visit the remaining chunks in order.
pub(super) struct Chunks<'a> {
    pending: Vec<&'a Node>,
}

impl<'a> Chunks<'a> {
    pub(super) fn from_byte(mut node: &'a Node, mut at: u32) -> Self {
        let mut pending: Vec<&Node> = Vec::new();
        while let Data::Branch(left, right) = &node.data {
            let cut = left.counts.size();
            if at < cut {
                pending.push(right);
                node = left;
            } else {
                at -= cut;
                node = right;
            }
        }
        pending.push(node);
        Self { pending }
    }
}

impl<'a> Iterator for Chunks<'a> {
    type Item = &'a SnapshotSlot;

    fn next(&mut self) -> Option<Self::Item> {
        let mut node = self.pending.pop()?;
        loop {
            match &node.data {
                Data::Leaf(slot) => return Some(slot),
                Data::Branch(left, right) => {
                    self.pending.push(right);
                    node = left;
                }
            }
        }
    }
}
