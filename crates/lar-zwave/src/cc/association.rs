//! Association (0x85): the commands Lar sends to set the lifeline (card CC).

#![allow(unused_variables)] // bodies are `todo!()` until card CC

use crate::NodeId;

/// Association Set.
pub fn association_set(group: u8, nodes: &[NodeId]) -> Vec<u8> {
    todo!("card CC")
}

/// Association Get.
pub fn association_get(group: u8) -> Vec<u8> {
    todo!("card CC")
}
